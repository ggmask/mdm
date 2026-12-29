use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use axum::routing::get;
use chrono::Utc;
use mdm_database::Database;
use mdm_engines::bencode::{parse_magnet_preview, parse_torrent_file};
use mdm_engines::security::{
    apply_filename_template, redact_url_for_logs, sanitize_filename, validate_redirect_url,
    validate_url,
};
use mdm_engines::traits::{DownloadEngine, EngineUpdate};
use mdm_engines::ytdlp::{
    build_format_selector, classify_ytdlp_error, is_explicit_playlist_url,
    normalize_playlist_entry_url, parse_progress_line, parse_ytdlp_analysis_json,
    sanitize_extra_ytdlp_args, split_shell_args,
};
use mdm_engines::{BandwidthLimiter, HttpEngine, HttpEngineConfig};
use mdm_models::{
    DownloadEngineKind, DownloadState, DownloadTask, EngineMetadata, FileCategory,
    HttpTaskMetadata, Priority, new_download_id,
};
use sha2::{Digest, Sha256};
use tempfile::tempdir;
use tokio::net::TcpListener;
use tokio::sync::mpsc;

#[derive(Clone)]
struct ServerState {
    payload: Arc<Vec<u8>>,
    support_ranges: Arc<AtomicBool>,
    etag: Arc<tokio::sync::RwLock<String>>,
}

async fn serve_file(State(st): State<ServerState>, headers: HeaderMap) -> Response {
    let etag = st.etag.read().await.clone();
    let total = st.payload.len();

    if st.support_ranges.load(Ordering::Relaxed)
        && let Some(range_hdr) = headers.get(header::RANGE).and_then(|v| v.to_str().ok())
        && let Some(spec) = range_hdr.strip_prefix("bytes=")
        && let Some((s_str, e_str)) = spec.split_once('-')
        && let Ok(start) = s_str.parse::<usize>()
    {
        let end = e_str.parse::<usize>().unwrap_or(total - 1).min(total - 1);
        if start <= end && end < total {
            let slice = st.payload[start..=end].to_vec();
            return Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_LENGTH, slice.len())
                .header(
                    header::CONTENT_RANGE,
                    format!("bytes {start}-{end}/{total}"),
                )
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::ETAG, etag)
                .body(Body::from(slice))
                .expect("response");
        }
    }

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_LENGTH, total)
        .header(
            header::ACCEPT_RANGES,
            if st.support_ranges.load(Ordering::Relaxed) {
                "bytes"
            } else {
                "none"
            },
        )
        .header(header::ETAG, etag)
        .header(
            header::CONTENT_DISPOSITION,
            "attachment; filename=\"payload.bin\"",
        )
        .body(Body::from((*st.payload).clone()))
        .expect("response")
}

async fn spawn_test_server(payload: Vec<u8>, support_ranges: bool) -> (SocketAddr, ServerState) {
    let state = ServerState {
        payload: Arc::new(payload),
        support_ranges: Arc::new(AtomicBool::new(support_ranges)),
        etag: Arc::new(tokio::sync::RwLock::new("\"etag-v1\"".to_string())),
    };
    let app = Router::new()
        .route("/file", get(serve_file).head(serve_file))
        .route("/missing", get(|| async { StatusCode::NOT_FOUND }))
        .with_state(state.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve");
    });
    (addr, state)
}

fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    hex::encode(h.finalize())
}

fn make_http_task(
    url: &str,
    dest: std::path::PathBuf,
    conns: u16,
    sha: Option<String>,
) -> DownloadTask {
    let now = Utc::now();
    DownloadTask {
        id: new_download_id(),
        name: "payload.bin".into(),
        url: url.into(),
        engine: DownloadEngineKind::Http,
        status: DownloadState::Queued,
        category: FileCategory::Others,
        save_dir: dest.parent().expect("parent").to_path_buf(),
        file_path: dest,
        total_size: None,
        downloaded_size: 0,
        speed_bps: 0,
        average_speed_bps: 0,
        upload_speed_bps: 0,
        uploaded_size: 0,
        eta_seconds: None,
        connections: conns,
        max_speed_bps: None,
        priority: Priority::Normal,
        retry_count: 0,
        max_retries: 2,
        checksum_sha256: sha,
        checksum_verified: None,
        file_missing: false,
        pinned: false,
        trashed: false,
        mirrors: Vec::new(),
        created_at: now,
        updated_at: now,
        started_at: Some(now),
        completed_at: None,
        error: None,
        metadata: EngineMetadata::Http(HttpTaskMetadata {
            requested_connections: conns,
            ..Default::default()
        }),
    }
}

#[tokio::test]
async fn multi_connection_http_download_and_sha256_verification() {
    let payload: Vec<u8> = (0..1_500_000).map(|i| (i % 251) as u8).collect();
    let expected_sha = sha256_hex(&payload);
    let (addr, _st) = spawn_test_server(payload.clone(), true).await;

    let tmp = tempdir().expect("tempdir");
    let db = Database::open_in_memory().expect("db");
    let cfg = HttpEngineConfig {
        allow_local_targets: true,
        ..Default::default()
    };
    let engine = HttpEngine::new(db.clone(), cfg, BandwidthLimiter::new(None));
    let dest = tmp.path().join("payload.bin");
    let task = make_http_task(
        &format!("http://{addr}/file"),
        dest.clone(),
        8,
        Some(expected_sha.clone()),
    );
    db.upsert_task(&task).expect("upsert");

    let (tx, mut rx) = mpsc::unbounded_channel();
    engine.start(task, tx).await.expect("start");

    let mut completed = false;
    while let Some(ev) = tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("timeout")
    {
        match ev {
            EngineUpdate::Completed {
                total_size,
                checksum_verified,
                ..
            } => {
                assert_eq!(total_size, payload.len() as u64);
                assert_eq!(checksum_verified, Some(true));
                completed = true;
                break;
            }
            EngineUpdate::Failed { error, .. } => panic!("unexpected failure: {error:?}"),
            _ => {}
        }
    }
    assert!(completed);
    let written = tokio::fs::read(&dest).await.expect("read");
    assert_eq!(sha256_hex(&written), expected_sha);
}

#[tokio::test]
async fn server_without_range_support_falls_back_cleanly() {
    let payload: Vec<u8> = (0..900_000).map(|i| ((i * 7) % 255) as u8).collect();
    let expected_sha = sha256_hex(&payload);
    let (addr, _st) = spawn_test_server(payload.clone(), false).await;

    let tmp = tempdir().expect("tempdir");
    let db = Database::open_in_memory().expect("db");
    let cfg = HttpEngineConfig {
        allow_local_targets: true,
        ..Default::default()
    };
    let engine = HttpEngine::new(db.clone(), cfg, BandwidthLimiter::new(None));
    let dest = tmp.path().join("fallback.bin");
    let task = make_http_task(
        &format!("http://{addr}/file"),
        dest.clone(),
        8,
        Some(expected_sha.clone()),
    );
    db.upsert_task(&task).expect("upsert");

    let (tx, mut rx) = mpsc::unbounded_channel();
    engine.start(task, tx).await.expect("start");

    while let Some(ev) = tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("timeout")
    {
        if let EngineUpdate::Completed { total_size, .. } = ev {
            assert_eq!(total_size, payload.len() as u64);
            let written = tokio::fs::read(&dest).await.expect("read");
            assert_eq!(sha256_hex(&written), expected_sha);
            return;
        } else if let EngineUpdate::Failed { error, .. } = ev {
            panic!("unexpected failure: {error:?}");
        }
    }
    panic!("download did not complete");
}

#[tokio::test]
async fn http_404_reports_structured_error() {
    let (addr, _st) = spawn_test_server(vec![1, 2, 3], true).await;
    let tmp = tempdir().expect("tempdir");
    let db = Database::open_in_memory().expect("db");
    let cfg = HttpEngineConfig {
        allow_local_targets: true,
        ..Default::default()
    };
    let engine = HttpEngine::new(db.clone(), cfg, BandwidthLimiter::new(None));
    let dest = tmp.path().join("missing.bin");
    let task = make_http_task(&format!("http://{addr}/missing"), dest, 4, None);
    db.upsert_task(&task).expect("upsert");

    let (tx, mut rx) = mpsc::unbounded_channel();
    engine.start(task, tx).await.expect("start");

    while let Some(ev) = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("timeout")
    {
        if let EngineUpdate::Failed { error, .. } = ev {
            assert_eq!(error.category, mdm_models::ErrorCategory::HttpNotFound);
            return;
        }
    }
    panic!("expected HttpNotFound error");
}

#[test]
fn security_url_ssrf_and_filename_sanitization() {
    assert!(validate_url("http://127.0.0.1/secret", true, false).is_err());
    assert!(validate_url("http://192.168.1.10/admin", true, false).is_err());
    assert!(validate_url("http://10.0.0.1/internal", true, false).is_err());
    assert!(validate_url("http://localhost:8080/x", true, false).is_err());
    assert!(validate_url("file:///C:/Windows/win.ini", true, false).is_err());
    assert!(validate_url("javascript:alert(1)", true, false).is_err());
    assert!(validate_url("https://example.com/archive.zip", true, false).is_ok());

    let local_redir = url::Url::parse("http://169.254.169.254/latest/meta-data/").unwrap();
    assert!(validate_redirect_url(&local_redir, false).is_err());

    assert_eq!(
        sanitize_filename("../../evil<file>?.exe"),
        "evil_file__.exe"
    );
    assert_eq!(sanitize_filename("CON"), "_CON");
    assert_eq!(sanitize_filename("NUL.txt"), "_NUL.txt");

    let redacted = redact_url_for_logs("https://user:pass@example.com/dl?token=abc123&file=a.zip");
    assert!(!redacted.contains("abc123"));
    assert!(!redacted.contains("pass"));
}

#[test]
fn parsers_bencode_magnet_and_ytdlp_work() {
    let magnet = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Ubuntu+ISO&tr=udp://tracker.example:6969";
    let prev = parse_magnet_preview(magnet);
    assert_eq!(prev.name, "Ubuntu ISO");
    assert_eq!(
        prev.info_hash.as_deref(),
        Some("0123456789abcdef0123456789abcdef01234567")
    );
    assert_eq!(prev.trackers.len(), 1);

    // Minimal bencoded multi-file torrent containing an .exe warning.
    let torrent_bytes = b"d8:announce18:http://t.local/ann4:infod5:filesld6:lengthi1024e4:pathl9:setup.exeeed6:lengthi2048e4:pathl9:README.mdeee4:name8:TestPack12:piece lengthi16384e6:pieces20:01234567890123456789ee";
    let parsed = parse_torrent_file(torrent_bytes, "test.torrent").expect("parse torrent");
    assert_eq!(parsed.name, "TestPack");
    assert_eq!(parsed.total_size, 3072);
    assert_eq!(parsed.files.len(), 2);
    assert_eq!(parsed.executable_warnings, vec!["setup.exe"]);

    let prog = parse_progress_line("MDM_PROG|downloading|524288|1048576|1048576|262144|2")
        .expect("parse progress");
    assert_eq!(prog.downloaded_bytes, 524288);
    assert_eq!(prog.total_bytes, Some(1048576));
    assert_eq!(prog.speed_bps, 262144);
    assert_eq!(prog.eta_secs, Some(2));

    let sample_json = r#"{
        "title": "Rust Demo",
        "uploader": "Channel",
        "duration": 125.0,
        "formats": [
            {"format_id": "137", "ext": "mp4", "height": 1080, "width": 1920, "vcodec": "avc1", "acodec": "none"},
            {"format_id": "140", "ext": "m4a", "vcodec": "none", "acodec": "mp4a"}
        ]
    }"#;
    let analysis = parse_ytdlp_analysis_json(sample_json, "https://example.com/v").expect("parse");
    assert_eq!(analysis.title, "Rust Demo");
    assert_eq!(analysis.available_heights, vec![1080]);
    assert_eq!(analysis.formats.len(), 2);
}

#[tokio::test]
async fn bandwidth_limiter_throttles_bytes() {
    let limiter = BandwidthLimiter::new(Some(100_000)); // 100 KB/s
    let _ = BTreeMap::<String, String>::new();
    let start = std::time::Instant::now();
    // Consume 150 KB; initial burst capacity is max(rate, 64KB) = 100KB, remaining 50KB takes ~0.5s.
    limiter.acquire(100_000).await;
    limiter.acquire(50_000).await;
    assert!(start.elapsed() >= Duration::from_millis(350));
}

#[tokio::test]
async fn http_pause_and_resume_handles_matching_and_changed_etag() {
    let payload: Vec<u8> = (0..1_200_000).map(|i| (i % 199) as u8).collect();
    let expected_sha = sha256_hex(&payload);
    let (addr, state) = spawn_test_server(payload.clone(), true).await;

    let tmp = tempdir().expect("tempdir");
    let db = Database::open_in_memory().expect("db");
    let cfg = HttpEngineConfig {
        allow_local_targets: true,
        ..Default::default()
    };
    // Throttle to ~250 KB/s so we reliably catch the download mid-flight to pause.
    let engine = HttpEngine::new(db.clone(), cfg, BandwidthLimiter::new(Some(250_000)));
    let dest = tmp.path().join("resumable.bin");
    let mut task = make_http_task(
        &format!("http://{addr}/file"),
        dest.clone(),
        4,
        Some(expected_sha.clone()),
    );
    db.upsert_task(&task).expect("upsert");

    let (tx, mut rx) = mpsc::unbounded_channel();
    engine.start(task.clone(), tx.clone()).await.expect("start");

    // Wait until some progress is reported, then pause.
    while let Some(ev) = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("timeout")
    {
        match ev {
            EngineUpdate::Progress {
                downloaded_size, ..
            } if downloaded_size > 64_000 => {
                engine.pause(&task.id).await.expect("pause");
            }
            EngineUpdate::StateChanged {
                state: DownloadState::Paused,
                ..
            } => break,
            EngineUpdate::MetadataUpdated { metadata, .. } => {
                task.metadata = *metadata;
            }
            _ => {}
        }
    }

    assert!(
        task.partial_path().exists(),
        "partial file should exist after pause"
    );
    let saved_segs = db.list_segments(&task.id).expect("segments");
    assert!(!saved_segs.is_empty());

    // 1. Resume with matching ETag (remove throttling to finish quickly).
    let fast_engine = HttpEngine::new(
        db.clone(),
        HttpEngineConfig {
            allow_local_targets: true,
            ..Default::default()
        },
        BandwidthLimiter::new(None),
    );
    task.total_size = Some(payload.len() as u64);
    let (tx2, mut rx2) = mpsc::unbounded_channel();
    fast_engine.resume(task.clone(), tx2).await.expect("resume");

    let mut done = false;
    while let Some(ev) = tokio::time::timeout(Duration::from_secs(10), rx2.recv())
        .await
        .expect("timeout")
    {
        if let EngineUpdate::Completed {
            checksum_verified, ..
        } = ev
        {
            assert_eq!(checksum_verified, Some(true));
            done = true;
            break;
        }
        if let EngineUpdate::Failed { error, .. } = ev {
            panic!("resume v1 failed: {error:?}");
        }
    }
    assert!(done);
    assert_eq!(
        sha256_hex(&tokio::fs::read(&dest).await.expect("read")),
        expected_sha
    );

    // 2. Verify changed ETag forces clean restart instead of corrupting partial data.
    *state.etag.write().await = "\"etag-v2\"".to_string();
    tokio::fs::remove_file(&dest).await.expect("rm");
    tokio::fs::write(task.partial_path(), vec![0_u8; payload.len()])
        .await
        .expect("corrupt partial");
    let (tx3, mut rx3) = mpsc::unbounded_channel();
    fast_engine
        .resume(task.clone(), tx3)
        .await
        .expect("resume v2");

    let mut done2 = false;
    while let Some(ev) = tokio::time::timeout(Duration::from_secs(10), rx3.recv())
        .await
        .expect("timeout")
    {
        if let EngineUpdate::Completed {
            checksum_verified, ..
        } = ev
        {
            assert_eq!(checksum_verified, Some(true));
            done2 = true;
            break;
        }
        if let EngineUpdate::Failed { error, .. } = ev {
            panic!("resume v2 failed: {error:?}");
        }
    }
    assert!(done2);
    assert_eq!(
        sha256_hex(&tokio::fs::read(&dest).await.expect("read2")),
        expected_sha
    );
}

#[test]
fn ytdlp_playlist_entry_url_normalization_handles_bare_ids_and_placeholders() {
    let raw_json = r#"{
        "_type": "playlist",
        "title": "Rust Course",
        "extractor": "youtube:tab",
        "entries": [
            { "id": "dQw4w9WgXcQ", "url": "dQw4w9WgXcQ", "title": "Intro Part 1.0", "duration": 95.0, "ie_key": "Youtube" },
            { "id": "priv123", "url": "/watch?v=priv123", "title": "[Private video]", "ie_key": "Youtube" },
            { "id": "xyz789", "webpage_url": "https://www.youtube.com/watch?v=xyz789", "title": "Deep Dive", "duration": 210.0 }
        ]
    }"#;

    let parsed =
        parse_ytdlp_analysis_json(raw_json, "https://www.youtube.com/playlist?list=PL123456")
            .expect("parse playlist");

    assert!(parsed.is_playlist);
    assert_eq!(parsed.entries.len(), 3);
    assert_eq!(
        parsed.entries[0].url,
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
    );
    assert!(parsed.entries[0].selected);
    assert_eq!(
        parsed.entries[1].url,
        "https://www.youtube.com/watch?v=priv123"
    );
    assert!(!parsed.entries[1].selected);
    assert_eq!(
        parsed.entries[2].url,
        "https://www.youtube.com/watch?v=xyz789"
    );
    assert_eq!(
        normalize_playlist_entry_url(
            Some("abc123"),
            None,
            Some("abc123"),
            Some("Youtube"),
            None,
            "https://youtu.be/abc123"
        ),
        "https://www.youtube.com/watch?v=abc123"
    );
}

#[test]
fn ytdlp_explicit_playlist_url_distinguishes_watch_vs_playlist() {
    assert!(is_explicit_playlist_url(
        "https://www.youtube.com/playlist?list=PLxyz"
    ));
    assert!(is_explicit_playlist_url(
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PLxyz123"
    ));
    assert!(is_explicit_playlist_url(
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=OLAK5uy_abc"
    ));
    assert!(!is_explicit_playlist_url(
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=RDdQw4w9WgXcQ"
    ));
    assert!(is_explicit_playlist_url(
        "https://soundcloud.com/artist/sets/album"
    ));
}

#[test]
fn ytdlp_error_classifier_produces_clean_actionable_errors() {
    let cookie_err = classify_ytdlp_error(
        "\x1b[0;31mERROR:\x1b[0m Could not copy Chrome cookie database.\nAuthorization: Bearer supersecret",
    );
    assert_eq!(
        cookie_err.category,
        mdm_models::ErrorCategory::AuthenticationFailure
    );
    assert!(cookie_err.message.contains("locked or encrypted"));
    assert!(!cookie_err.technical_details.contains("supersecret"));

    let age_err = classify_ytdlp_error(
        "ERROR: [youtube] dQw4w9WgXcQ: Sign in to confirm your age. This video may be inappropriate for some users.",
    );
    assert_eq!(
        age_err.category,
        mdm_models::ErrorCategory::AuthenticationFailure
    );
    assert!(age_err.message.contains("age-restricted"));

    let bot_err = classify_ytdlp_error(
        "ERROR: [youtube] abc: Sign in to confirm you’re not a bot. Use --cookies-from-browser",
    );
    assert_eq!(
        bot_err.category,
        mdm_models::ErrorCategory::AuthenticationFailure
    );
    assert!(bot_err.suggested_action.contains("cookies"));

    let rate_err = classify_ytdlp_error(
        "[debug] ffmpeg version 7.1\nERROR: HTTP Error 429: Too Many Requests",
    );
    assert_eq!(
        rate_err.category,
        mdm_models::ErrorCategory::NetworkUnavailable
    );
    assert!(rate_err.message.contains("429"));

    let deno_err = classify_ytdlp_error(
        "ERROR: [youtube] id1: Signature solving failed: n challenge solver failed (deno missing)",
    );
    assert_eq!(
        deno_err.category,
        mdm_models::ErrorCategory::EngineUnavailable
    );
    assert!(deno_err.suggested_action.contains("Deno"));

    let geo_err = classify_ytdlp_error(
        "ERROR: [youtube] id2: Video unavailable. The uploader has not made this video available in your country",
    );
    assert_eq!(
        geo_err.category,
        mdm_models::ErrorCategory::UnsupportedVideo
    );
    assert!(geo_err.message.contains("geo-restricted"));
}

#[test]
fn ytdlp_format_selector_prefers_mp4_when_requested() {
    let mp4_sel = build_format_selector("1080p Full HD", "mp4");
    assert!(mp4_sel.contains("[ext=mp4]"));
    assert!(mp4_sel.contains("[ext=m4a]"));
    assert!(mp4_sel.contains("height<=1080"));

    let mkv_sel = build_format_selector("1080p Full HD", "mkv");
    assert!(!mkv_sel.contains("[ext=mp4]"));
    assert!(mkv_sel.contains("height<=1080"));
}

#[test]
fn bencode_rejects_deeply_nested_payload_and_ytdlp_args_sanitized() {
    let mut deep = vec![b'l'; 200];
    deep.extend(vec![b'e'; 200]);
    let err = parse_torrent_file(&deep, "evil.torrent").expect_err("must reject deep nesting");
    assert!(format!("{err:#}").contains("maximum depth"));

    let split =
        split_shell_args("--downloader-args \"ffmpeg_i:-reconnect 1\" --exec \"calc.exe\" -o foo");
    assert_eq!(split[0], "--downloader-args");
    assert_eq!(split[1], "ffmpeg_i:-reconnect 1");
    let safe = sanitize_extra_ytdlp_args(&split);
    assert_eq!(safe, vec!["--downloader-args", "ffmpeg_i:-reconnect 1"]);

    let templated =
        apply_filename_template("{category}_{filename}.{ext}", "archive.zip", "Archives");
    assert_eq!(templated, "Archives_archive.zip");
}

#[tokio::test]
async fn premature_eof_segment_retries_bounded_and_fails_cleanly() {
    let app = Router::new().route(
        "/eof",
        get(|headers: HeaderMap| async move {
            if headers.contains_key(header::RANGE) {
                // Claim 1 MiB total / 256 KiB slice, but return only 16 bytes with Content-Length matching?
                // Even simpler: advertise Accept-Ranges & 1 MiB on HEAD, then close partial response early.
                Response::builder()
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(header::CONTENT_RANGE, "bytes 0-524287/1048576")
                    .header(header::ACCEPT_RANGES, "bytes")
                    .body(Body::from(vec![1_u8; 64]))
                    .expect("resp")
            } else {
                Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_LENGTH, 1_048_576_usize)
                    .header(header::ACCEPT_RANGES, "bytes")
                    .body(Body::empty())
                    .expect("resp")
            }
        })
        .head(|| async {
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_LENGTH, 1_048_576_usize)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::ETAG, "\"fixed\"")
                .body(Body::empty())
                .expect("head")
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve");
    });

    let tmp = tempdir().expect("tmp");
    let db = Database::open_in_memory().expect("db");
    let cfg = HttpEngineConfig {
        allow_local_targets: true,
        default_max_retries: 0,
        ..Default::default()
    };
    let engine = HttpEngine::new(db.clone(), cfg, BandwidthLimiter::new(None));
    let mut task = make_http_task(
        &format!("http://{addr}/eof"),
        tmp.path().join("eof.bin"),
        2,
        None,
    );
    task.max_retries = 0;
    db.upsert_task(&task).expect("upsert");

    let (tx, mut rx) = mpsc::unbounded_channel();
    engine.start(task, tx).await.expect("start");

    let mut failed = false;
    while let Some(ev) = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("must not spin indefinitely")
    {
        if let EngineUpdate::Failed { error, .. } = ev {
            assert_eq!(
                error.category,
                mdm_models::ErrorCategory::NetworkUnavailable
            );
            failed = true;
            break;
        }
    }
    assert!(failed);
}

#[tokio::test]
async fn cross_origin_redirect_strips_authorization_and_cookie_headers() {
    let seen_b_auth = Arc::new(AtomicBool::new(false));
    let seen_b_cookie = Arc::new(AtomicBool::new(false));

    let payload = vec![55_u8; 4096];
    let app_b = Router::new().route(
        "/target",
        get({
            let seen_b_auth = seen_b_auth.clone();
            let seen_b_cookie = seen_b_cookie.clone();
            let payload = payload.clone();
            move |headers: HeaderMap| {
                if headers.contains_key(header::AUTHORIZATION) {
                    seen_b_auth.store(true, Ordering::Relaxed);
                }
                if headers.contains_key(header::COOKIE) {
                    seen_b_cookie.store(true, Ordering::Relaxed);
                }
                let p = payload.clone();
                async move {
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_LENGTH, p.len())
                        .body(Body::from(p))
                        .expect("resp b")
                }
            }
        }),
    );
    let listener_b = TcpListener::bind("127.0.0.1:0").await.expect("bind b");
    let addr_b = listener_b.local_addr().expect("addr b");
    tokio::spawn(async move {
        axum::serve(listener_b, app_b).await.expect("serve b");
    });

    let app_a = Router::new().route(
        "/start",
        get(move || async move {
            Response::builder()
                .status(StatusCode::FOUND)
                .header(header::LOCATION, format!("http://{addr_b}/target"))
                .body(Body::empty())
                .expect("redir")
        }),
    );
    let listener_a = TcpListener::bind("127.0.0.1:0").await.expect("bind a");
    let addr_a = listener_a.local_addr().expect("addr a");
    tokio::spawn(async move {
        axum::serve(listener_a, app_a).await.expect("serve a");
    });

    let tmp = tempdir().expect("tmp");
    let db = Database::open_in_memory().expect("db");
    let engine = HttpEngine::new(
        db.clone(),
        HttpEngineConfig {
            allow_local_targets: true,
            ..Default::default()
        },
        BandwidthLimiter::new(None),
    );
    let dest = tmp.path().join("redir.bin");
    let mut task = make_http_task(&format!("http://{addr_a}/start"), dest.clone(), 1, None);
    task.metadata = EngineMetadata::Http(HttpTaskMetadata {
        cookies_protected: Some(
            mdm_database::credentials::protect_secret("session=secret_cookie")
                .expect("protect cookie"),
        ),
        auth_header_protected: Some(
            mdm_database::credentials::protect_secret("Bearer super_secret_token")
                .expect("protect auth"),
        ),
        requested_connections: 1,
        ..Default::default()
    });
    db.upsert_task(&task).expect("upsert");

    let (tx, mut rx) = mpsc::unbounded_channel();
    engine.start(task, tx).await.expect("start");

    let mut done = false;
    while let Some(ev) = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("timeout")
    {
        if let EngineUpdate::Completed { .. } = ev {
            done = true;
            break;
        }
        if let EngineUpdate::Failed { error, .. } = ev {
            panic!("redirect test failed: {error:?}");
        }
    }
    assert!(done);
    assert!(
        !seen_b_auth.load(Ordering::Relaxed),
        "Authorization leaked across origins!"
    );
    assert!(
        !seen_b_cookie.load(Ordering::Relaxed),
        "Cookie leaked across origins!"
    );
}

#[test]
fn verify_file_checksum_supports_md5_sha1_and_sha256() {
    let dir = tempdir().expect("tempdir");
    let p = dir.path().join("abc.txt");
    std::fs::write(&p, b"abc").expect("write");

    let (ok_md5, _, algo_md5) =
        mdm_engines::checksum::verify_file_checksum(&p, "900150983cd24fb0d6963f7d28e17f72")
            .expect("md5");
    assert!(ok_md5);
    assert_eq!(algo_md5, mdm_models::ChecksumAlgorithm::Md5);

    let (ok_sha1, _, algo_sha1) =
        mdm_engines::checksum::verify_file_checksum(&p, "a9993e364706816aba3e25717850c26c9cd0d89d")
            .expect("sha1");
    assert!(ok_sha1);
    assert_eq!(algo_sha1, mdm_models::ChecksumAlgorithm::Sha1);

    let (ok_sha256, _, algo_sha256) = mdm_engines::checksum::verify_file_checksum(
        &p,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    )
    .expect("sha256");
    assert!(ok_sha256);
    assert_eq!(algo_sha256, mdm_models::ChecksumAlgorithm::Sha256);
}

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{StatusCode, header};
use axum::response::Response;
use axum::routing::get;
use chrono::Utc;
use mdm_core::DownloadManager;
use mdm_core::clipboard::classify_url;
use mdm_core::queue::QueueManager;
use mdm_database::Database;
use mdm_models::{
    DownloadEngineKind, DownloadState, DownloadTask, EngineMetadata, FileCategory,
    NewHttpDownloadRequest, Priority, new_download_id,
};
use tempfile::tempdir;
use tokio::net::TcpListener;

async fn spawn_simple_server(payload: Vec<u8>) -> SocketAddr {
    let body = Arc::new(payload);
    let app = Router::new().route(
        "/asset.bin",
        get({
            let body = body.clone();
            move || {
                let b = body.clone();
                async move {
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_LENGTH, b.len())
                        .body(Body::from((*b).clone()))
                        .expect("resp")
                }
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve");
    });
    addr
}

#[tokio::test]
async fn download_manager_completes_task_and_persists_across_restart() {
    let payload = vec![42_u8; 256 * 1024];
    let addr = spawn_simple_server(payload.clone()).await;

    let tmp = tempdir().expect("tempdir");
    let dl_dir = tmp.path().join("downloads");
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&dl_dir).expect("mkdir");

    let mgr = DownloadManager::new_with_dirs(dl_dir.clone(), data_dir.clone(), true, None)
        .await
        .expect("manager");

    let id = mgr
        .add_http_download(NewHttpDownloadRequest {
            url: format!("http://{addr}/asset.bin"),
            filename: Some("test_asset.bin".into()),
            save_dir: Some(dl_dir.clone()),
            connections: Some(4),
            priority: Priority::High,
            max_speed_bps: None,
            checksum_sha256: None,
            custom_headers: Default::default(),
            user_agent: None,
            referer: None,
            cookies: None,
            auth_username: None,
            auth_password: None,
            auth_header: None,
            proxy_url: None,
            auto_start: true,
            auto_extract_archive: false,
            duplicate_override: None,
            mirrors: Vec::new(),
        })
        .await
        .expect("add download");

    let mut finished = false;
    let mut last_state = None;
    let mut last_err = None;
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let snap = mgr.snapshot().await;
        if let Some(t) = snap.tasks.iter().find(|t| t.id == id) {
            last_state = Some(t.status);
            last_err = t.error.clone();
            if t.status == DownloadState::Completed {
                assert_eq!(t.downloaded_size, payload.len() as u64);
                assert!(t.file_path.exists());
                finished = true;
                break;
            }
        }
    }
    assert!(
        finished,
        "download did not reach Completed state: state={last_state:?}, error={last_err:?}"
    );

    let (_, total_hist) = mgr.query_history("", None, 10, 0).expect("history");
    assert!(total_hist >= 1);

    mgr.shutdown().await;

    // Reopen manager from same data directory and confirm task survived restart.
    let mgr2 = DownloadManager::new_with_dirs(dl_dir, data_dir, true, None)
        .await
        .expect("reopen");
    let snap2 = mgr2.snapshot().await;
    let reloaded = snap2
        .tasks
        .iter()
        .find(|t| t.id == id)
        .expect("reloaded task");
    assert_eq!(reloaded.status, DownloadState::Completed);
    assert!(!reloaded.file_missing);
    mgr2.shutdown().await;
}

#[test]
fn state_machine_prevents_invalid_transitions() {
    let mut s = DownloadState::Completed;
    assert!(s.transition_to(DownloadState::Downloading).is_err());

    let mut s2 = DownloadState::Pending;
    assert!(s2.transition_to(DownloadState::Queued).is_ok());
    assert!(s2.transition_to(DownloadState::Downloading).is_ok());
    assert!(s2.transition_to(DownloadState::Paused).is_ok());
    assert!(s2.transition_to(DownloadState::Resuming).is_ok());
    assert!(s2.transition_to(DownloadState::Completed).is_err());
}

#[test]
fn queue_enforces_concurrency_and_priority() {
    let db = Database::open_in_memory().expect("db");
    let mut q = QueueManager::load(db.clone());
    q.config.max_simultaneous_general = 2;

    let mut tasks = HashMap::new();
    for (idx, prio) in [
        (1, Priority::Low),
        (2, Priority::Critical),
        (3, Priority::Normal),
    ] {
        let now = Utc::now();
        let t = DownloadTask {
            id: format!("t{idx}"),
            name: format!("file{idx}.zip"),
            url: format!("https://example.com/{idx}.zip"),
            engine: DownloadEngineKind::Http,
            status: DownloadState::Queued,
            category: FileCategory::Archives,
            save_dir: "C:\\Downloads".into(),
            file_path: format!("C:\\Downloads\\file{idx}.zip").into(),
            total_size: None,
            downloaded_size: 0,
            speed_bps: 0,
            average_speed_bps: 0,
            upload_speed_bps: 0,
            uploaded_size: 0,
            eta_seconds: None,
            connections: 4,
            max_speed_bps: None,
            priority: prio,
            retry_count: 0,
            max_retries: 3,
            checksum_sha256: None,
            checksum_verified: None,
            file_missing: false,
            pinned: false,
            trashed: false,
            mirrors: Vec::new(),
            created_at: now,
            updated_at: now,
            started_at: None,
            completed_at: None,
            error: None,
            metadata: EngineMetadata::Http(Default::default()),
        };
        db.upsert_task(&t).expect("upsert");
        q.enqueue(&t);
        tasks.insert(t.id.clone(), t);
    }

    let picked = q.pick_tasks_to_start(&tasks);
    assert_eq!(picked, vec!["t2".to_string(), "t3".to_string()]);
}

#[test]
fn clipboard_url_classifier_detects_engines() {
    assert_eq!(
        classify_url("magnet:?xt=urn:btih:abcdef"),
        Some(DownloadEngineKind::Torrent)
    );
    assert_eq!(
        classify_url("https://www.youtube.com/watch?v=dQw4w9WgXcQ"),
        Some(DownloadEngineKind::Video)
    );
    assert_eq!(
        classify_url("https://releases.ubuntu.com/24.04/ubuntu.iso"),
        Some(DownloadEngineKind::Http)
    );
    assert_eq!(classify_url("not a url with spaces"), None);
}

#[tokio::test]
async fn clear_failed_and_cancelled_removes_tasks_and_history_but_keeps_completed() {
    let payload = vec![7_u8; 64 * 1024];
    let addr = spawn_simple_server(payload).await;
    let tmp = tempdir().expect("tempdir");
    let dl_dir = tmp.path().join("downloads");
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&dl_dir).expect("mkdir");

    let mgr = DownloadManager::new_with_dirs(dl_dir.clone(), data_dir.clone(), true, None)
        .await
        .expect("manager");

    // 1. Add a completed download.
    let ok_id = mgr
        .add_http_download(NewHttpDownloadRequest {
            url: format!("http://{addr}/asset.bin"),
            filename: Some("keep.bin".into()),
            save_dir: Some(dl_dir.clone()),
            connections: Some(2),
            priority: Priority::Normal,
            max_speed_bps: None,
            checksum_sha256: None,
            custom_headers: Default::default(),
            user_agent: None,
            referer: None,
            cookies: None,
            auth_username: None,
            auth_password: None,
            auth_header: None,
            proxy_url: None,
            auto_start: true,
            auto_extract_archive: false,
            duplicate_override: None,
            mirrors: Vec::new(),
        })
        .await
        .expect("add ok");

    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(80)).await;
        if mgr
            .snapshot()
            .await
            .tasks
            .iter()
            .any(|t| t.id == ok_id && t.status == DownloadState::Completed)
        {
            break;
        }
    }

    // 2. Add a failing download (404) and a cancelled download.
    let fail_id = mgr
        .add_http_download(NewHttpDownloadRequest {
            url: format!("http://{addr}/does-not-exist"),
            filename: Some("fail.bin".into()),
            save_dir: Some(dl_dir.clone()),
            connections: Some(1),
            priority: Priority::Normal,
            max_speed_bps: None,
            checksum_sha256: None,
            custom_headers: Default::default(),
            user_agent: None,
            referer: None,
            cookies: None,
            auth_username: None,
            auth_password: None,
            auth_header: None,
            proxy_url: None,
            auto_start: true,
            auto_extract_archive: false,
            duplicate_override: None,
            mirrors: Vec::new(),
        })
        .await
        .expect("add fail");

    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(80)).await;
        if mgr
            .snapshot()
            .await
            .tasks
            .iter()
            .any(|t| t.id == fail_id && t.status == DownloadState::Failed)
        {
            break;
        }
    }

    let cancel_id = mgr
        .add_http_download(NewHttpDownloadRequest {
            url: format!("http://{addr}/asset.bin"),
            filename: Some("cancel.bin".into()),
            save_dir: Some(dl_dir),
            connections: Some(1),
            priority: Priority::Normal,
            max_speed_bps: None,
            checksum_sha256: None,
            custom_headers: Default::default(),
            user_agent: None,
            referer: None,
            cookies: None,
            auth_username: None,
            auth_password: None,
            auth_header: None,
            proxy_url: None,
            auto_start: false,
            auto_extract_archive: false,
            duplicate_override: None,
            mirrors: Vec::new(),
        })
        .await
        .expect("add cancel");
    mgr.cancel_task(&cancel_id).await.expect("cancel");

    let cleared = mgr.clear_failed_and_cancelled().await.expect("clear");
    assert!(cleared >= 2);

    let snap = mgr.snapshot().await;
    assert_eq!(snap.tasks.len(), 1);
    assert_eq!(snap.tasks[0].id, ok_id);

    let (hist, total) = mgr.query_history("", None, 10, 0).expect("hist");
    assert_eq!(total, 1);
    assert_eq!(hist[0].task_id, ok_id);
    mgr.shutdown().await;
}

#[tokio::test]
async fn clear_finished_and_history_preserves_pending_and_queued_downloads() {
    let payload = vec![9_u8; 32 * 1024];
    let addr = spawn_simple_server(payload).await;
    let tmp = tempdir().expect("tempdir");
    let dl_dir = tmp.path().join("downloads");
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&dl_dir).expect("mkdir");

    let mgr = DownloadManager::new_with_dirs(dl_dir.clone(), data_dir.clone(), true, None)
        .await
        .expect("manager");

    let completed_id = mgr
        .add_http_download(NewHttpDownloadRequest {
            url: format!("http://{addr}/done.bin"),
            filename: Some("done.bin".into()),
            save_dir: Some(dl_dir.clone()),
            connections: Some(1),
            priority: Priority::Normal,
            max_speed_bps: None,
            checksum_sha256: None,
            custom_headers: Default::default(),
            user_agent: None,
            referer: None,
            cookies: None,
            auth_username: None,
            auth_password: None,
            auth_header: None,
            proxy_url: None,
            auto_start: true,
            auto_extract_archive: false,
            duplicate_override: None,
            mirrors: Vec::new(),
        })
        .await
        .expect("add completed");

    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(80)).await;
        if mgr
            .snapshot()
            .await
            .tasks
            .iter()
            .any(|t| t.id == completed_id && t.status == DownloadState::Completed)
        {
            break;
        }
    }

    let keep_pending_id = mgr
        .add_http_download(NewHttpDownloadRequest {
            url: format!("http://{addr}/queued.bin"),
            filename: Some("queued.bin".into()),
            save_dir: Some(dl_dir.clone()),
            connections: Some(1),
            priority: Priority::Normal,
            max_speed_bps: None,
            checksum_sha256: None,
            custom_headers: Default::default(),
            user_agent: None,
            referer: None,
            cookies: None,
            auth_username: None,
            auth_password: None,
            auth_header: None,
            proxy_url: None,
            auto_start: false,
            auto_extract_archive: false,
            duplicate_override: None,
            mirrors: Vec::new(),
        })
        .await
        .expect("add pending");

    let cleared = mgr
        .clear_finished_and_history()
        .await
        .expect("clear history");
    assert_eq!(cleared, 1);

    let snap = mgr.snapshot().await;
    assert_eq!(snap.tasks.len(), 1);
    assert_eq!(snap.tasks[0].id, keep_pending_id);

    let (_, total) = mgr.query_history("", None, 10, 0).expect("hist");
    assert_eq!(total, 0);
    mgr.shutdown().await;
}

#[tokio::test]
async fn component_manager_uninstall_cleans_managed_dir_and_refreshes_snapshot() {
    let tmp = tempdir().expect("tempdir");
    let dl_dir = tmp.path().join("downloads");
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&dl_dir).expect("mkdir");

    let managed_dir = data_dir
        .join("components")
        .join("yt-dlp")
        .join("versions")
        .join("2026.1");
    std::fs::create_dir_all(&managed_dir).expect("mkdir managed");
    std::fs::write(managed_dir.join("yt-dlp.exe"), b"MZdummy").expect("write dummy");

    let mgr = DownloadManager::new_with_dirs(dl_dir, data_dir.clone(), true, None)
        .await
        .expect("manager");

    mgr.uninstall_component(mdm_models::ManagedEngineKind::YtDlp)
        .await
        .expect("uninstall");

    assert!(!data_dir.join("components").join("yt-dlp").exists());
    mgr.shutdown().await;
}

#[tokio::test]
async fn playlist_download_creates_per_entry_tasks_inside_playlist_subfolder() {
    let tmp = tempdir().expect("tempdir");
    let dl_dir = tmp.path().join("downloads");
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&dl_dir).expect("mkdir");

    let mgr = DownloadManager::new_with_dirs(dl_dir.clone(), data_dir, true, None)
        .await
        .expect("manager");

    let entries = vec![
        mdm_models::PlaylistEntry {
            index: 1,
            id: "v1".into(),
            title: "First Video 1.0".into(),
            url: "https://www.youtube.com/watch?v=v1".into(),
            duration_secs: Some(120),
            uploader: Some("Channel A".into()),
            selected: true,
        },
        mdm_models::PlaylistEntry {
            index: 2,
            id: "v2".into(),
            title: "Skipped Video".into(),
            url: "https://www.youtube.com/watch?v=v2".into(),
            duration_secs: Some(60),
            uploader: None,
            selected: false,
        },
        mdm_models::PlaylistEntry {
            index: 3,
            id: "v3".into(),
            title: "Third Video".into(),
            url: "https://www.youtube.com/watch?v=v3".into(),
            duration_secs: Some(90),
            uploader: None,
            selected: true,
        },
    ];

    let req = mdm_models::NewVideoDownloadRequest {
        url: "https://www.youtube.com/playlist?list=PLtest".into(),
        title: Some("My Playlist".into()),
        save_dir: Some(dl_dir.clone()),
        quality: mdm_models::VideoQualityPreset::Fhd1080p,
        custom_format_id: None,
        output_format: mdm_models::VideoOutputFormat::Mp4,
        audio_only: false,
        audio_format: mdm_models::AudioOutputFormat::Mp3,
        audio_bitrate_kbps: Some(192),
        embed_subtitles: false,
        external_subtitles: false,
        auto_subtitles: false,
        subtitle_lang: "en".into(),
        embed_thumbnail: true,
        embed_metadata: true,
        embed_chapters: true,
        playlist_selected_indices: vec![1, 3],
        playlist_entries: entries.clone(),
        playlist_title: Some("My Playlist".into()),
        organize_playlist_folder: true,
        uploader: Some("Channel A".into()),
        duration_secs: Some(270),
        thumbnail_url: None,
        cookies_from_browser: None,
        cookies_file_path: None,
        custom_headers: Default::default(),
        auto_start: false,
    };

    let ids = mgr
        .add_video_downloads(req.clone())
        .await
        .expect("queue playlist");
    assert_eq!(ids.len(), 2);

    let snap = mgr.snapshot().await;
    assert_eq!(snap.tasks.len(), 2);
    for t in &snap.tasks {
        assert_eq!(t.save_dir, dl_dir.join("My Playlist"));
        assert!(
            t.file_path
                .to_string_lossy()
                .to_ascii_lowercase()
                .ends_with(".mp4"),
            "expected .mp4 suffix on {:?}",
            t.file_path
        );
    }
    let has_idx1 = snap.tasks.iter().any(|t| {
        matches!(
            &t.metadata,
            mdm_models::EngineMetadata::Video(v) if v.playlist_index == Some(1) && v.playlist_items_spec.is_none()
        ) && t.name.starts_with("01 - First Video 1.0")
    });
    let has_idx3 = snap.tasks.iter().any(|t| {
        matches!(
            &t.metadata,
            mdm_models::EngineMetadata::Video(v) if v.playlist_index == Some(3) && v.playlist_items_spec.is_none()
        ) && t.name.starts_with("03 - Third Video")
    });
    assert!(has_idx1);
    assert!(has_idx3);

    // Selecting zero items must fail cleanly rather than falling back to `--no-playlist`.
    let mut empty_req = req;
    for e in &mut empty_req.playlist_entries {
        e.selected = false;
    }
    empty_req.playlist_selected_indices.clear();
    let err = mgr
        .add_video_downloads(empty_req)
        .await
        .expect_err("zero selection");
    assert!(err.message.contains("No playlist items"));

    mgr.shutdown().await;
}

#[tokio::test]
async fn playlist_url_without_preanalyzed_entries_never_uses_no_playlist_fallback() {
    let tmp = tempdir().expect("tempdir");
    let dl_dir = tmp.path().join("downloads");
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&dl_dir).expect("mkdir");

    let mgr = DownloadManager::new_with_dirs(dl_dir.clone(), data_dir, true, None)
        .await
        .expect("manager");

    // Simulate submitting a playlist URL before UI analysis completed (with auto_start = false).
    let req = mdm_models::NewVideoDownloadRequest {
        url: "https://www.youtube.com/watch?v=first123&list=PLcourse999".into(),
        title: None,
        save_dir: Some(dl_dir),
        quality: mdm_models::VideoQualityPreset::Fhd1080p,
        custom_format_id: None,
        output_format: mdm_models::VideoOutputFormat::Mp4,
        audio_only: false,
        audio_format: mdm_models::AudioOutputFormat::Mp3,
        audio_bitrate_kbps: Some(192),
        embed_subtitles: false,
        external_subtitles: false,
        auto_subtitles: false,
        subtitle_lang: "en".into(),
        embed_thumbnail: true,
        embed_metadata: true,
        embed_chapters: true,
        playlist_selected_indices: Vec::new(),
        playlist_entries: Vec::new(),
        playlist_title: None,
        organize_playlist_folder: true,
        uploader: None,
        duration_secs: None,
        thumbnail_url: None,
        cookies_from_browser: None,
        cookies_file_path: None,
        custom_headers: Default::default(),
        auto_start: false,
    };

    let ids = mgr
        .add_video_downloads(req)
        .await
        .expect("add fallback playlist");
    assert_eq!(ids.len(), 1);
    let snap = mgr.snapshot().await;
    let task = snap.tasks.iter().find(|t| t.id == ids[0]).expect("task");
    match &task.metadata {
        mdm_models::EngineMetadata::Video(v) => {
            assert_eq!(v.playlist_items_spec.as_deref(), Some("1-200"));
        }
        _ => panic!("expected video metadata"),
    }

    mgr.shutdown().await;
}

#[tokio::test]
async fn remove_task_protects_save_dir_and_refresh_url_updates_task() {
    let tmp = tempdir().expect("tempdir");
    let dl_dir = tmp.path().join("downloads");
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&dl_dir).expect("mkdir");
    let innocent_file = dl_dir.join("keep_me.txt");
    std::fs::write(&innocent_file, b"important").expect("write");

    let mgr = DownloadManager::new_with_dirs(dl_dir.clone(), data_dir.clone(), true, None)
        .await
        .expect("manager");

    // Simulate a task whose file_path equals save_dir and verify remove_task refuses to delete save_dir.
    let tid = new_download_id();
    let now = Utc::now();
    let protected_task = DownloadTask {
        id: tid.clone(),
        name: "torrent".into(),
        url: "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567".into(),
        engine: DownloadEngineKind::Torrent,
        status: DownloadState::Completed,
        category: FileCategory::Torrents,
        save_dir: dl_dir.clone(),
        file_path: dl_dir.clone(),
        total_size: None,
        downloaded_size: 0,
        speed_bps: 0,
        average_speed_bps: 0,
        upload_speed_bps: 0,
        uploaded_size: 0,
        eta_seconds: None,
        connections: 1,
        max_speed_bps: None,
        priority: Priority::Normal,
        retry_count: 0,
        max_retries: 3,
        checksum_sha256: None,
        checksum_verified: None,
        file_missing: false,
        pinned: false,
        trashed: false,
        mirrors: Vec::new(),
        created_at: now,
        updated_at: now,
        started_at: None,
        completed_at: Some(now),
        error: None,
        metadata: EngineMetadata::Torrent(Default::default()),
    };
    mgr.db().upsert_task(&protected_task).expect("upsert");
    mgr.shutdown().await;
    let mgr = DownloadManager::new_with_dirs(dl_dir.clone(), data_dir, true, None)
        .await
        .expect("reopened manager");
    // Refresh URL on a pending HTTP task
    let http_id = mgr
        .add_http_download(NewHttpDownloadRequest {
            url: "https://example.com/old.zip".into(),
            filename: Some("old.zip".into()),
            save_dir: Some(dl_dir.clone()),
            connections: Some(1),
            priority: Priority::Normal,
            max_speed_bps: None,
            checksum_sha256: None,
            custom_headers: Default::default(),
            user_agent: None,
            referer: None,
            cookies: None,
            auth_username: None,
            auth_password: None,
            auth_header: None,
            proxy_url: None,
            auto_start: false,
            auto_extract_archive: false,
            duplicate_override: None,
            mirrors: Vec::new(),
        })
        .await
        .expect("add http");

    mgr.refresh_task_url(
        &http_id,
        "https://example.com/new.zip".into(),
        None,
        Some("https://example.com".into()),
        None,
    )
    .await
    .expect("refresh url");

    let snap = mgr.snapshot().await;
    let refreshed = snap.tasks.iter().find(|t| t.id == http_id).expect("found");
    assert_eq!(refreshed.url, "https://example.com/new.zip");

    mgr.remove_task(&tid, true).await.expect("remove");
    assert!(innocent_file.exists(), "protected save_dir was deleted!");

    // Custom category extension rule & DuplicatePolicy::Ask check
    let custom_rules = vec![mdm_models::CategoryRule {
        category: FileCategory::Software,
        directory: dl_dir.clone(),
        extensions: vec!["apk".into()],
    }];
    assert_eq!(
        FileCategory::detect_with_rules(&custom_rules, DownloadEngineKind::Http, "app.apk"),
        FileCategory::Software
    );

    let mut ask_settings = snap.settings.clone();
    ask_settings.downloads.duplicate_policy = mdm_models::DuplicatePolicy::Ask;
    mgr.update_settings(ask_settings)
        .await
        .expect("update settings");

    let dup_target = dl_dir.join("keep_me.txt");
    assert!(dup_target.exists());
    let dup_err = mgr
        .add_http_download(NewHttpDownloadRequest {
            url: "https://example.com/keep_me.txt".into(),
            filename: Some("keep_me.txt".into()),
            save_dir: Some(dl_dir),
            connections: Some(1),
            priority: Priority::Normal,
            max_speed_bps: None,
            checksum_sha256: None,
            custom_headers: Default::default(),
            user_agent: None,
            referer: None,
            cookies: None,
            auth_username: None,
            auth_password: None,
            auth_header: None,
            proxy_url: None,
            auto_start: false,
            auto_extract_archive: false,
            duplicate_override: None,
            mirrors: Vec::new(),
        })
        .await
        .expect_err("DuplicatePolicy::Ask must report conflict");
    assert_eq!(
        dup_err.category,
        mdm_models::ErrorCategory::DuplicateConflict
    );

    mgr.shutdown().await;
}

use std::path::PathBuf;
use std::time::Instant;

use chrono::Utc;
use mdm_database::Database;
use mdm_database::credentials::{protect_secret, unprotect_secret};
use mdm_models::{
    AppSettings, ComponentInstallSource, ComponentLifecycleState, DownloadEngineKind,
    DownloadSegment, DownloadState, DownloadTask, EngineBinaryInfo, EngineMetadata, FileCategory,
    HttpTaskMetadata, ManagedEngineKind, Priority, SegmentState, new_download_id,
};
use tempfile::tempdir;

fn make_sample_task(id: &str, status: DownloadState) -> DownloadTask {
    let now = Utc::now();
    DownloadTask {
        id: id.to_string(),
        name: "sample.zip".to_string(),
        url: "https://example.com/sample.zip".to_string(),
        engine: DownloadEngineKind::Http,
        status,
        category: FileCategory::Archives,
        save_dir: PathBuf::from("C:\\Downloads"),
        file_path: PathBuf::from("C:\\Downloads\\sample.zip"),
        total_size: Some(4096),
        downloaded_size: 1024,
        speed_bps: 512,
        average_speed_bps: 512,
        upload_speed_bps: 0,
        uploaded_size: 0,
        eta_seconds: Some(6),
        connections: 4,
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
        started_at: Some(now),
        completed_at: None,
        error: None,
        metadata: EngineMetadata::Http(HttpTaskMetadata::default()),
    }
}

#[test]
fn dpapi_secret_roundtrip_and_redaction() {
    let secret = "super-secret-proxy-password-123!";
    let protected = protect_secret(secret).expect("protect secret");
    assert_ne!(protected, secret);
    let plain = unprotect_secret(&protected).expect("unprotect secret");
    assert_eq!(plain, secret);

    let mut settings =
        AppSettings::default_with_dirs(PathBuf::from("C:\\Downloads"), PathBuf::from("C:\\Data"));
    settings.network.proxy_username = "alice".into();
    settings.network.proxy_password_protected = Some(protected);
    let redacted = settings.redacted_for_backup();
    assert!(redacted.network.proxy_username.is_empty());
    assert!(redacted.network.proxy_password_protected.is_none());
}

#[test]
fn database_crud_segments_crash_recovery_and_backup() {
    let tmp = tempdir().expect("tempdir");
    let db_path = tmp.path().join("mdm.db");
    let toml_path = tmp.path().join("config.toml");
    let backup_path = tmp.path().join("backup.db");

    let db = Database::open(&db_path, &toml_path).expect("open db");
    assert_eq!(db.integrity_check().expect("integrity"), "ok");

    let active_id = new_download_id();
    let task = make_sample_task(&active_id, DownloadState::Downloading);
    db.upsert_task(&task).expect("upsert");

    let segs = vec![
        DownloadSegment {
            id: 0,
            task_id: active_id.clone(),
            segment_index: 0,
            start_byte: 0,
            end_byte: 2047,
            downloaded_bytes: 1024,
            state: SegmentState::Downloading,
        },
        DownloadSegment {
            id: 0,
            task_id: active_id.clone(),
            segment_index: 1,
            start_byte: 2048,
            end_byte: 4095,
            downloaded_bytes: 0,
            state: SegmentState::Pending,
        },
    ];
    db.replace_segments(&active_id, &segs).expect("segments");

    // Simulate crash recovery.
    let recovered = db.recover_interrupted_tasks().expect("recover");
    assert_eq!(recovered, 1);
    let loaded = db.get_task(&active_id).expect("get").expect("exists");
    assert_eq!(loaded.status, DownloadState::Paused);
    assert_eq!(loaded.speed_bps, 0);

    let loaded_segs = db.list_segments(&active_id).expect("list segs");
    assert_eq!(loaded_segs.len(), 2);
    assert_eq!(loaded_segs[0].downloaded_bytes, 1024);

    // Backup & restore.
    db.backup_to(&backup_path).expect("backup");
    assert!(backup_path.exists());
    db.delete_task(&active_id).expect("delete");
    assert!(db.get_task(&active_id).expect("get").is_none());
    db.restore_from(&backup_path).expect("restore");
    assert!(db.get_task(&active_id).expect("get").is_some());
}

#[test]
fn history_scales_to_100k_records_responsively() {
    let db = Database::open_in_memory().expect("mem db");
    let mut base = make_sample_task("h-0", DownloadState::Completed);
    base.completed_at = Some(Utc::now());

    // Insert 100,000 history records in a single benchmark loop to verify Section 20 target.
    for i in 0..100_000 {
        base.id = format!("task-{i}");
        base.name = if i == 99_999 {
            "needle_release_v99.zip".to_string()
        } else {
            format!("archive_{i}.zip")
        };
        db.insert_history_from_task(&base).expect("insert history");
    }

    let t0 = Instant::now();
    let (rows, total) = db
        .query_history("needle_release", None, 50, 0)
        .expect("query history");
    let elapsed = t0.elapsed();
    assert_eq!(total, 1);
    assert_eq!(rows.len(), 1);
    assert!(
        elapsed.as_millis() < 500,
        "100k history query took too long: {elapsed:?}"
    );
}

#[test]
fn clear_failed_and_cancelled_history_preserves_completed() {
    let db = Database::open_in_memory().expect("mem db");

    let mut ok_task = make_sample_task("ok-1", DownloadState::Completed);
    ok_task.completed_at = Some(Utc::now());
    db.insert_history_from_task(&ok_task).expect("insert ok");

    let mut failed_task = make_sample_task("fail-1", DownloadState::Failed);
    failed_task.completed_at = Some(Utc::now());
    db.insert_history_from_task(&failed_task)
        .expect("insert fail");

    let mut cancelled_task = make_sample_task("cancel-1", DownloadState::Cancelled);
    cancelled_task.completed_at = Some(Utc::now());
    db.insert_history_from_task(&cancelled_task)
        .expect("insert cancel");

    let deleted = db
        .clear_failed_and_cancelled_history()
        .expect("clear failed and cancelled");
    assert_eq!(deleted, 2);

    let (remaining, total) = db.query_history("", None, 10, 0).expect("query");
    assert_eq!(total, 1);
    assert_eq!(remaining[0].task_id, "ok-1");
}

#[test]
fn component_engine_info_persists_v2_fields() {
    let db = Database::open_in_memory().expect("mem db");
    let info = EngineBinaryInfo {
        kind: ManagedEngineKind::Ffmpeg,
        installed: true,
        healthy: true,
        path: Some(PathBuf::from(
            "C:\\Data\\components\\ffmpeg\\versions\\7.1\\bin\\ffmpeg.exe",
        )),
        version: Some("7.1".into()),
        latest_version: Some("7.2".into()),
        update_available: true,
        last_checked: Some(Utc::now()),
        error: None,
        previous_version: Some("7.0".into()),
        install_source: ComponentInstallSource::MdmManaged,
        lifecycle: ComponentLifecycleState::Outdated,
        sha256: Some("a".repeat(64)),
        size_bytes: Some(32_000_000),
        installed_at: Some(Utc::now()),
        secondary_binaries_ok: true,
        secondary_status: Some("ffprobe.exe verified".into()),
        license: "GPLv3".into(),
        upstream_url: "https://github.com/GyanD/codexffmpeg".into(),
        required_by: vec!["HD Video Merging".into()],
        active_op: None,
        op_progress: None,
    };
    db.upsert_engine_info(&info).expect("upsert");
    let loaded = db.list_engine_info().expect("list");
    assert_eq!(loaded.len(), 1);
    let item = &loaded[0];
    assert_eq!(item.kind, ManagedEngineKind::Ffmpeg);
    assert_eq!(item.install_source, ComponentInstallSource::MdmManaged);
    assert_eq!(item.previous_version.as_deref(), Some("7.0"));
    assert_eq!(item.sha256.as_deref(), Some("a".repeat(64).as_str()));
    assert_eq!(item.size_bytes, Some(32_000_000));
    assert!(item.secondary_binaries_ok);
    assert_eq!(
        item.secondary_status.as_deref(),
        Some("ffprobe.exe verified")
    );
}

#[test]
fn backup_handles_apostrophe_path_invalid_restore_and_schedules_crud() {
    let tmp = tempdir().expect("tempdir");
    let db_path = tmp.path().join("mdm.db");
    let toml_path = tmp.path().join("config.toml");
    let tricky_backup = tmp.path().join("user's backup.db");

    let db = Database::open(&db_path, &toml_path).expect("open");
    let rule = mdm_models::ScheduleRule {
        id: "sched-1".into(),
        name: "Nightly".into(),
        enabled: true,
        action: mdm_models::ScheduleAction::StartQueue,
        queue_kind: Some(mdm_models::QueueKind::General),
        target_task_id: None,
        start_date: None,
        start_time: "02:30".into(),
        stop_time: Some("06:00".into()),
        max_duration_mins: None,
        repeat: mdm_models::ScheduleRepeat::Daily,
        auto_pause_on_stop: true,
        auto_resume: false,
        last_run_at: None,
        next_run_at: None,
        active_until: None,
        weekly_weekday: None,
        post_action: mdm_models::PostQueueAction::None,
        post_action_command: None,
    };
    db.upsert_schedule(&rule).expect("upsert schedule");
    let list = db.list_schedules().expect("list schedules");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "Nightly");

    db.backup_to(&tricky_backup)
        .expect("backup with apostrophe");
    assert!(tricky_backup.exists());

    // Reject restoring an unrelated SQLite DB lacking MDM tables.
    let foreign_db = tmp.path().join("foreign.db");
    {
        let conn = rusqlite::Connection::open(&foreign_db).expect("open foreign");
        conn.execute("CREATE TABLE other (x INTEGER)", [])
            .expect("create");
    }
    assert!(db.restore_from(&foreign_db).is_err());

    db.delete_schedule("sched-1").expect("delete schedule");
    assert!(db.list_schedules().expect("list").is_empty());
}

#[test]
fn unprotect_secret_rejects_plaintext_and_b64_downgrades() {
    assert!(unprotect_secret("b64:v1:c2VjcmV0").is_err());
    assert!(unprotect_secret("plaintext-password").is_err());
    assert!(unprotect_secret("dpapi:v9:corrupt").is_err());
    assert_eq!(unprotect_secret("").expect("empty"), "");
}

#[test]
fn history_like_wildcards_are_escaped() {
    let db = Database::open_in_memory().expect("mem db");
    let mut t1 = make_sample_task("pct-1", DownloadState::Completed);
    t1.name = "100% done.zip".into();
    t1.completed_at = Some(Utc::now());
    let mut t2 = make_sample_task("pct-2", DownloadState::Completed);
    t2.name = "1000 done.zip".into();
    t2.completed_at = Some(Utc::now());
    db.batch_insert_history(&[t1, t2]).expect("batch insert");

    // 2-char search uses escaped LIKE; `%` must match literal `%` only.
    let (rows, total) = db.query_history("0%", None, 10, 0).expect("query");
    assert_eq!(total, 1);
    assert_eq!(rows[0].task_id, "pct-1");
}

#[test]
fn corrupt_settings_json_returns_error_instead_of_overwriting() {
    let tmp = tempdir().expect("tempdir");
    let db_path = tmp.path().join("mdm.db");
    let toml_path = tmp.path().join("config.toml");
    let db = Database::open(&db_path, &toml_path).expect("open");

    {
        let conn = rusqlite::Connection::open(&db_path).expect("open raw");
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value_json, updated_at) VALUES ('app_settings', '{corrupt', '2026-01-01T00:00:00Z')",
            [],
        )
        .expect("corrupt row");
    }

    assert!(
        db.load_settings(tmp.path().to_path_buf(), tmp.path().to_path_buf())
            .is_err()
    );
    // Original corrupt row must still be preserved for recovery.
    let conn = rusqlite::Connection::open(&db_path).expect("open raw");
    let raw: String = conn
        .query_row(
            "SELECT value_json FROM settings WHERE key = 'app_settings'",
            [],
            |r| r.get(0),
        )
        .expect("read raw");
    assert_eq!(raw, "{corrupt");
}

#[test]
fn v4_statistics_pinned_trashed_and_mirrors_roundtrip() {
    let db = Database::open_in_memory().expect("open mem");
    let mut task = make_sample_task("v4-task", DownloadState::Completed);
    task.pinned = true;
    task.trashed = true;
    task.mirrors = vec!["https://mirror1.example.com/a.zip".into()];
    db.upsert_task(&task).expect("upsert v4");

    let loaded = db.get_task("v4-task").expect("get").expect("exists");
    assert!(loaded.pinned);
    assert!(loaded.trashed);
    assert_eq!(loaded.mirrors, vec!["https://mirror1.example.com/a.zip"]);

    db.record_completed_stat(1024, "example.com", "Archives")
        .expect("record 1");
    db.record_completed_stat(2048, "example.com", "Archives")
        .expect("record 2");
    let stats = db.load_statistics(10, 30).expect("load stats");
    assert_eq!(stats.total_bytes, 3072);
    assert_eq!(stats.total_count, 2);
    assert_eq!(stats.top_hosts[0].host, "example.com");
    assert_eq!(stats.top_hosts[0].bytes, 3072);
    assert_eq!(stats.by_category[0].category, "Archives");

    db.clear_statistics().expect("clear stats");
    let empty = db.load_statistics(10, 30).expect("load empty");
    assert_eq!(empty.total_bytes, 0);
    assert_eq!(empty.total_count, 0);
}

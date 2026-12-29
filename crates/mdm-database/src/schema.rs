pub const SCHEMA_V1: &str = r#"
CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS downloads (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    url TEXT NOT NULL,
    engine TEXT NOT NULL,
    status TEXT NOT NULL,
    category TEXT NOT NULL,
    save_dir TEXT NOT NULL,
    file_path TEXT NOT NULL,
    total_size INTEGER,
    downloaded_size INTEGER NOT NULL DEFAULT 0,
    speed_bps INTEGER NOT NULL DEFAULT 0,
    average_speed_bps INTEGER NOT NULL DEFAULT 0,
    upload_speed_bps INTEGER NOT NULL DEFAULT 0,
    uploaded_size INTEGER NOT NULL DEFAULT 0,
    eta_seconds INTEGER,
    connections INTEGER NOT NULL DEFAULT 1,
    max_speed_bps INTEGER,
    priority INTEGER NOT NULL DEFAULT 2,
    retry_count INTEGER NOT NULL DEFAULT 0,
    max_retries INTEGER NOT NULL DEFAULT 3,
    checksum_sha256 TEXT,
    checksum_verified INTEGER,
    file_missing INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    started_at TEXT,
    completed_at TEXT,
    error_json TEXT
);

CREATE INDEX IF NOT EXISTS idx_downloads_status ON downloads(status);
CREATE INDEX IF NOT EXISTS idx_downloads_engine ON downloads(engine);
CREATE INDEX IF NOT EXISTS idx_downloads_created ON downloads(created_at DESC);

CREATE TABLE IF NOT EXISTS download_segments (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL,
    segment_index INTEGER NOT NULL,
    start_byte INTEGER NOT NULL,
    end_byte INTEGER NOT NULL,
    downloaded_bytes INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL,
    FOREIGN KEY(task_id) REFERENCES downloads(id) ON DELETE CASCADE,
    UNIQUE(task_id, segment_index)
);

CREATE INDEX IF NOT EXISTS idx_segments_task ON download_segments(task_id);

CREATE TABLE IF NOT EXISTS engine_metadata (
    task_id TEXT PRIMARY KEY,
    engine TEXT NOT NULL,
    metadata_json TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    FOREIGN KEY(task_id) REFERENCES downloads(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS queue_items (
    task_id TEXT PRIMARY KEY,
    queue_kind TEXT NOT NULL,
    position INTEGER NOT NULL,
    priority INTEGER NOT NULL DEFAULT 2,
    added_at TEXT NOT NULL,
    FOREIGN KEY(task_id) REFERENCES downloads(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_queue_kind_pos ON queue_items(queue_kind, position);

CREATE TABLE IF NOT EXISTS schedules (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    action TEXT NOT NULL,
    queue_kind TEXT,
    target_task_id TEXT,
    start_date TEXT,
    start_time TEXT NOT NULL,
    stop_time TEXT,
    max_duration_mins INTEGER,
    repeat TEXT NOT NULL,
    auto_pause_on_stop INTEGER NOT NULL DEFAULT 1,
    auto_resume INTEGER NOT NULL DEFAULT 0,
    last_run_at TEXT,
    next_run_at TEXT,
    active_until TEXT
);

CREATE TABLE IF NOT EXISTS categories (
    category TEXT PRIMARY KEY,
    directory TEXT NOT NULL,
    extensions_json TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value_json TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL,
    name TEXT NOT NULL,
    url TEXT NOT NULL,
    engine TEXT NOT NULL,
    category TEXT NOT NULL,
    file_path TEXT NOT NULL,
    total_size INTEGER,
    final_status TEXT NOT NULL,
    average_speed_bps INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    finished_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_history_finished ON history(finished_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_history_engine ON history(engine);
CREATE INDEX IF NOT EXISTS idx_history_status ON history(final_status);

CREATE TABLE IF NOT EXISTS events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL,
    event_type TEXT NOT NULL,
    message TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_events_task ON events(task_id, id DESC);
CREATE INDEX IF NOT EXISTS idx_events_created ON events(created_at);

CREATE TABLE IF NOT EXISTS engine_versions (
    engine_kind TEXT PRIMARY KEY,
    installed INTEGER NOT NULL DEFAULT 0,
    healthy INTEGER NOT NULL DEFAULT 0,
    path TEXT,
    version TEXT,
    latest_version TEXT,
    last_checked TEXT,
    error TEXT,
    install_source TEXT NOT NULL DEFAULT 'not_found',
    previous_version TEXT,
    sha256 TEXT,
    size_bytes INTEGER,
    installed_at TEXT,
    secondary_ok INTEGER NOT NULL DEFAULT 1,
    secondary_status TEXT
);
"#;

pub const SCHEMA_V3_INDEXES_AND_FTS: &str = r#"
CREATE INDEX IF NOT EXISTS idx_downloads_created ON downloads(created_at DESC);
CREATE INDEX IF NOT EXISTS idx_history_finished_id ON history(finished_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_history_status ON history(final_status);
CREATE INDEX IF NOT EXISTS idx_events_created ON events(created_at);

CREATE VIRTUAL TABLE IF NOT EXISTS history_fts USING fts5(
    name,
    url,
    content='history',
    content_rowid='id',
    tokenize='trigram'
);

CREATE TRIGGER IF NOT EXISTS history_ai AFTER INSERT ON history BEGIN
    INSERT INTO history_fts(rowid, name, url) VALUES (new.id, new.name, new.url);
END;

CREATE TRIGGER IF NOT EXISTS history_ad AFTER DELETE ON history BEGIN
    INSERT INTO history_fts(history_fts, rowid, name, url) VALUES ('delete', old.id, old.name, old.url);
END;

CREATE TRIGGER IF NOT EXISTS history_au AFTER UPDATE ON history BEGIN
    INSERT INTO history_fts(history_fts, rowid, name, url) VALUES ('delete', old.id, old.name, old.url);
    INSERT INTO history_fts(rowid, name, url) VALUES (new.id, new.name, new.url);
END;

INSERT INTO history_fts(history_fts) VALUES('rebuild');
"#;

pub const SCHEMA_V4_PRISM_PARITY: &str = r#"
CREATE TABLE IF NOT EXISTS statistics (
    kind TEXT NOT NULL,
    bucket TEXT NOT NULL,
    bytes INTEGER NOT NULL DEFAULT 0,
    count INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (kind, bucket)
);
CREATE INDEX IF NOT EXISTS idx_statistics_kind_bytes ON statistics(kind, bytes DESC);
"#;

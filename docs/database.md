# MDM Database Schema & Persistence

MDM persists all tasks, segments, schedules, settings, and download history inside SQLite in WAL mode, paired with a human-readable `config.toml` mirror for non-secret settings.

---

## Storage Location

Inside `DownloadManager::default_dirs()` data directory (`%LOCALAPPDATA%\Mask\MaskDownloadManager\data\`):

- **`mdm.db`** — Primary SQLite database (`WAL` journal mode, `synchronous = NORMAL`, `foreign_keys = ON`, `busy_timeout = 5000`, `cache_size = -2000` / 2 MiB page cache).
- **`config.toml`** — Non-secret mirror of `AppSettings`.

---

## Schema Tables

Managed by versioned migrations in [`crates/mdm-database/src/migrations/`](../crates/mdm-database/src/migrations/mod.rs) and [`schema.rs`](../crates/mdm-database/src/schema.rs):

| Table | Purpose |
| --- | --- |
| `downloads` | Core task records: ID, name, URL, engine, status, category, paths, sizes, speeds, timestamps, retry counts, checksum verification state, and serialized `StructuredError` JSON |
| `download_segments` | Multi-connection HTTP byte ranges (`start_byte`, `end_byte`, `downloaded_bytes`, `state`) linked by foreign key (`ON DELETE CASCADE`) to `downloads` |
| `engine_metadata` | Engine-specific JSON payloads (`HttpTaskMetadata`, `VideoTaskMetadata`, `TorrentTaskMetadata`) |
| `queue_items` | Queue assignment (`general`, `video`, `torrent`), ordering position, and priority |
| `schedules` | Persisted `ScheduleRule` definitions (`id`, action, repeat mode, local time, bandwidth cap, `next_run_at`, enabled state) |
| `categories` | Automatic file categorization rules, extension lists, and target folders |
| `settings` | Persisted `AppSettings` and `QueueConfig` JSON blobs |
| `history` | Indexed finished/removed task history optimized for 100,000+ rows (`finished_at`, `engine`, `final_status`, searchable name/URL) backed by `history_fts` trigram FTS5 |
| `events` | Per-task diagnostic lifecycle log events |
| `engine_versions` | Discovered binary paths, install source, semantic versions, and last health check results for `yt-dlp`, `ffmpeg`, `aria2`, and `deno` |

---

## Security, Backup & Crash Recovery

- **DPAPI Credential Protection** (`credentials.rs`):
  - HTTP passwords, `Authorization` headers, cookies, and global proxy passwords are encrypted using Windows DPAPI (`CryptProtectData` with `dpapi:v2:` prefix and application entropy; legacy `dpapi:v1:` read fallback only) before hitting SQLite.
  - Plaintext and `b64:v1:` downgrades are strictly rejected.
  - `AppSettings::redacted_for_backup()` and diagnostics scrub all encrypted blobs and credentials before export.
- **Safe Backup & Restore** (`lib.rs`):
  - `backup_to(dest)` uses parameterized SQLite `VACUUM INTO ?1` to write a consistent snapshot to a temporary `.tmp` file first, then atomically replaces the destination via `MoveFileExW` (handling paths containing apostrophes and special characters safely).
  - `restore_from(src)` verifies the source SQLite file read-only before replacing the active database (with a rollback snapshot), and `DownloadManager::restore_database` reloads live tasks, settings, and schedules into memory immediately.
- **Crash Recovery**:
  - On startup, `recover_interrupted_tasks` transitions any mid-flight active tasks (`extracting`, `preparing`, `downloading`, `resuming`, `verifying`, `post_processing`, `pausing`) safely into `paused` so they can resume cleanly without data loss.
- **Background Batch Persistence**:
  - Periodic progress flushes execute `batch_upsert_tasks` inside `tokio::task::spawn_blocking` so SQLite disk writes never stall async engine tasks or the UI loop.

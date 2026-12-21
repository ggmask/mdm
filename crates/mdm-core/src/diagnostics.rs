use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use chrono::Utc;
use mdm_engines::security::{redact_sensitive_text, redact_url_for_logs};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::{EnvFilter, layer::SubscriberExt, util::SubscriberInitExt};

const RING_CAPACITY: usize = 200;
const MAX_LOG_FILE_BYTES: u64 = 5 * 1024 * 1024; // 5 MiB rotation threshold
const DIAGNOSTICS_TAIL_BYTES: u64 = 256 * 1024; // 256 KiB tail read cap

struct LogFileState {
    writer: Option<BufWriter<File>>,
    bytes_written: u64,
}

#[derive(Clone)]
pub struct LogBuffer {
    lines: Arc<Mutex<VecDeque<String>>>,
    file_path: PathBuf,
    file_state: Arc<Mutex<LogFileState>>,
}

impl LogBuffer {
    pub fn new(logs_dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(logs_dir)?;
        let file_path = logs_dir.join("mdm.log");
        let existing_len = std::fs::metadata(&file_path).map(|m| m.len()).unwrap_or(0);
        let writer = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&file_path)
            .ok()
            .map(BufWriter::new);
        Ok(Self {
            lines: Arc::new(Mutex::new(VecDeque::with_capacity(RING_CAPACITY))),
            file_path,
            file_state: Arc::new(Mutex::new(LogFileState {
                writer,
                bytes_written: existing_len,
            })),
        })
    }

    pub fn push_line(&self, line: &str) {
        let redacted = redact_sensitive_text(line);
        if let Ok(mut guard) = self.lines.lock() {
            for l in redacted.lines() {
                if guard.len() >= RING_CAPACITY {
                    guard.pop_front();
                }
                guard.push_back(l.to_string());
            }
        }
        if let Ok(mut fs_guard) = self.file_state.lock() {
            if fs_guard.bytes_written >= MAX_LOG_FILE_BYTES {
                fs_guard.writer = None;
                rotate_log_files(&self.file_path);
                fs_guard.writer = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.file_path)
                    .ok()
                    .map(BufWriter::new);
                fs_guard.bytes_written = 0;
            }
            if let Some(ref mut w) = fs_guard.writer
                && w.write_all(redacted.as_bytes()).is_ok()
            {
                if redacted.contains(" ERROR ") || redacted.contains(" WARN ") {
                    let _ = w.flush();
                }
                fs_guard.bytes_written =
                    fs_guard.bytes_written.saturating_add(redacted.len() as u64);
            }
        }
    }

    pub fn flush(&self) {
        if let Ok(mut fs_guard) = self.file_state.lock()
            && let Some(ref mut w) = fs_guard.writer
        {
            let _ = w.flush();
        }
    }

    pub fn recent_lines(&self) -> Vec<String> {
        self.lines
            .lock()
            .map(|g| g.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn log_file_path(&self) -> &Path {
        &self.file_path
    }
}

fn rotate_log_files(base: &Path) {
    let mut b1 = base.as_os_str().to_os_string();
    b1.push(".1");
    let mut b2 = base.as_os_str().to_os_string();
    b2.push(".2");
    let p1 = PathBuf::from(b1);
    let p2 = PathBuf::from(b2);
    let _ = std::fs::remove_file(&p2);
    if p1.exists() {
        let _ = std::fs::rename(&p1, &p2);
    }
    if base.exists() {
        let _ = std::fs::rename(base, &p1);
    }
}

pub struct RingWriter {
    buf: LogBuffer,
    pending: Vec<u8>,
}

impl Write for RingWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.pending.extend_from_slice(data);
        // Flush complete lines; on drop flush any trailing partial bytes.
        while let Some(pos) = self.pending.iter().position(|&b| b == b'\n') {
            let line_bytes: Vec<u8> = self.pending.drain(..=pos).collect();
            let s = String::from_utf8_lossy(&line_bytes);
            self.buf.push_line(&s);
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if !self.pending.is_empty() {
            let rest = std::mem::take(&mut self.pending);
            let s = String::from_utf8_lossy(&rest);
            self.buf.push_line(&s);
        }
        Ok(())
    }
}

impl Drop for RingWriter {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

impl<'a> MakeWriter<'a> for LogBuffer {
    type Writer = RingWriter;

    fn make_writer(&'a self) -> Self::Writer {
        RingWriter {
            buf: self.clone(),
            pending: Vec::new(),
        }
    }
}

pub fn init_tracing(logs_dir: &Path, level: &str) -> Result<LogBuffer> {
    let buffer = LogBuffer::new(logs_dir)?;
    let filter = EnvFilter::try_from_default_env()
        .or_else(|_| EnvFilter::try_new(level))
        .unwrap_or_else(|_| EnvFilter::new("info"));

    let fmt_layer = tracing_subscriber::fmt::layer()
        .with_writer(buffer.clone())
        .with_ansi(false)
        .with_target(true);

    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(fmt_layer)
        .try_init();

    tracing::info!("Mask Download Manager logging initialized");
    Ok(buffer)
}

fn read_file_tail(path: &Path, max_bytes: u64) -> Option<String> {
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    if len > max_bytes {
        f.seek(SeekFrom::Start(len - max_bytes)).ok()?;
    }
    let mut buf = Vec::with_capacity(len.min(max_bytes) as usize);
    f.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    if len > max_bytes
        && let Some(idx) = text.find('\n')
    {
        Some(text[idx + 1..].to_string())
    } else {
        Some(text)
    }
}

/// Exports a redacted diagnostic report containing startup/engine diagnostics,
/// database integrity info, and sanitized logs (never cookies/auth/passwords).
pub fn export_redacted_diagnostics(
    destination: &Path,
    log_buffer: &LogBuffer,
    db_integrity: &str,
    engine_summary: &str,
) -> Result<()> {
    let mut report = String::new();
    report.push_str(&format!(
        "=== Mask Download Manager Diagnostics ===\nExported: {}\nDB Integrity: {}\n\n=== Engines ===\n{}\n\n=== Recent Logs (Redacted) ===\n",
        Utc::now().to_rfc3339(),
        db_integrity,
        engine_summary
    ));

    log_buffer.flush();
    if let Some(tail) = read_file_tail(log_buffer.log_file_path(), DIAGNOSTICS_TAIL_BYTES) {
        let lines: Vec<&str> = tail.lines().rev().take(1000).collect();
        for line in lines.into_iter().rev() {
            let safe = redact_url_for_logs(line);
            let redacted = redact_sensitive_text(&safe);
            report.push_str(redacted.trim_end_matches('\n'));
            report.push('\n');
        }
    } else {
        for line in log_buffer.recent_lines() {
            let redacted = redact_sensitive_text(&line);
            report.push_str(redacted.trim_end_matches('\n'));
            report.push('\n');
        }
    }

    std::fs::write(destination, report)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_preserves_newlines_and_redacts_secrets() {
        let dir = std::env::temp_dir().join(format!("mdm-diag-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let buf = LogBuffer::new(&dir).expect("log buffer");
        buf.push_line("first line ok\n");
        buf.push_line("GET https://example.com/file?token=SECRET123\n");
        buf.push_line("Authorization: Bearer TOPSECRET\n");
        let report_path = dir.join("diag.txt");
        export_redacted_diagnostics(&report_path, &buf, "ok", "yt-dlp: ok").expect("export");
        let content = std::fs::read_to_string(&report_path).expect("read");
        assert!(content.contains("first line ok\n"));
        assert!(!content.contains("SECRET123"));
        assert!(!content.contains("TOPSECRET"));
        assert!(content.contains("[REDACTED SENSITIVE LINE]\n"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

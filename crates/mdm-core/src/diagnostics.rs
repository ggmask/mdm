use std::collections::VecDeque;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use chrono::Utc;
use mdm_engines::security::{redact_sensitive_text, redact_url_for_logs};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::{EnvFilter, layer::SubscriberExt, util::SubscriberInitExt};

const RING_CAPACITY: usize = 500;

#[derive(Clone)]
pub struct LogBuffer {
    lines: Arc<Mutex<VecDeque<String>>>,
    file_path: PathBuf,
}

impl LogBuffer {
    pub fn new(logs_dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(logs_dir)?;
        let file_path = logs_dir.join("mdm.log");
        Ok(Self {
            lines: Arc::new(Mutex::new(VecDeque::with_capacity(RING_CAPACITY))),
            file_path,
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
        if let Ok(mut f) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.file_path)
        {
            let _ = f.write_all(redacted.as_bytes());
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

pub struct RingWriter {
    buf: LogBuffer,
}

impl Write for RingWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let s = String::from_utf8_lossy(data);
        self.buf.push_line(&s);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for LogBuffer {
    type Writer = RingWriter;

    fn make_writer(&'a self) -> Self::Writer {
        RingWriter { buf: self.clone() }
    }
}

pub fn init_tracing(logs_dir: &Path, level: &str) -> Result<LogBuffer> {
    let buffer = LogBuffer::new(logs_dir)?;
    let filter = EnvFilter::try_new(level).unwrap_or_else(|_| EnvFilter::new("info"));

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

    if let Ok(file_contents) = std::fs::read_to_string(log_buffer.log_file_path()) {
        let lines: Vec<&str> = file_contents.lines().rev().take(1000).collect();
        for line in lines.into_iter().rev() {
            let safe = redact_url_for_logs(line);
            report.push_str(&redact_sensitive_text(&safe));
        }
    } else {
        for line in log_buffer.recent_lines() {
            report.push_str(&redact_sensitive_text(&line));
        }
    }

    std::fs::write(destination, report)?;
    Ok(())
}

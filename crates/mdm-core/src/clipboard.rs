use std::collections::HashSet;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use mdm_models::{AppEvent, ClipboardCandidate, ClipboardSettings, DownloadEngineKind};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::events::EventBus;

#[derive(Default)]
struct ClipboardSignalState {
    enabled: bool,
    stopped: bool,
}

/// Lightweight condvar signal that parks the clipboard monitor thread completely
/// while monitoring is disabled (zero wakeups, zero polling CPU).
#[derive(Clone)]
pub struct ClipboardControl {
    inner: Arc<(Mutex<ClipboardSignalState>, Condvar)>,
}

impl ClipboardControl {
    fn new(initial_enabled: bool) -> Self {
        Self {
            inner: Arc::new((
                Mutex::new(ClipboardSignalState {
                    enabled: initial_enabled,
                    stopped: false,
                }),
                Condvar::new(),
            )),
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        let (lock, cv) = &*self.inner;
        if let Ok(mut state) = lock.lock()
            && state.enabled != enabled
        {
            state.enabled = enabled;
            cv.notify_all();
        }
    }

    pub fn stop(&self) {
        let (lock, cv) = &*self.inner;
        if let Ok(mut state) = lock.lock() {
            state.stopped = true;
            cv.notify_all();
        }
    }
}

const VIDEO_HOSTS: &[&str] = &[
    "youtube.com",
    "youtu.be",
    "vimeo.com",
    "dailymotion.com",
    "soundcloud.com",
    "twitch.tv",
    "reddit.com",
    "instagram.com",
    "facebook.com",
    "tiktok.com",
    "x.com",
    "twitter.com",
    "bilibili.com",
    "rumble.com",
    "odysee.com",
    "streamable.com",
    "bandcamp.com",
];

/// Zero-allocation domain suffix check (`example.com` matches `example.com` and
/// `sub.example.com`, but NOT `notexample.com`).
pub fn matches_domain(host: &str, domain: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    let d = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    if d.is_empty() {
        return false;
    }
    if h == d {
        return true;
    }
    h.len() > d.len() && h.ends_with(&d) && h.as_bytes()[h.len() - d.len() - 1] == b'.'
}

/// Normalizes a URL or magnet URI for duplicate detection in clipboard monitoring.
/// Trims whitespace/quotes, lowercases scheme/host via `Url::parse`, and extracts
/// the canonical lowercase `btih` info-hash for magnet links.
pub fn normalize_url_key(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some((_, query)) = lower.split_once('?')
        && lower.starts_with("magnet:?")
    {
        for param in query.split('&') {
            if let Some(hash) = param.strip_prefix("xt=urn:btih:")
                && !hash.is_empty()
            {
                return format!("magnet:?xt=urn:btih:{hash}");
            }
        }
        return lower;
    }
    if let Ok(parsed) = Url::parse(trimmed) {
        return parsed.into();
    }
    trimmed.to_string()
}

pub fn classify_url(raw: &str) -> Option<DownloadEngineKind> {
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() || trimmed.contains('\n') {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("magnet:?") {
        return Some(DownloadEngineKind::Torrent);
    }
    if lower.ends_with(".torrent") && !trimmed.contains('\r') {
        return Some(DownloadEngineKind::Torrent);
    }
    if trimmed.contains(' ') {
        return None;
    }

    let parsed = Url::parse(trimmed).ok()?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" && scheme != "ftp" {
        return None;
    }
    let host = parsed.host_str()?;
    let path = parsed.path().to_ascii_lowercase();

    if path.ends_with(".torrent") {
        return Some(DownloadEngineKind::Torrent);
    }

    if VIDEO_HOSTS.iter().any(|&vh| matches_domain(host, vh)) {
        return Some(DownloadEngineKind::Video);
    }

    Some(DownloadEngineKind::Http)
}

pub fn spawn_clipboard_monitor(
    initial_enabled: bool,
    settings_lock: Arc<RwLock<ClipboardSettings>>,
    known_urls: Arc<RwLock<HashSet<String>>>,
    events: EventBus,
    cancel: CancellationToken,
) -> ClipboardControl {
    let control = ClipboardControl::new(initial_enabled);
    let signal = control.inner.clone();
    let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(16);

    // Park the OS thread completely on a Condvar while clipboard monitoring is disabled
    // (dropping the `arboard::Clipboard` handle) so idle usage is zero wakeups & zero CPU.
    let cancel_thread = cancel.clone();
    std::thread::Builder::new()
        .name("mdm-clipboard".to_string())
        .spawn(move || {
            let mut cb: Option<arboard::Clipboard> = None;
            loop {
                let is_enabled = {
                    let (lock, cv) = &*signal;
                    let Ok(mut state) = lock.lock() else {
                        break;
                    };
                    while !state.enabled && !state.stopped && !cancel_thread.is_cancelled() {
                        cb = None;
                        state = match cv.wait(state) {
                            Ok(s) => s,
                            Err(_) => return,
                        };
                    }
                    if state.stopped || cancel_thread.is_cancelled() {
                        break;
                    }
                    state.enabled
                };

                if is_enabled {
                    if cb.is_none() {
                        cb = arboard::Clipboard::new().ok();
                    }
                    if let Some(ref mut clipboard) = cb
                        && let Ok(text) = clipboard.get_text()
                    {
                        let _ = tx.try_send(text);
                    }
                }

                let (lock, cv) = &*signal;
                if let Ok(state) = lock.lock() {
                    if state.stopped || cancel_thread.is_cancelled() {
                        break;
                    }
                    let _ = cv.wait_timeout(state, Duration::from_millis(900));
                }
            }
        })
        .ok();

    tokio::spawn(async move {
        let mut last_seen = String::new();
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                Some(text) = rx.recv() => {
                    let cfg = settings_lock.read().await.clone();
                    if !cfg.enabled {
                        continue;
                    }
                    // Strip surrounding quotes consistently before classification,
                    // ignored-domain check, duplicate check, and emitting the event.
                    let trimmed = text.trim().trim_matches('"').trim().to_string();
                    if trimmed.is_empty() || trimmed == last_seen {
                        continue;
                    }
                    last_seen = trimmed.clone();

                    let Some(engine_kind) = classify_url(&trimmed) else {
                        continue;
                    };

                    if let Ok(parsed) = Url::parse(&trimmed)
                        && let Some(host) = parsed.host_str()
                        && cfg
                            .ignored_domains
                            .iter()
                            .any(|d| matches_domain(host, d))
                    {
                        continue;
                    }

                    let dedup_key = normalize_url_key(&trimmed);
                    if cfg.ignore_duplicate_urls && known_urls.read().await.contains(&dedup_key) {
                        continue;
                    }

                    events.publish(AppEvent::ClipboardUrlDetected(ClipboardCandidate {
                        url: trimmed,
                        detected_engine: engine_kind,
                    }));
                }
            }
        }
    });

    control
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_matching_respects_boundaries() {
        assert!(matches_domain("youtube.com", "youtube.com"));
        assert!(matches_domain("www.youtube.com.", "youtube.com"));
        assert!(!matches_domain("notyoutube.com", "youtube.com"));
        assert_eq!(
            classify_url("\"https://www.youtube.com/watch?v=1\""),
            Some(DownloadEngineKind::Video)
        );
    }

    #[test]
    fn normalize_url_key_handles_casing_quotes_and_magnets() {
        assert_eq!(
            normalize_url_key("  \"HTTPS://Example.COM:443/file.zip\"  "),
            "https://example.com/file.zip"
        );
        assert_eq!(
            normalize_url_key("magnet:?xt=urn:btih:ABCDEF1234&dn=Movie&tr=udp://a"),
            normalize_url_key("magnet:?dn=Other&xt=urn:btih:abcdef1234")
        );
    }
}

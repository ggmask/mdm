use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use mdm_models::{AppEvent, ClipboardCandidate, ClipboardSettings, DownloadEngineKind};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::events::EventBus;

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
    settings_lock: Arc<RwLock<ClipboardSettings>>,
    known_urls: Arc<RwLock<HashSet<String>>>,
    events: EventBus,
    cancel: CancellationToken,
) {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(16);
    let (enabled_tx, enabled_rx) = std::sync::mpsc::channel::<bool>();

    // Reuse a single `arboard::Clipboard` handle on a dedicated OS thread instead of
    // creating a brand-new clipboard handle via `spawn_blocking` every 900 ms.
    let cancel_thread = cancel.clone();
    std::thread::Builder::new()
        .name("mdm-clipboard".to_string())
        .spawn(move || {
            let mut cb = arboard::Clipboard::new().ok();
            let mut enabled = false;
            loop {
                if cancel_thread.is_cancelled() {
                    break;
                }
                while let Ok(next) = enabled_rx.try_recv() {
                    enabled = next;
                }
                if enabled {
                    if cb.is_none() {
                        cb = arboard::Clipboard::new().ok();
                    }
                    if let Some(ref mut clipboard) = cb
                        && let Ok(text) = clipboard.get_text()
                    {
                        let _ = tx.try_send(text);
                    }
                }
                std::thread::sleep(Duration::from_millis(900));
            }
        })
        .ok();

    tokio::spawn(async move {
        let mut last_seen = String::new();
        let mut last_enabled = false;
        let mut sync_tick = tokio::time::interval(Duration::from_millis(500));
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = sync_tick.tick() => {
                    let now_enabled = settings_lock.read().await.enabled;
                    if now_enabled != last_enabled {
                        last_enabled = now_enabled;
                        let _ = enabled_tx.send(now_enabled);
                    }
                }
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

                    if cfg.ignore_duplicate_urls && known_urls.read().await.contains(&trimmed) {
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
}

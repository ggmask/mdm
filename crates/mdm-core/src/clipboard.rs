use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use mdm_models::{AppEvent, ClipboardCandidate, ClipboardSettings, DownloadEngineKind};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::events::EventBus;

pub fn classify_url(raw: &str) -> Option<DownloadEngineKind> {
    let trimmed = raw.trim().trim_matches('"');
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
    let host = parsed.host_str()?.to_ascii_lowercase();
    let path = parsed.path().to_ascii_lowercase();

    if path.ends_with(".torrent") {
        return Some(DownloadEngineKind::Torrent);
    }

    let video_hosts = [
        "youtube.com",
        "www.youtube.com",
        "m.youtube.com",
        "youtu.be",
        "vimeo.com",
        "dailymotion.com",
        "soundcloud.com",
        "twitch.tv",
        "www.twitch.tv",
        "reddit.com",
        "www.reddit.com",
        "instagram.com",
        "www.instagram.com",
        "facebook.com",
        "www.facebook.com",
        "tiktok.com",
        "www.tiktok.com",
        "x.com",
        "twitter.com",
        "bilibili.com",
        "www.bilibili.com",
        "rumble.com",
        "odysee.com",
        "streamable.com",
        "bandcamp.com",
    ];
    if video_hosts
        .iter()
        .any(|&vh| host == vh || host.ends_with(&format!(".{vh}")))
    {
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
    tokio::spawn(async move {
        let mut last_seen = String::new();
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = tokio::time::sleep(Duration::from_millis(900)) => {}
            }

            let cfg = settings_lock.read().await.clone();
            if !cfg.enabled {
                continue;
            }

            let clip_text = tokio::task::spawn_blocking(|| {
                let mut cb = arboard::Clipboard::new().ok()?;
                cb.get_text().ok()
            })
            .await
            .ok()
            .flatten();

            let Some(text) = clip_text else {
                continue;
            };
            let trimmed = text.trim().to_string();
            if trimmed.is_empty() || trimmed == last_seen {
                continue;
            }
            last_seen = trimmed.clone();

            let Some(engine_kind) = classify_url(&trimmed) else {
                continue;
            };

            if let Ok(parsed) = Url::parse(&trimmed)
                && let Some(host) = parsed.host_str()
            {
                let hl = host.to_ascii_lowercase();
                if cfg.ignored_domains.iter().any(|d| {
                    let dl = d.trim().to_ascii_lowercase();
                    !dl.is_empty() && (hl == dl || hl.ends_with(&format!(".{dl}")))
                }) {
                    continue;
                }
            }

            if cfg.ignore_duplicate_urls && known_urls.read().await.contains(&trimmed) {
                continue;
            }

            events.publish(AppEvent::ClipboardUrlDetected(ClipboardCandidate {
                url: trimmed,
                detected_engine: engine_kind,
            }));
        }
    });
}

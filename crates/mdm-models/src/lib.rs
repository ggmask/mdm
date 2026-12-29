pub mod download;
pub mod error;
pub mod events;
pub mod queue;
pub mod schedule;
pub mod settings;
pub mod stats;
pub mod torrent;
pub mod video;

pub use download::*;
pub use error::*;
pub use events::*;
pub use queue::*;
pub use schedule::*;
pub use settings::*;
pub use stats::*;
pub use torrent::*;
pub use video::*;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn file_category_handles_extensionless_and_dotted_dirs() {
        assert_eq!(
            FileCategory::detect(DownloadEngineKind::Http, "mp4"),
            FileCategory::Others
        );
        assert_eq!(
            FileCategory::detect(DownloadEngineKind::Http, "dir.v2/readme"),
            FileCategory::Others
        );
        assert_eq!(
            FileCategory::detect(DownloadEngineKind::Http, "archive.TAR.GZ"),
            FileCategory::Archives
        );
    }

    #[test]
    fn torrent_executable_check_blocks_windows_bypass_and_new_exts() {
        assert!(TorrentPreview::is_executable_name("payload.exe."));
        assert!(TorrentPreview::is_executable_name("payload.exe   "));
        assert!(TorrentPreview::is_executable_name("shortcut.lnk"));
        assert!(TorrentPreview::is_executable_name("tweaks.reg"));
        assert!(TorrentPreview::is_executable_name("app.msixbundle"));
        assert!(!TorrentPreview::is_executable_name("movie.mkv"));
    }

    #[test]
    fn segment_total_bytes_returns_zero_for_inverted_range() {
        let seg = DownloadSegment {
            id: 1,
            task_id: "t1".into(),
            segment_index: 0,
            start_byte: 500,
            end_byte: 100,
            downloaded_bytes: 0,
            state: SegmentState::Pending,
        };
        assert_eq!(seg.total_bytes(), 0);
        assert_eq!(seg.progress_fraction(), 0.0);
    }

    #[test]
    fn redacted_settings_scrubs_proxy_userinfo_and_ytdlp_secrets() {
        let mut s = AppSettings::default_with_dirs(
            PathBuf::from("C:\\Downloads"),
            PathBuf::from("C:\\Data"),
        );
        s.network.proxy_url = "http://alice:hunter2@proxy.example.com:8080".into();
        s.video.extra_ytdlp_args =
            "--retries 5 --password=supersecret --add-header Authorization:BearerX".into();
        let red = s.redacted_for_backup();
        assert!(!red.network.proxy_url.contains("hunter2"));
        assert!(red.network.proxy_url.contains("REDACTED@"));
        assert!(!red.video.extra_ytdlp_args.contains("supersecret"));
        assert!(!red.video.extra_ytdlp_args.contains("BearerX"));
        assert!(red.video.extra_ytdlp_args.contains("--retries 5"));
    }
}

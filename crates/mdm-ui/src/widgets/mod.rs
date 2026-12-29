use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui::{CornerRadius, RichText, Ui};
use egui_plot::{Legend, Line, Plot, PlotPoints};
use mdm_models::{
    AudioOutputFormat, ClipboardCandidate, DownloadEngineKind, DownloadSegment, DownloadState,
    DownloadTask, EngineBinaryInfo, EngineMetadata, ManagedEngineKind, NewHttpDownloadRequest,
    NewTorrentDownloadRequest, NewVideoDownloadRequest, Priority, SpeedSample, StructuredError,
    TaskEventRecord, TorrentPreview, VideoAnalysis, VideoOutputFormat, VideoQualityPreset,
    VideoSettings,
};

use crate::components::{
    UiCommand, animated_progress_bar, danger_icon_button, format_bytes, format_duration,
    format_speed, icon_action_button, primary_icon_button, secondary_button, secondary_icon_button,
    section_card, status_badge,
};
use crate::icons::{Icon, IconName};
use crate::theme::MdmPalette;

pub fn network_speed_graph(
    ui: &mut Ui,
    palette: &MdmPalette,
    samples: &[SpeedSample],
    window_secs: u32,
    peak_dl: u64,
    peak_ul: u64,
) {
    section_card(ui, palette, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Network Throughput")
                    .size(14.5)
                    .strong()
                    .color(palette.text_primary),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("Peak {}", format_speed(peak_ul)))
                        .size(12.0)
                        .color(palette.info),
                );
                Icon::new(IconName::ArrowUp)
                    .size(13.0)
                    .color(palette.info)
                    .paint(ui);
                ui.label(RichText::new("·").size(12.0).color(palette.text_muted));
                ui.label(
                    RichText::new(format!("Peak {}", format_speed(peak_dl)))
                        .size(12.0)
                        .color(palette.accent),
                );
                Icon::new(IconName::ArrowDown)
                    .size(13.0)
                    .color(palette.accent)
                    .paint(ui);
            });
        });
        ui.add_space(4.0);

        let latest_t = samples.last().map(|s| s.timestamp_secs).unwrap_or(0.0);
        let min_t = (latest_t - window_secs as f64).max(0.0);

        let dl_pts: PlotPoints = samples
            .iter()
            .filter(|s| s.timestamp_secs >= min_t)
            .map(|s| [s.timestamp_secs - min_t, s.download_bps as f64 / 1024.0])
            .collect();
        let ul_pts: PlotPoints = samples
            .iter()
            .filter(|s| s.timestamp_secs >= min_t)
            .map(|s| [s.timestamp_secs - min_t, s.upload_bps as f64 / 1024.0])
            .collect();

        Plot::new("mdm_network_speed_plot")
            .height(118.0)
            .show_axes([true, true])
            .allow_zoom(false)
            .allow_drag(false)
            .allow_scroll(false)
            .y_axis_label("KB/s")
            .legend(Legend::default())
            .show(ui, |plot_ui| {
                plot_ui.line(
                    Line::new("Download (KB/s)", dl_pts)
                        .color(palette.accent)
                        .width(2.0),
                );
                plot_ui.line(
                    Line::new("Upload (KB/s)", ul_pts)
                        .color(palette.info)
                        .width(1.6),
                );
            });
    });
}

#[allow(clippy::too_many_arguments)]
pub fn task_details_panel(
    ui: &mut Ui,
    palette: &MdmPalette,
    task: &DownloadTask,
    segments: &[DownloadSegment],
    events: &[TaskEventRecord],
    speed_limit_input: &mut String,
    torrent_selected_draft: &mut Option<(String, BTreeSet<usize>)>,
    commands: &mut Vec<UiCommand>,
    close_requested: &mut bool,
) {
    section_card(ui, palette, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Inspector")
                    .size(15.0)
                    .strong()
                    .color(palette.text_primary),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_action_button(
                    ui,
                    palette,
                    IconName::X,
                    "Close inspector",
                    palette.text_primary,
                )
                .clicked()
                {
                    *close_requested = true;
                }
            });
        });
        ui.add_space(6.0);

        ui.horizontal_wrapped(|ui| {
            if task.status.can_pause()
                && secondary_icon_button(ui, palette, IconName::Pause, "Pause").clicked()
            {
                commands.push(UiCommand::PauseTask(task.id.clone()));
            } else if task.status.can_resume()
                && primary_icon_button(
                    ui,
                    palette,
                    IconName::Play,
                    if task.status == DownloadState::Paused {
                        "Resume"
                    } else {
                        "Start"
                    },
                )
                .clicked()
            {
                if task.status == DownloadState::Paused {
                    commands.push(UiCommand::ResumeTask(task.id.clone()));
                } else {
                    commands.push(UiCommand::StartTask(task.id.clone()));
                }
            } else if task.status.can_retry()
                && primary_icon_button(ui, palette, IconName::RefreshCw, "Retry").clicked()
            {
                commands.push(UiCommand::RetryTask(task.id.clone()));
            }
            if task.status.can_cancel()
                && danger_icon_button(ui, palette, IconName::X, "Cancel")
                    .on_hover_text("Cancel this download")
                    .clicked()
            {
                commands.push(UiCommand::CancelTask(task.id.clone()));
            }
            if task.status == DownloadState::Completed {
                if secondary_icon_button(ui, palette, IconName::File, "Open").clicked() {
                    commands.push(UiCommand::OpenFile(task.id.clone()));
                }
                if secondary_icon_button(ui, palette, IconName::FolderOpen, "Folder").clicked() {
                    commands.push(UiCommand::OpenFolder(task.id.clone()));
                }
            }
        });
        ui.add_space(6.0);

        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("details_kv_grid")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    kv_row(ui, palette, "File name", &task.name);
                    kv_row(ui, palette, "Source URL", &task.url);
                    kv_row(
                        ui,
                        palette,
                        "Destination",
                        &task.file_path.to_string_lossy(),
                    );
                    kv_row(ui, palette, "Engine", task.engine.label());
                    kv_row(ui, palette, "Status", task.status.label());
                    kv_row(ui, palette, "Category", task.category.label());
                    kv_row(
                        ui,
                        palette,
                        "Size",
                        &match task.total_size {
                            Some(t) => format!(
                                "{} / {}",
                                format_bytes(task.downloaded_size),
                                format_bytes(t)
                            ),
                            None => format_bytes(task.downloaded_size),
                        },
                    );
                    kv_row(ui, palette, "Current speed", &format_speed(task.speed_bps));
                    kv_row(
                        ui,
                        palette,
                        "Average speed",
                        &format_speed(task.average_speed_bps),
                    );
                    kv_row(ui, palette, "Connections", &task.connections.to_string());
                    kv_row(
                        ui,
                        palette,
                        "Created",
                        &task.created_at.format("%Y-%m-%d %H:%M:%S UTC").to_string(),
                    );
                    if let Some(st) = task.started_at {
                        kv_row(
                            ui,
                            palette,
                            "Started",
                            &st.format("%Y-%m-%d %H:%M:%S UTC").to_string(),
                        );
                    }
                    if let Some(ct) = task.completed_at {
                        kv_row(
                            ui,
                            palette,
                            "Completed",
                            &ct.format("%Y-%m-%d %H:%M:%S UTC").to_string(),
                        );
                    }
                    if let Some(v) = task.checksum_verified {
                        kv_row(
                            ui,
                            palette,
                            "SHA-256",
                            if v { "Verified OK" } else { "Mismatch" },
                        );
                    }
                });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Task speed limit (KB/s, 0=unlimited):").size(12.0));
                ui.add(egui::TextEdit::singleline(speed_limit_input).desired_width(80.0));
                if ui.button("Apply").clicked() {
                    let kb = speed_limit_input.trim().parse::<u64>().unwrap_or(0);
                    commands.push(UiCommand::SetTaskSpeedLimit {
                        id: task.id.clone(),
                        limit_bps: if kb == 0 { None } else { Some(kb * 1024) },
                    });
                }
            });

            if task.status == DownloadState::Completed {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Move File to Another Folder...").clicked()
                        && let Some(dir) = rfd::FileDialog::new().pick_folder()
                    {
                        commands.push(UiCommand::MoveCompletedFile {
                            id: task.id.clone(),
                            dir,
                        });
                    }
                    if ui.button("Verify SHA-256").clicked() {
                        commands.push(UiCommand::VerifyTaskSha256(task.id.clone()));
                    }
                });
            }

            if matches!(task.status, DownloadState::Paused | DownloadState::Failed)
                && task.engine != DownloadEngineKind::Torrent
            {
                ui.add_space(6.0);
                if secondary_icon_button(ui, palette, IconName::RefreshCw, "Refresh URL / Auth...")
                    .clicked()
                {
                    commands.push(UiCommand::OpenRefreshUrlModal(task.id.clone()));
                }
            }

            if let Some(ref err) = task.error {
                ui.add_space(10.0);
                ui.label(
                    RichText::new(format!("Error: {}", err.category.label()))
                        .strong()
                        .color(palette.danger),
                );
                ui.label(RichText::new(&err.message).color(palette.text_primary));
                ui.label(
                    RichText::new(format!("Suggested action: {}", err.suggested_action))
                        .size(12.0)
                        .color(palette.warning),
                );
                ui.collapsing("Technical details", |ui| {
                    ui.label(RichText::new(&err.technical_details).monospace().size(11.0));
                });
            }

            if !segments.is_empty() {
                ui.add_space(10.0);
                ui.label(RichText::new(format!("HTTP Segments ({})", segments.len())).strong());
                for seg in segments {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("#{}", seg.segment_index + 1))
                                .monospace()
                                .size(11.0),
                        );
                        animated_progress_bar(
                            ui,
                            palette,
                            seg.progress_fraction(),
                            false,
                            palette.accent,
                            6.0,
                        );
                    });
                }
            }

            if let EngineMetadata::Torrent(ref tm) = task.metadata {
                ui.add_space(10.0);
                ui.label(
                    RichText::new(format!(
                        "Torrent Info — Peers: {}, Seeds: {}, Ratio: {:.2}",
                        tm.peers, tm.seeds, tm.ratio
                    ))
                    .strong(),
                );
                if tm.is_seeding && ui.button("Stop Seeding").clicked() {
                    commands.push(UiCommand::StopTorrentSeeding(task.id.clone()));
                }
                if !tm.files.is_empty() {
                    let needs_init = torrent_selected_draft
                        .as_ref()
                        .is_none_or(|(tid, _)| tid != &task.id);
                    if needs_init {
                        let initial: BTreeSet<usize> = tm
                            .files
                            .iter()
                            .filter(|f| f.selected)
                            .map(|f| f.index)
                            .collect();
                        *torrent_selected_draft = Some((task.id.clone(), initial));
                    }
                    ui.collapsing(format!("Torrent Files ({})", tm.files.len()), |ui| {
                        if let Some((_, sel_set)) = torrent_selected_draft {
                            for f in &tm.files {
                                let mut checked = sel_set.contains(&f.index);
                                let lbl = format!(
                                    "{} ({} / {})",
                                    f.path,
                                    format_bytes(f.completed_bytes),
                                    format_bytes(f.size_bytes)
                                );
                                if ui.checkbox(&mut checked, lbl).changed() {
                                    if checked {
                                        sel_set.insert(f.index);
                                    } else {
                                        sel_set.remove(&f.index);
                                    }
                                }
                            }
                            if !sel_set.is_empty()
                                && secondary_icon_button(
                                    ui,
                                    palette,
                                    IconName::Save,
                                    "Apply File Selection",
                                )
                                .clicked()
                            {
                                commands.push(UiCommand::UpdateTorrentFiles {
                                    id: task.id.clone(),
                                    selected_indices: sel_set.iter().copied().collect(),
                                });
                            }
                        }
                    });
                }
            }

            if !events.is_empty() {
                ui.add_space(10.0);
                ui.collapsing(format!("Task Event Log ({})", events.len()), |ui| {
                    for ev in events.iter().take(20) {
                        ui.label(
                            RichText::new(format!(
                                "{} [{}] {}",
                                ev.created_at.format("%H:%M:%S"),
                                ev.event_type,
                                ev.message
                            ))
                            .size(11.0)
                            .color(palette.text_muted),
                        );
                    }
                });
            }
        });
    });
}

fn kv_row(ui: &mut Ui, palette: &MdmPalette, k: &str, v: &str) {
    ui.label(RichText::new(k).size(12.0).color(palette.text_muted));
    ui.add(egui::Label::new(RichText::new(v).size(12.0).color(palette.text_primary)).wrap());
    ui.end_row();
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddUrlMode {
    Auto,
    Direct,
    Video,
    Torrent,
    Batch,
}

#[derive(Debug, Clone)]
pub struct AddHttpDialogState {
    pub open: bool,
    pub url: String,
    pub mode: AddUrlMode,
    pub batch_urls: String,
    pub filename: String,
    pub save_dir: PathBuf,
    pub torrent_save_dir: PathBuf,
    pub connections: u16,
    pub priority: Priority,
    pub checksum_sha256: String,
    pub referer: String,
    pub user_agent: String,
    pub cookies: String,
    pub auth_username: String,
    pub auth_password: String,
    pub custom_headers_raw: String,
    pub proxy_url: String,
    pub auto_start: bool,
    pub auto_extract_archive: bool,

    // Video extraction & options inside the unified Add New Download window.
    pub last_analyzed_url: String,
    pub pending_analyze_url: String,
    pub url_last_edited_at: Option<Instant>,
    pub analyze_request_id: u64,
    pub analyze_playlist: bool,
    pub analyzing: bool,
    pub analysis: Option<VideoAnalysis>,
    pub analysis_error: Option<StructuredError>,
    pub quality: VideoQualityPreset,
    pub custom_format_id: String,
    pub video_format: VideoOutputFormat,
    pub audio_only: bool,
    pub audio_format: AudioOutputFormat,
    pub audio_bitrate_kbps: u32,
    pub embed_subtitles: bool,
    pub external_subtitles: bool,
    pub auto_subtitles: bool,
    pub subtitle_lang: String,
    pub embed_thumbnail: bool,
    pub embed_metadata: bool,
    pub embed_chapters: bool,
    pub organize_playlist_folder: bool,
    pub playlist_range_text: String,
    pub cookies_from_browser: String,
    pub cookies_file_path: String,

    // Torrent / Magnet inspection & options inside the unified Add New Download window.
    pub torrent_is_file: bool,
    pub last_inspected_torrent: String,
    pub loading_torrent_preview: bool,
    pub torrent_preview: Option<TorrentPreview>,
    pub torrent_error: Option<StructuredError>,
    pub torrent_max_dl_kbps: String,
    pub torrent_max_ul_kbps: String,
    pub torrent_seed_ratio: String,
}

impl AddHttpDialogState {
    pub fn new(default_dir: PathBuf, torrent_dir: PathBuf, default_conns: u16) -> Self {
        Self {
            open: false,
            url: String::new(),
            mode: AddUrlMode::Auto,
            batch_urls: String::new(),
            filename: String::new(),
            save_dir: default_dir,
            torrent_save_dir: torrent_dir,
            connections: default_conns,
            priority: Priority::Normal,
            checksum_sha256: String::new(),
            referer: String::new(),
            user_agent: String::new(),
            cookies: String::new(),
            auth_username: String::new(),
            auth_password: String::new(),
            custom_headers_raw: String::new(),
            proxy_url: String::new(),
            auto_start: true,
            auto_extract_archive: false,
            last_analyzed_url: String::new(),
            pending_analyze_url: String::new(),
            url_last_edited_at: None,
            analyze_request_id: 0,
            analyze_playlist: false,
            analyzing: false,
            analysis: None,
            analysis_error: None,
            quality: VideoQualityPreset::Fhd1080p,
            custom_format_id: String::new(),
            video_format: VideoOutputFormat::Mp4,
            audio_only: false,
            audio_format: AudioOutputFormat::Mp3,
            audio_bitrate_kbps: 192,
            embed_subtitles: false,
            external_subtitles: false,
            auto_subtitles: false,
            subtitle_lang: "en".to_string(),
            embed_thumbnail: true,
            embed_metadata: true,
            embed_chapters: true,
            organize_playlist_folder: true,
            playlist_range_text: String::new(),
            cookies_from_browser: String::new(),
            cookies_file_path: String::new(),
            torrent_is_file: false,
            last_inspected_torrent: String::new(),
            loading_torrent_preview: false,
            torrent_preview: None,
            torrent_error: None,
            torrent_max_dl_kbps: String::new(),
            torrent_max_ul_kbps: String::new(),
            torrent_seed_ratio: String::new(),
        }
    }

    /// Clears all per-download input and preview fields while preserving user defaults
    /// (save directories, default connections, auto-start, and video preferences).
    pub fn clear_inputs(&mut self) {
        self.url.clear();
        self.batch_urls.clear();
        self.filename.clear();
        self.checksum_sha256.clear();
        self.referer.clear();
        self.user_agent.clear();
        self.cookies.clear();
        self.auth_username.clear();
        self.auth_password.clear();
        self.custom_headers_raw.clear();
        self.proxy_url.clear();
        self.auto_extract_archive = false;
        self.last_analyzed_url.clear();
        self.pending_analyze_url.clear();
        self.url_last_edited_at = None;
        self.analyze_request_id = self.analyze_request_id.wrapping_add(1);
        self.analyze_playlist = false;
        self.analyzing = false;
        self.analysis = None;
        self.analysis_error = None;
        self.custom_format_id.clear();
        self.audio_only = false;
        self.playlist_range_text.clear();
        self.torrent_is_file = false;
        self.last_inspected_torrent.clear();
        self.loading_torrent_preview = false;
        self.torrent_preview = None;
        self.torrent_error = None;
        self.torrent_max_dl_kbps.clear();
        self.torrent_max_ul_kbps.clear();
        self.torrent_seed_ratio.clear();
    }

    /// Syncs video modal defaults from persisted application `VideoSettings`.
    pub fn apply_video_settings(&mut self, v: &VideoSettings) {
        self.quality = v.default_quality;
        self.video_format = v.default_video_format;
        self.audio_format = v.default_audio_format;
        self.audio_bitrate_kbps = v.default_audio_bitrate_kbps;
        self.embed_subtitles = v.download_subtitles_by_default;
        self.subtitle_lang = v.subtitle_language.clone();
        self.embed_thumbnail = v.embed_thumbnail;
        self.embed_metadata = v.embed_metadata;
        self.organize_playlist_folder = v.organize_playlists_in_folders;
    }

    pub fn parse_custom_headers(&self) -> BTreeMap<String, String> {
        let mut custom_headers = BTreeMap::new();
        for line in self.custom_headers_raw.lines() {
            if let Some((k, v)) = line.split_once(':') {
                let kt = k.trim();
                let vt = v.trim();
                if !kt.is_empty() {
                    custom_headers.insert(kt.to_string(), vt.to_string());
                }
            }
        }
        custom_headers
    }

    pub fn to_request(&self) -> NewHttpDownloadRequest {
        NewHttpDownloadRequest {
            url: self.url.trim().to_string(),
            filename: (!self.filename.trim().is_empty()).then(|| self.filename.trim().to_string()),
            save_dir: Some(self.save_dir.clone()),
            connections: Some(self.connections),
            priority: self.priority,
            max_speed_bps: None,
            checksum_sha256: (!self.checksum_sha256.trim().is_empty())
                .then(|| self.checksum_sha256.trim().to_string()),
            custom_headers: self.parse_custom_headers(),
            user_agent: (!self.user_agent.trim().is_empty())
                .then(|| self.user_agent.trim().to_string()),
            referer: (!self.referer.trim().is_empty()).then(|| self.referer.trim().to_string()),
            cookies: (!self.cookies.trim().is_empty()).then(|| self.cookies.trim().to_string()),
            auth_username: (!self.auth_username.trim().is_empty())
                .then(|| self.auth_username.trim().to_string()),
            auth_password: (!self.auth_password.is_empty()).then(|| self.auth_password.clone()),
            auth_header: None,
            proxy_url: (!self.proxy_url.trim().is_empty())
                .then(|| self.proxy_url.trim().to_string()),
            auto_start: self.auto_start,
            auto_extract_archive: self.auto_extract_archive,
            duplicate_override: None,
            mirrors: Vec::new(),
        }
    }

    pub fn to_video_request(&self) -> NewVideoDownloadRequest {
        let (
            title,
            playlist_title,
            selected_indices,
            playlist_entries,
            uploader,
            duration_secs,
            thumbnail_url,
        ) = if let Some(ref a) = self.analysis {
            let sel: Vec<u32> = if a.is_playlist {
                a.entries
                    .iter()
                    .filter(|e| e.selected)
                    .map(|e| e.index)
                    .collect()
            } else {
                Vec::new()
            };
            let entries = if a.is_playlist {
                a.entries.clone()
            } else {
                Vec::new()
            };
            (
                Some(a.title.clone()),
                if a.is_playlist {
                    Some(a.title.clone())
                } else {
                    None
                },
                sel,
                entries,
                a.uploader.clone(),
                a.duration_secs,
                a.thumbnail_url.clone(),
            )
        } else {
            (None, None, Vec::new(), Vec::new(), None, None, None)
        };

        NewVideoDownloadRequest {
            url: self.url.trim().to_string(),
            title,
            save_dir: Some(self.save_dir.clone()),
            quality: self.quality,
            custom_format_id: (!self.custom_format_id.trim().is_empty())
                .then(|| self.custom_format_id.trim().to_string()),
            output_format: self.video_format,
            audio_only: self.audio_only,
            audio_format: self.audio_format,
            audio_bitrate_kbps: Some(self.audio_bitrate_kbps),
            embed_subtitles: self.embed_subtitles,
            external_subtitles: self.external_subtitles,
            auto_subtitles: self.auto_subtitles,
            subtitle_lang: self.subtitle_lang.clone(),
            embed_thumbnail: self.embed_thumbnail,
            embed_metadata: self.embed_metadata,
            embed_chapters: self.embed_chapters,
            playlist_selected_indices: selected_indices,
            playlist_entries,
            playlist_title,
            organize_playlist_folder: self.organize_playlist_folder,
            uploader,
            duration_secs,
            thumbnail_url,
            cookies_from_browser: (!self.cookies_from_browser.trim().is_empty())
                .then(|| self.cookies_from_browser.trim().to_string()),
            cookies_file_path: (!self.cookies_file_path.trim().is_empty())
                .then(|| self.cookies_file_path.trim().to_string()),
            custom_headers: self.parse_custom_headers(),
            auto_start: self.auto_start,
        }
    }

    pub fn to_torrent_request(&self) -> NewTorrentDownloadRequest {
        let src = self.url.trim().trim_matches('"').to_string();
        let is_file = self.torrent_is_file || std::path::Path::new(&src).exists();
        let (name, files, selected_indices) = if let Some(ref p) = self.torrent_preview {
            let sel = p
                .files
                .iter()
                .filter(|f| f.selected)
                .map(|f| f.index)
                .collect();
            (Some(p.name.clone()), p.files.clone(), sel)
        } else {
            (None, Vec::new(), Vec::new())
        };
        let max_download_bps = self
            .torrent_max_dl_kbps
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|&v| v > 0)
            .map(|kb| kb * 1024);
        let max_upload_bps = self
            .torrent_max_ul_kbps
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|&v| v > 0)
            .map(|kb| kb * 1024);
        let seed_ratio_limit = self
            .torrent_seed_ratio
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|&v| v > 0.0);

        NewTorrentDownloadRequest {
            source: src,
            is_torrent_file: is_file,
            name,
            save_dir: Some(self.torrent_save_dir.clone()),
            selected_file_indices: selected_indices,
            files,
            max_download_bps,
            max_upload_bps,
            seed_ratio_limit,
            seed_time_limit_mins: None,
            auto_start: self.auto_start,
        }
    }
}

pub enum AddHttpModalAction {
    None,
    AnalyzeVideo {
        request_id: u64,
        url: String,
        analyze_playlist: bool,
        cookies_from_browser: Option<String>,
        cookies_file: Option<String>,
        headers: BTreeMap<String, String>,
    },
    InspectTorrent {
        source: String,
        is_file: bool,
    },
    SubmitSingle(NewHttpDownloadRequest),
    SubmitVideo(NewVideoDownloadRequest),
    SubmitTorrent(NewTorrentDownloadRequest),
    SubmitBatch {
        urls: Vec<String>,
        save_dir: PathBuf,
        torrent_dir: PathBuf,
        connections: u16,
        auto_start: bool,
    },
}

pub fn show_add_http_modal(
    ctx: &egui::Context,
    palette: &MdmPalette,
    state: &mut AddHttpDialogState,
) -> AddHttpModalAction {
    if !state.open {
        return AddHttpModalAction::None;
    }
    let mut action = AddHttpModalAction::None;
    let max_h = (ctx.content_rect().height() - 56.0).clamp(380.0, 480.0);
    let win_size = egui::vec2(560.0, max_h);

    egui::Window::new("Add New Download")
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .fixed_size(win_size)
        .default_pos(ctx.content_rect().center())
        .pivot(egui::Align2::CENTER_CENTER)
        .frame(
            egui::Frame::new()
                .fill(palette.bg_card)
                .stroke(egui::Stroke::new(1.0, palette.border))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(egui::Margin::symmetric(16, 12)),
        )
        .show(ctx, |ui| {
            // Compact Header Row
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Add New Download")
                        .size(14.5)
                        .strong()
                        .color(palette.text_primary),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon_action_button(
                        ui,
                        palette,
                        IconName::X,
                        "Close",
                        palette.text_primary,
                    )
                    .clicked()
                    {
                        state.clear_inputs();
                        state.open = false;
                    }
                });
            });

            ui.add_space(6.0);

            // Compact Mode Selector Strip
            ui.horizontal(|ui| {
                for (mode, label) in [
                    (AddUrlMode::Auto, "Auto"),
                    (AddUrlMode::Direct, "Direct"),
                    (AddUrlMode::Video, "Video / Site"),
                    (AddUrlMode::Torrent, "Torrent / Magnet"),
                    (AddUrlMode::Batch, "Batch"),
                ] {
                    let active = state.mode == mode;
                    let fill = if active {
                        palette.accent_soft
                    } else {
                        egui::Color32::TRANSPARENT
                    };
                    let text_col = if active {
                        palette.accent
                    } else {
                        palette.text_secondary
                    };
                    let stroke = if active {
                        egui::Stroke::new(
                            1.0,
                            egui::Color32::from_rgba_unmultiplied(
                                palette.accent.r(),
                                palette.accent.g(),
                                palette.accent.b(),
                                80,
                            ),
                        )
                    } else {
                        egui::Stroke::new(1.0, palette.border)
                    };
                    let chip = egui::Button::new(RichText::new(label).size(11.5).color(text_col))
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(7))
                        .min_size(egui::vec2(0.0, 22.0));
                    if ui.add(chip).clicked() {
                        state.mode = mode;
                    }
                }
            });

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(4.0);

            let trimmed_url = state.url.trim().trim_matches('"').to_string();
            let is_batch = state.mode == AddUrlMode::Batch;
            let detected_kind = if !is_batch {
                mdm_core::clipboard::classify_url(&trimmed_url).or_else(|| {
                    (!trimmed_url.is_empty() && std::path::Path::new(&trimmed_url).exists())
                        .then_some(DownloadEngineKind::Torrent)
                })
            } else {
                None
            };

            let effective_kind = match state.mode {
                AddUrlMode::Auto => detected_kind.unwrap_or(DownloadEngineKind::Http),
                AddUrlMode::Direct => DownloadEngineKind::Http,
                AddUrlMode::Video => DownloadEngineKind::Video,
                AddUrlMode::Torrent => DownloadEngineKind::Torrent,
                AddUrlMode::Batch => DownloadEngineKind::Http,
            };

            // Scrollable Middle Body (header + tabs + footer stay pinned)
            let body_max_h = (win_size.y - 166.0).max(180.0);
            egui::ScrollArea::vertical()
                .id_salt("add_download_body_scroll")
                .max_height(body_max_h)
                .show(ui, |ui| {
                ui.set_min_height(body_max_h);

                if !is_batch {
                    let source_lbl = match effective_kind {
                        DownloadEngineKind::Torrent => "Magnet Link or .torrent File",
                        DownloadEngineKind::Video => "Video / Media Page URL",
                        DownloadEngineKind::Http => "Download URL (or any Link / .torrent)",
                    };
                    let hint = match effective_kind {
                        DownloadEngineKind::Torrent => {
                            "magnet:?xt=urn:btih:... or local .torrent path / URL"
                        }
                        DownloadEngineKind::Video => {
                            "https://www.youtube.com/watch?v=... or any supported video site"
                        }
                        DownloadEngineKind::Http => {
                            "https://example.com/file.zip, YouTube/video URL, magnet:?xt=..., or .torrent"
                        }
                    };
                    ui.label(
                        RichText::new(source_lbl)
                            .size(12.5)
                            .strong()
                            .color(palette.text_secondary),
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let extra_w = match effective_kind {
                            DownloadEngineKind::Video => 114.0,
                            DownloadEngineKind::Torrent => 232.0,
                            DownloadEngineKind::Http => 0.0,
                        };
                        let url_w = (ui.available_width() - extra_w).max(220.0);
                        let url_resp = ui.add(
                            egui::TextEdit::singleline(&mut state.url)
                                .desired_width(url_w)
                                .min_size(egui::vec2(url_w, 32.0))
                                .margin(egui::Margin::symmetric(10, 7))
                                .hint_text(hint),
                        );
                        if url_resp.changed() {
                            let new_trimmed = state.url.trim().trim_matches('"').to_string();
                            state.analyze_playlist = mdm_core::is_explicit_playlist_url(&new_trimmed);
                            state.pending_analyze_url = new_trimmed;
                            state.url_last_edited_at = Some(Instant::now());
                        }

                        if effective_kind == DownloadEngineKind::Video {
                            let enabled = !trimmed_url.is_empty();
                            if ui
                                .add_enabled_ui(enabled, |ui| {
                                    secondary_icon_button(ui, palette, IconName::RefreshCw, "Fetch Info")
                                })
                                .inner
                                .clicked()
                            {
                                state.analyze_request_id = state.analyze_request_id.wrapping_add(1);
                                state.analyzing = true;
                                state.analysis_error = None;
                                state.last_analyzed_url = trimmed_url.clone();
                                state.url_last_edited_at = None;
                                action = AddHttpModalAction::AnalyzeVideo {
                                    request_id: state.analyze_request_id,
                                    url: trimmed_url.clone(),
                                    analyze_playlist: state.analyze_playlist,
                                    cookies_from_browser: (!state.cookies_from_browser.trim().is_empty())
                                        .then(|| state.cookies_from_browser.trim().to_string()),
                                    cookies_file: (!state.cookies_file_path.trim().is_empty())
                                        .then(|| state.cookies_file_path.trim().to_string()),
                                    headers: state.parse_custom_headers(),
                                };
                            }
                        } else if effective_kind == DownloadEngineKind::Torrent {
                            if secondary_icon_button(
                                ui,
                                palette,
                                IconName::FolderOpen,
                                "Browse .torrent",
                            )
                            .clicked()
                                && let Some(path) = rfd::FileDialog::new()
                                    .add_filter("Torrent", &["torrent"])
                                    .pick_file()
                            {
                                let p = path.to_string_lossy().to_string();
                                state.url = p.clone();
                                state.torrent_is_file = true;
                                state.last_inspected_torrent = p.clone();
                                state.loading_torrent_preview = true;
                                state.torrent_preview = None;
                                state.torrent_error = None;
                                action = AddHttpModalAction::InspectTorrent {
                                    source: p,
                                    is_file: true,
                                };
                            }
                            let enabled = !state.loading_torrent_preview && !trimmed_url.is_empty();
                            if ui
                                .add_enabled_ui(enabled, |ui| {
                                    secondary_icon_button(ui, palette, IconName::Search, "Inspect")
                                })
                                .inner
                                .clicked()
                            {
                                let is_file = std::path::Path::new(&trimmed_url).exists();
                                state.torrent_is_file = is_file;
                                state.last_inspected_torrent = trimmed_url.clone();
                                state.loading_torrent_preview = true;
                                state.torrent_preview = None;
                                state.torrent_error = None;
                                action = AddHttpModalAction::InspectTorrent {
                                    source: trimmed_url.clone(),
                                    is_file,
                                };
                            }
                        }
                    });

                    // Watch links with `&list=` default to single-video analysis for speed unless toggled.
                    let has_watch_and_list = effective_kind == DownloadEngineKind::Video
                        && trimmed_url.contains("list=")
                        && (trimmed_url.contains("v=") || trimmed_url.contains("watch?"));
                    if has_watch_and_list {
                        ui.add_space(4.0);
                        if ui
                            .checkbox(
                                &mut state.analyze_playlist,
                                "Load full playlist / mix from link (&list=)",
                            )
                            .changed()
                        {
                            state.analyze_request_id = state.analyze_request_id.wrapping_add(1);
                            state.analyzing = true;
                            state.analysis = None;
                            state.analysis_error = None;
                            state.last_analyzed_url = trimmed_url.clone();
                            state.url_last_edited_at = None;
                            action = AddHttpModalAction::AnalyzeVideo {
                                request_id: state.analyze_request_id,
                                url: trimmed_url.clone(),
                                analyze_playlist: state.analyze_playlist,
                                cookies_from_browser: (!state.cookies_from_browser.trim().is_empty())
                                    .then(|| state.cookies_from_browser.trim().to_string()),
                                cookies_file: (!state.cookies_file_path.trim().is_empty())
                                    .then(|| state.cookies_file_path.trim().to_string()),
                                headers: state.parse_custom_headers(),
                            };
                        }
                    }

                    // Debounced auto-analyze Video URL on paste/change
                    if effective_kind == DownloadEngineKind::Video
                        && !trimmed_url.is_empty()
                        && trimmed_url != state.last_analyzed_url
                        && matches!(action, AddHttpModalAction::None)
                    {
                        let debounce_ready = match state.url_last_edited_at {
                            Some(ts) => {
                                let elapsed = Instant::now().duration_since(ts);
                                if elapsed >= Duration::from_millis(400) {
                                    true
                                } else {
                                    ctx.request_repaint_after(Duration::from_millis(120));
                                    false
                                }
                            }
                            None => true,
                        };
                        if debounce_ready {
                            state.analyze_request_id = state.analyze_request_id.wrapping_add(1);
                            state.analyzing = true;
                            state.analysis = None;
                            state.analysis_error = None;
                            state.last_analyzed_url = trimmed_url.clone();
                            state.url_last_edited_at = None;
                            action = AddHttpModalAction::AnalyzeVideo {
                                request_id: state.analyze_request_id,
                                url: trimmed_url.clone(),
                                analyze_playlist: state.analyze_playlist,
                                cookies_from_browser: (!state.cookies_from_browser.trim().is_empty())
                                    .then(|| state.cookies_from_browser.trim().to_string()),
                                cookies_file: (!state.cookies_file_path.trim().is_empty())
                                    .then(|| state.cookies_file_path.trim().to_string()),
                                headers: state.parse_custom_headers(),
                            };
                        }
                    }

                    // Auto-inspect Magnet / .torrent path on paste/change
                    let looks_ready_torrent = effective_kind == DownloadEngineKind::Torrent
                        && (trimmed_url.to_ascii_lowercase().starts_with("magnet:?xt=")
                            || trimmed_url.to_ascii_lowercase().ends_with(".torrent")
                            || std::path::Path::new(&trimmed_url).exists());
                    if looks_ready_torrent
                        && !trimmed_url.is_empty()
                        && trimmed_url != state.last_inspected_torrent
                        && !state.loading_torrent_preview
                        && matches!(action, AddHttpModalAction::None)
                    {
                        let is_file = std::path::Path::new(&trimmed_url).exists();
                        state.torrent_is_file = is_file;
                        state.last_inspected_torrent = trimmed_url.clone();
                        state.loading_torrent_preview = true;
                        state.torrent_preview = None;
                        state.torrent_error = None;
                        action = AddHttpModalAction::InspectTorrent {
                            source: trimmed_url.clone(),
                            is_file,
                        };
                    }

                    ui.add_space(6.0);
                    if state.mode == AddUrlMode::Auto && !trimmed_url.is_empty() {
                        let (det_lbl, det_col) = match effective_kind {
                            DownloadEngineKind::Http => ("Auto-detected: Direct File (HTTP)", palette.text_secondary),
                            DownloadEngineKind::Video => ("Auto-detected: Video / Audio (yt-dlp)", palette.accent),
                            DownloadEngineKind::Torrent => ("Auto-detected: Torrent / Magnet (aria2)", palette.info),
                        };
                        status_badge(ui, det_lbl, det_col);
                        ui.add_space(4.0);
                    }
                    match effective_kind {
                        DownloadEngineKind::Video => {
                            ui.horizontal(|ui| {
                                status_badge(ui, "Video / Audio (yt-dlp)", palette.accent);
                                if state.analyzing {
                                    Icon::new(IconName::LoaderCircle)
                                        .size(16.0)
                                        .color(palette.accent)
                                        .paint_spinning(ui);
                                    ui.label(RichText::new("Fetching formats & metadata...").size(12.0).color(palette.text_muted));
                                }
                            });

                            if let Some(ref err) = state.analysis_error {
                                ui.add_space(4.0);
                                structured_error_card(ui, palette, err, "video_analysis_err");
                            }

                            if let Some(ref mut analysis) = state.analysis {
                                ui.add_space(4.0);
                                section_card(ui, palette, |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(RichText::new(&analysis.title).size(14.5).strong());
                                        if let Some(ref up) = analysis.uploader {
                                            status_badge(ui, up, palette.info);
                                        }
                                        status_badge(ui, &format_duration(analysis.duration_secs), palette.text_muted);
                                    });
                                    if !analysis.available_heights.is_empty() {
                                        let heights_str = analysis
                                            .available_heights
                                            .iter()
                                            .map(|h| format!("{h}p"))
                                            .collect::<Vec<_>>()
                                            .join(", ");
                                        ui.label(RichText::new(format!("Available resolutions: {heights_str}")).size(11.5).color(palette.text_muted));
                                    }

                                    if !analysis.formats.is_empty() {
                                        ui.collapsing(format!("Select Specific Stream ({})", analysis.formats.len()), |ui| {
                                            egui::ScrollArea::vertical().max_height(110.0).show(ui, |ui| {
                                                for fmt in &analysis.formats {
                                                    let label = format!(
                                                        "[{}] {} ({}) {}",
                                                        fmt.format_id,
                                                        fmt.resolution,
                                                        fmt.ext,
                                                        fmt.filesize.map(format_bytes).unwrap_or_default()
                                                    );
                                                    if ui.selectable_label(state.custom_format_id == fmt.format_id, label).clicked() {
                                                        state.custom_format_id = fmt.format_id.clone();
                                                        state.quality = VideoQualityPreset::Custom;
                                                    }
                                                }
                                            });
                                        });
                                    }

                                    if analysis.is_playlist && !analysis.entries.is_empty() {
                                        ui.add_space(4.0);
                                        let sel_count = analysis.entries.iter().filter(|e| e.selected).count();
                                        let sel_dur: u64 = analysis
                                            .entries
                                            .iter()
                                            .filter(|e| e.selected)
                                            .filter_map(|e| e.duration_secs)
                                            .sum();
                                        ui.horizontal_wrapped(|ui| {
                                            ui.label(
                                                RichText::new(format!(
                                                    "Playlist: {sel_count}/{} selected · {}",
                                                    analysis.entries.len(),
                                                    format_duration(Some(sel_dur))
                                                ))
                                                .strong(),
                                            );
                                            if ui.small_button("All").clicked() {
                                                for e in &mut analysis.entries {
                                                    e.selected = true;
                                                }
                                            }
                                            if ui.small_button("None").clicked() {
                                                for e in &mut analysis.entries {
                                                    e.selected = false;
                                                }
                                            }
                                            ui.label("Range:");
                                            let range_resp = ui.add(
                                                egui::TextEdit::singleline(&mut state.playlist_range_text)
                                                    .desired_width(86.0)
                                                    .hint_text("1-5, 8"),
                                            );
                                            let apply_clicked = ui.small_button("Apply").clicked();
                                            let enter_pressed = range_resp.lost_focus()
                                                && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                            if (apply_clicked || enter_pressed)
                                                && let Some(selected_set) = parse_playlist_indices(&state.playlist_range_text)
                                            {
                                                for e in &mut analysis.entries {
                                                    e.selected = selected_set.contains(&e.index);
                                                }
                                            }
                                        });
                                        if state.organize_playlist_folder {
                                            ui.label(
                                                RichText::new("Each selected item queues independently inside the playlist subfolder.")
                                                    .size(11.0)
                                                    .color(palette.text_muted),
                                            );
                                        }
                                        egui::ScrollArea::vertical().max_height(130.0).show(ui, |ui| {
                                            for entry in &mut analysis.entries {
                                                ui.checkbox(
                                                    &mut entry.selected,
                                                    format!(
                                                        "{:02}. {} ({})",
                                                        entry.index,
                                                        entry.title,
                                                        format_duration(entry.duration_secs)
                                                    ),
                                                );
                                            }
                                        });
                                    }
                                });
                            }

                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.checkbox(&mut state.audio_only, "Audio only");
                                if !state.audio_only {
                                    ui.label("Quality:");
                                    egui::ComboBox::from_id_salt("modal_vid_quality")
                                        .selected_text(state.quality.label())
                                        .show_ui(ui, |ui| {
                                            let available = state
                                                .analysis
                                                .as_ref()
                                                .map(|a| &a.available_heights[..])
                                                .unwrap_or(&[]);
                                            for &preset in VideoQualityPreset::all_video_presets() {
                                                if let Some(cap) = preset.height_cap()
                                                    && !available.is_empty()
                                                    && !available.iter().any(|&h| h == cap || (cap >= 1080 && h >= cap))
                                                {
                                                    continue;
                                                }
                                                ui.selectable_value(&mut state.quality, preset, preset.label());
                                            }
                                            ui.selectable_value(&mut state.quality, VideoQualityPreset::Custom, "Custom format");
                                        });
                                    ui.label("Format:");
                                    egui::ComboBox::from_id_salt("modal_vid_fmt")
                                        .selected_text(state.video_format.as_str().to_uppercase())
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(&mut state.video_format, VideoOutputFormat::Mp4, "MP4");
                                            ui.selectable_value(&mut state.video_format, VideoOutputFormat::Mkv, "MKV");
                                            ui.selectable_value(&mut state.video_format, VideoOutputFormat::Webm, "WebM");
                                        });
                                } else {
                                    ui.label("Audio:");
                                    egui::ComboBox::from_id_salt("modal_aud_fmt")
                                        .selected_text(state.audio_format.label())
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(&mut state.audio_format, AudioOutputFormat::Best, "Best native audio");
                                            ui.selectable_value(&mut state.audio_format, AudioOutputFormat::Mp3, "MP3");
                                            ui.selectable_value(&mut state.audio_format, AudioOutputFormat::M4a, "M4A");
                                            ui.selectable_value(&mut state.audio_format, AudioOutputFormat::Wav, "WAV");
                                            ui.selectable_value(&mut state.audio_format, AudioOutputFormat::Flac, "FLAC");
                                        });
                                    egui::ComboBox::from_id_salt("modal_aud_br")
                                        .selected_text(format!("{} kbps", state.audio_bitrate_kbps))
                                        .show_ui(ui, |ui| {
                                            for b in [128_u32, 192, 256, 320] {
                                                ui.selectable_value(&mut state.audio_bitrate_kbps, b, format!("{b} kbps"));
                                            }
                                        });
                                }
                            });

                            ui.collapsing("Subtitles, Metadata & Cookies (Optional)", |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.checkbox(&mut state.embed_subtitles, "Embed subtitles");
                                    ui.checkbox(&mut state.external_subtitles, "External .srt/.vtt");
                                    ui.checkbox(&mut state.auto_subtitles, "Auto subtitles");
                                    ui.label("Lang:");
                                    ui.add(egui::TextEdit::singleline(&mut state.subtitle_lang).desired_width(50.0));
                                });
                                ui.horizontal_wrapped(|ui| {
                                    ui.checkbox(&mut state.embed_thumbnail, "Embed thumbnail");
                                    ui.checkbox(&mut state.embed_metadata, "Embed metadata");
                                    ui.checkbox(&mut state.embed_chapters, "Embed chapters");
                                    ui.checkbox(&mut state.organize_playlist_folder, "Playlist subfolder");
                                });
                                ui.horizontal_wrapped(|ui| {
                                    ui.label("Browser cookies:");
                                    let sel_lbl = if state.cookies_from_browser.is_empty() {
                                        "None"
                                    } else {
                                        state.cookies_from_browser.as_str()
                                    };
                                    egui::ComboBox::from_id_salt("modal_vid_cookies")
                                        .selected_text(sel_lbl)
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(&mut state.cookies_from_browser, String::new(), "None (default)");
                                            for b in ["firefox", "edge", "chrome", "brave", "opera"] {
                                                ui.selectable_value(&mut state.cookies_from_browser, b.to_string(), b);
                                            }
                                        });
                                    ui.label("cookies.txt:");
                                    ui.add(egui::TextEdit::singleline(&mut state.cookies_file_path).desired_width(150.0));
                                    if ui.button("Browse").clicked()
                                        && let Some(p) = rfd::FileDialog::new().pick_file()
                                    {
                                        state.cookies_file_path = p.to_string_lossy().to_string();
                                    }
                                });
                            });
                        }
                        DownloadEngineKind::Torrent => {
                            if state.loading_torrent_preview {
                                ui.horizontal(|ui| {
                                    Icon::new(IconName::LoaderCircle)
                                        .size(16.0)
                                        .color(palette.accent)
                                        .paint_spinning(ui);
                                    ui.label(
                                        RichText::new("Inspecting torrent metadata & file list...")
                                            .size(12.0)
                                            .color(palette.text_muted),
                                    );
                                });
                            }
                            if let Some(ref err) = state.torrent_error {
                                ui.add_space(4.0);
                                structured_error_card(ui, palette, err, "torrent_inspect_err");
                            }
                            if let Some(ref mut preview) = state.torrent_preview {
                                ui.add_space(4.0);
                                section_card(ui, palette, |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(RichText::new(&preview.name).size(14.0).strong());
                                        status_badge(
                                            ui,
                                            &format_bytes(preview.total_size),
                                            palette.info,
                                        );
                                    });
                                    if !preview.executable_warnings.is_empty() {
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            Icon::new(IconName::TriangleAlert)
                                                .size(15.0)
                                                .color(palette.warning)
                                                .paint(ui);
                                            ui.label(
                                                RichText::new(format!(
                                                    "Security notice: contains {} executable/script file(s). MDM never auto-executes files.",
                                                    preview.executable_warnings.len()
                                                ))
                                                .color(palette.warning)
                                                .size(11.5),
                                            );
                                        });
                                    }
                                    if !preview.files.is_empty() {
                                        ui.add_space(6.0);
                                        let sel_count = preview.files.iter().filter(|f| f.selected).count();
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(format!(
                                                    "Files ({sel_count}/{} selected)",
                                                    preview.files.len()
                                                ))
                                                .size(12.0)
                                                .strong()
                                                .color(palette.text_secondary),
                                            );
                                            if ui.small_button("Select All").clicked() {
                                                for f in &mut preview.files {
                                                    f.selected = true;
                                                }
                                            }
                                            if ui.small_button("None").clicked() {
                                                for f in &mut preview.files {
                                                    f.selected = false;
                                                }
                                            }
                                        });
                                        ui.add_space(4.0);
                                        egui::ScrollArea::vertical().max_height(155.0).show(ui, |ui| {
                                            for f in &mut preview.files {
                                                ui.horizontal(|ui| {
                                                    ui.checkbox(&mut f.selected, &f.path);
                                                    ui.label(
                                                        RichText::new(format_bytes(f.size_bytes))
                                                            .size(11.5)
                                                            .color(palette.text_muted),
                                                    );
                                                    if f.is_executable {
                                                        status_badge(ui, "Executable", palette.warning);
                                                    }
                                                });
                                            }
                                        });
                                    }
                                });
                            }
                            ui.add_space(4.0);
                            ui.collapsing("Torrent Limits (Speed & Seed Ratio, Optional)", |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label("Max DL (KB/s):");
                                    ui.add(egui::TextEdit::singleline(&mut state.torrent_max_dl_kbps).desired_width(70.0).hint_text("0"));
                                    ui.label("Max UL (KB/s):");
                                    ui.add(egui::TextEdit::singleline(&mut state.torrent_max_ul_kbps).desired_width(70.0).hint_text("0"));
                                    ui.label("Seed ratio:");
                                    ui.add(egui::TextEdit::singleline(&mut state.torrent_seed_ratio).desired_width(60.0).hint_text("1.5"));
                                });
                            });
                        }
                        DownloadEngineKind::Http => {
                            ui.horizontal(|ui| {
                                ui.label("Custom filename (optional):");
                                ui.add(egui::TextEdit::singleline(&mut state.filename).desired_width(260.0));
                            });
                            ui.horizontal(|ui| {
                                ui.label("Connections:");
                                egui::ComboBox::from_id_salt("http_conns_combo")
                                    .selected_text(format!("{}", state.connections))
                                    .show_ui(ui, |ui| {
                                        for n in [1_u16, 2, 4, 8, 16, 32] {
                                            ui.selectable_value(&mut state.connections, n, format!("{n}"));
                                        }
                                    });
                                ui.label("Priority:");
                                egui::ComboBox::from_id_salt("http_prio_combo")
                                    .selected_text(state.priority.label())
                                    .show_ui(ui, |ui| {
                                        for p in [Priority::Low, Priority::Normal, Priority::High, Priority::Critical] {
                                            ui.selectable_value(&mut state.priority, p, p.label());
                                        }
                                    });
                                ui.checkbox(&mut state.auto_extract_archive, "Auto-extract .zip");
                            });
                            ui.collapsing("Advanced (Headers, Auth, Proxy, SHA-256)", |ui| {
                                ui.horizontal(|ui| {
                                    ui.label("SHA-256:");
                                    ui.add(egui::TextEdit::singleline(&mut state.checksum_sha256).desired_width(f32::INFINITY));
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Referer:");
                                    ui.add(egui::TextEdit::singleline(&mut state.referer).desired_width(f32::INFINITY));
                                });
                                ui.horizontal(|ui| {
                                    ui.label("User-Agent:");
                                    ui.add(egui::TextEdit::singleline(&mut state.user_agent).desired_width(f32::INFINITY));
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Cookies:");
                                    ui.add(egui::TextEdit::singleline(&mut state.cookies).password(true).desired_width(f32::INFINITY));
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Auth User:");
                                    ui.add(egui::TextEdit::singleline(&mut state.auth_username).desired_width(140.0));
                                    ui.label("Password:");
                                    ui.add(egui::TextEdit::singleline(&mut state.auth_password).password(true).desired_width(140.0));
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Proxy URL:");
                                    ui.add(egui::TextEdit::singleline(&mut state.proxy_url).desired_width(f32::INFINITY));
                                });
                                ui.label("Custom Headers (Key: Value per line):");
                                ui.add(egui::TextEdit::multiline(&mut state.custom_headers_raw).desired_rows(2).desired_width(f32::INFINITY));
                            });
                        }
                    }
                } else {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Paste URLs, video links, or magnet links (one per line):")
                                .size(12.5)
                                .color(palette.text_secondary),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if secondary_icon_button(ui, palette, IconName::FileText, "Import .txt...").clicked()
                                && let Some(path) = rfd::FileDialog::new().add_filter("Text files", &["txt"]).pick_file()
                                && let Ok(text) = std::fs::read_to_string(path)
                            {
                                state.batch_urls = text;
                            }
                        });
                    });
                    ui.add_space(4.0);
                    ui.add(
                        egui::TextEdit::multiline(&mut state.batch_urls)
                            .desired_rows(7)
                            .desired_width(f32::INFINITY)
                            .hint_text("https://example.com/archive.zip\nhttps://www.youtube.com/watch?v=...\nmagnet:?xt=urn:btih:..."),
                    );
                }
            });

            // Pinned Compact Destination + Action Footer
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);
            let use_torrent_dir = !is_batch && effective_kind == DownloadEngineKind::Torrent;
            ui.horizontal(|ui| {
                ui.label(RichText::new("Save to:").size(12.0).color(palette.text_secondary));
                let dir_ref = if use_torrent_dir {
                    &mut state.torrent_save_dir
                } else {
                    &mut state.save_dir
                };
                let mut dir_str = dir_ref.to_string_lossy().to_string();
                let path_w = (ui.available_width() - 108.0).max(200.0);
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut dir_str)
                            .desired_width(path_w)
                            .min_size(egui::vec2(path_w, 28.0)),
                    )
                    .changed()
                {
                    *dir_ref = PathBuf::from(dir_str);
                }
                if secondary_icon_button(ui, palette, IconName::FolderOpen, "Browse").clicked()
                    && let Some(folder) = rfd::FileDialog::new().pick_folder()
                {
                    *dir_ref = folder;
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.checkbox(&mut state.auto_start, "Start immediately");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let selected_playlist_count = if !is_batch && effective_kind == DownloadEngineKind::Video {
                        state.analysis.as_ref().and_then(|a| {
                            (a.is_playlist && !a.entries.is_empty())
                                .then(|| a.entries.iter().filter(|e| e.selected).count())
                        })
                    } else {
                        None
                    };
                    let submit_enabled = selected_playlist_count != Some(0);
                    let dynamic_video_label;
                    let (btn_icon, btn_label) = if is_batch {
                        (IconName::Download, "Import & Download All")
                    } else {
                        match effective_kind {
                            DownloadEngineKind::Torrent => (IconName::Magnet, "Add Torrent"),
                            DownloadEngineKind::Video => {
                                if let Some(cnt) = selected_playlist_count {
                                    if cnt == 0 {
                                        dynamic_video_label = "Select at least 1 video".to_string();
                                    } else {
                                        dynamic_video_label = format!("Download {cnt} Videos");
                                    }
                                    (IconName::Video, dynamic_video_label.as_str())
                                } else {
                                    (IconName::Video, "Download Video")
                                }
                            }
                            DownloadEngineKind::Http => (IconName::Download, "Add Download"),
                        }
                    };
                    if ui
                        .add_enabled_ui(submit_enabled, |ui| {
                            primary_icon_button(ui, palette, btn_icon, btn_label)
                        })
                        .inner
                        .clicked()
                    {
                        if is_batch {
                            let urls: Vec<String> = state
                                .batch_urls
                                .lines()
                                .map(|l| l.trim().to_string())
                                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                                .collect();
                            if !urls.is_empty() {
                                action = AddHttpModalAction::SubmitBatch {
                                    urls,
                                    save_dir: state.save_dir.clone(),
                                    torrent_dir: state.torrent_save_dir.clone(),
                                    connections: state.connections,
                                    auto_start: state.auto_start,
                                };
                                state.clear_inputs();
                                state.open = false;
                            }
                        } else if !trimmed_url.is_empty() {
                            match effective_kind {
                                DownloadEngineKind::Video => {
                                    action = AddHttpModalAction::SubmitVideo(state.to_video_request());
                                }
                                DownloadEngineKind::Torrent => {
                                    action = AddHttpModalAction::SubmitTorrent(state.to_torrent_request());
                                }
                                DownloadEngineKind::Http => {
                                    action = AddHttpModalAction::SubmitSingle(state.to_request());
                                }
                            }
                            state.clear_inputs();
                            state.open = false;
                        }
                    }
                    if secondary_button(ui, palette, "Cancel").clicked() {
                        state.clear_inputs();
                        state.open = false;
                    }
                });
            });
        });

    action
}

fn structured_error_card(ui: &mut Ui, palette: &MdmPalette, err: &StructuredError, id_salt: &str) {
    egui::Frame::new()
        .fill(palette.bg_card)
        .stroke(egui::Stroke::new(1.0, palette.danger))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                Icon::new(IconName::TriangleAlert)
                    .size(15.0)
                    .color(palette.danger)
                    .paint(ui);
                status_badge(ui, err.category.label(), palette.danger);
                ui.add(
                    egui::Label::new(
                        RichText::new(&err.message)
                            .size(12.0)
                            .strong()
                            .color(palette.danger),
                    )
                    .wrap(),
                );
            });
            if !err.suggested_action.trim().is_empty() {
                ui.add_space(3.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("Fix: {}", err.suggested_action))
                            .size(11.5)
                            .color(palette.text_secondary),
                    )
                    .wrap(),
                );
            }
            if !err.technical_details.trim().is_empty() {
                ui.add_space(2.0);
                egui::CollapsingHeader::new(
                    RichText::new("Technical details")
                        .size(11.0)
                        .color(palette.text_muted),
                )
                .id_salt(id_salt)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(80.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&err.technical_details)
                                        .size(10.5)
                                        .monospace()
                                        .color(palette.text_muted),
                                )
                                .wrap(),
                            );
                        });
                });
            }
        });
}

fn parse_playlist_indices(raw: &str) -> Option<BTreeSet<u32>> {
    let mut set = BTreeSet::new();
    for part in raw.split(',') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        if let Some((a, b)) = p.split_once('-') {
            let start = a.trim().parse::<u32>().ok()?;
            let end = b.trim().parse::<u32>().ok()?;
            let (lo, hi) = (start.min(end), start.max(end));
            for idx in lo..=hi.min(lo.saturating_add(1000)) {
                set.insert(idx);
            }
        } else {
            let idx = p.parse::<u32>().ok()?;
            set.insert(idx);
        }
    }
    (!set.is_empty()).then_some(set)
}

pub fn show_clipboard_prompt_modal(
    ctx: &egui::Context,
    palette: &MdmPalette,
    candidate: &mut Option<ClipboardCandidate>,
    commands: &mut Vec<UiCommand>,
) {
    let Some(cand) = candidate.clone() else {
        return;
    };
    let mut keep_open = true;
    egui::Window::new("Clipboard URL Detected")
        .open(&mut keep_open)
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                Icon::new(IconName::Clipboard)
                    .size(16.0)
                    .color(palette.accent)
                    .paint(ui);
                ui.label(format!(
                    "Detected {} link from clipboard:",
                    cand.detected_engine.label()
                ));
            });
            ui.label(RichText::new(&cand.url).color(palette.accent).monospace());
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if primary_icon_button(ui, palette, IconName::Download, "Download...").clicked() {
                    match cand.detected_engine {
                        mdm_models::DownloadEngineKind::Torrent => {
                            commands.push(UiCommand::OpenAddTorrentModal(Some(cand.url.clone())));
                        }
                        mdm_models::DownloadEngineKind::Video
                        | mdm_models::DownloadEngineKind::Http => {
                            commands.push(UiCommand::OpenAddHttpModal(Some(cand.url.clone())));
                        }
                    }
                    *candidate = None;
                }
                if ui.button("Ignore").clicked() {
                    *candidate = None;
                }
            });
        });
    if !keep_open {
        *candidate = None;
    }
}

pub enum FirstLaunchModalAction {
    None,
    InstallOne(ManagedEngineKind),
    InstallAllMissing,
    Recheck,
    OpenComponentsSettings,
}

pub fn show_first_launch_engine_modal(
    ctx: &egui::Context,
    palette: &MdmPalette,
    open: &mut bool,
    engines: &[EngineBinaryInfo],
) -> FirstLaunchModalAction {
    if !*open {
        return FirstLaunchModalAction::None;
    }
    let mut action = FirstLaunchModalAction::None;
    let mut win_open = *open;
    let any_busy = engines.iter().any(|e| e.active_op.is_some());

    egui::Window::new("Required Components Setup")
        .open(&mut win_open)
        .collapsible(false)
        .resizable(false)
        .default_width(540.0)
        .show(ctx, |ui| {
            ui.label("Direct HTTP/HTTPS downloads work built-in. Install these optional components to enable website video/audio extraction and torrent downloads:");
            ui.add_space(8.0);
            for eng in engines {
                let ok = eng.healthy && eng.secondary_binaries_ok;
                ui.horizontal(|ui| {
                    Icon::new(if ok {
                        IconName::CircleCheck
                    } else {
                        IconName::TriangleAlert
                    })
                    .size(15.0)
                    .color(if ok { palette.success } else { palette.warning })
                    .paint(ui);
                    ui.label(RichText::new(eng.kind.label()).strong());
                    if ok {
                        status_badge(ui, eng.version.as_deref().unwrap_or("Ready"), palette.success);
                    } else if let Some(op) = eng.active_op {
                        status_badge(ui, op.label(), palette.accent);
                    } else {
                        status_badge(ui, "Missing / Repair Needed", palette.warning);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !ok
                            && eng.active_op.is_none()
                            && ui
                                .add_enabled_ui(!any_busy, |ui| {
                                    secondary_icon_button(ui, palette, IconName::Download, "Install")
                                })
                                .inner
                                .clicked()
                        {
                            action = FirstLaunchModalAction::InstallOne(eng.kind);
                        }
                    });
                });
                if !eng.required_by.is_empty() {
                    ui.label(
                        RichText::new(format!("   For: {}", eng.required_by.join(", ")))
                            .size(11.0)
                            .color(palette.text_muted),
                    );
                }
                if eng.active_op.is_some() {
                    animated_progress_bar(
                        ui,
                        palette,
                        eng.op_progress.unwrap_or(0.35),
                        true,
                        palette.accent,
                        3.5,
                    );
                } else if let Some(ref err) = eng.error
                    && !ok
                {
                    ui.label(RichText::new(format!("   {err}")).size(11.0).color(palette.text_muted));
                }
                ui.add_space(4.0);
            }
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled_ui(!any_busy, |ui| {
                        primary_icon_button(ui, palette, IconName::Download, "Install All Missing")
                    })
                    .inner
                    .clicked()
                {
                    action = FirstLaunchModalAction::InstallAllMissing;
                }
                if ui
                    .add_enabled_ui(!any_busy, |ui| {
                        secondary_icon_button(ui, palette, IconName::RefreshCw, "Re-check")
                    })
                    .inner
                    .clicked()
                {
                    action = FirstLaunchModalAction::Recheck;
                }
                if secondary_icon_button(ui, palette, IconName::Settings, "Open Settings -> Components")
                    .clicked()
                {
                    action = FirstLaunchModalAction::OpenComponentsSettings;
                    *open = false;
                }
                if secondary_button(ui, palette, "Continue").clicked() {
                    *open = false;
                }
            });
        });
    if !win_open {
        *open = false;
    }
    action
}

#[derive(Debug, Clone)]
pub struct ToastItem {
    pub title: String,
    pub body: String,
    pub is_error: bool,
    pub expires_at: f64,
}

pub fn render_toasts(ctx: &egui::Context, palette: &MdmPalette, toasts: &[ToastItem]) {
    if toasts.is_empty() {
        return;
    }
    #[allow(deprecated)]
    egui::Area::new(egui::Id::new("mdm_toast_area"))
        .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -40.0))
        .show(ctx, |ui| {
            for t in toasts.iter().rev().take(4) {
                let border = if t.is_error {
                    palette.danger
                } else {
                    palette.accent
                };
                egui::Frame::new()
                    .fill(palette.bg_card)
                    .stroke(egui::Stroke::new(1.0, border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(egui::Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.set_width(280.0);
                        ui.horizontal(|ui| {
                            Icon::new(if t.is_error {
                                IconName::CircleX
                            } else {
                                IconName::CircleCheck
                            })
                            .size(16.0)
                            .color(border)
                            .paint(ui);
                            ui.label(RichText::new(&t.title).strong().color(border));
                        });
                        ui.label(
                            RichText::new(&t.body)
                                .size(12.0)
                                .color(palette.text_primary),
                        );
                    });
                ui.add_space(6.0);
            }
        });
}

#[derive(Debug, Clone, Default)]
pub struct RefreshUrlDialogState {
    pub open: bool,
    pub task_id: String,
    pub task_name: String,
    pub new_url: String,
    pub referer: String,
    pub cookies: String,
    pub auth_header: String,
}

pub enum RefreshUrlAction {
    None,
    Submit {
        task_id: String,
        new_url: String,
        cookies: Option<String>,
        referer: Option<String>,
        auth_header: Option<String>,
    },
}

pub fn show_refresh_url_modal(
    ctx: &egui::Context,
    palette: &MdmPalette,
    state: &mut RefreshUrlDialogState,
) -> RefreshUrlAction {
    if !state.open {
        return RefreshUrlAction::None;
    }
    let mut action = RefreshUrlAction::None;
    let mut win_open = state.open;
    egui::Window::new("Refresh Download Address")
        .open(&mut win_open)
        .collapsible(false)
        .resizable(false)
        .default_width(500.0)
        .show(ctx, |ui| {
            ui.label(
                RichText::new(format!("Update source URL for \"{}\"", state.task_name))
                    .strong()
                    .color(palette.text_primary),
            );
            ui.label(
                RichText::new("Existing partial progress will be preserved if the server file validator matches.")
                    .size(11.5)
                    .color(palette.text_muted),
            );
            ui.add_space(6.0);
            ui.label("New URL:");
            ui.add(egui::TextEdit::singleline(&mut state.new_url).desired_width(f32::INFINITY));
            ui.label("Referer (optional):");
            ui.add(egui::TextEdit::singleline(&mut state.referer).desired_width(f32::INFINITY));
            ui.label("Cookies (optional):");
            ui.add(
                egui::TextEdit::singleline(&mut state.cookies)
                    .password(true)
                    .desired_width(f32::INFINITY),
            );
            ui.label("Authorization header (optional):");
            ui.add(
                egui::TextEdit::singleline(&mut state.auth_header)
                    .password(true)
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled_ui(!state.new_url.trim().is_empty(), |ui| {
                        primary_icon_button(ui, palette, IconName::RefreshCw, "Update URL")
                    })
                    .inner
                    .clicked()
                {
                    action = RefreshUrlAction::Submit {
                        task_id: state.task_id.clone(),
                        new_url: state.new_url.trim().to_string(),
                        cookies: (!state.cookies.trim().is_empty())
                            .then(|| state.cookies.trim().to_string()),
                        referer: (!state.referer.trim().is_empty())
                            .then(|| state.referer.trim().to_string()),
                        auth_header: (!state.auth_header.trim().is_empty())
                            .then(|| state.auth_header.trim().to_string()),
                    };
                    state.open = false;
                }
                if secondary_button(ui, palette, "Cancel").clicked() {
                    state.open = false;
                }
            });
        });
    if !win_open {
        state.open = false;
    }
    action
}

pub enum DuplicateResolution {
    None,
    AutoRename(NewHttpDownloadRequest),
    Overwrite(NewHttpDownloadRequest),
}

pub fn show_duplicate_prompt_modal(
    ctx: &egui::Context,
    palette: &MdmPalette,
    pending: &mut Option<(NewHttpDownloadRequest, String)>,
) -> DuplicateResolution {
    let Some((req, existing_path)) = pending.clone() else {
        return DuplicateResolution::None;
    };
    let mut out = DuplicateResolution::None;
    let mut keep_open = true;
    egui::Window::new("File Already Exists")
        .open(&mut keep_open)
        .collapsible(false)
        .resizable(false)
        .default_width(460.0)
        .show(ctx, |ui| {
            ui.label(
                RichText::new("A file already exists at the destination path:")
                    .color(palette.text_primary),
            );
            ui.label(
                RichText::new(&existing_path)
                    .monospace()
                    .size(11.5)
                    .color(palette.warning),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if primary_icon_button(ui, palette, IconName::Copy, "Auto-Rename").clicked() {
                    let mut next = req.clone();
                    next.duplicate_override = Some(mdm_models::DuplicatePolicy::AutoRename);
                    out = DuplicateResolution::AutoRename(next);
                    *pending = None;
                }
                if secondary_icon_button(ui, palette, IconName::Download, "Overwrite").clicked() {
                    let mut next = req.clone();
                    next.duplicate_override = Some(mdm_models::DuplicatePolicy::Overwrite);
                    out = DuplicateResolution::Overwrite(next);
                    *pending = None;
                }
                if secondary_button(ui, palette, "Cancel").clicked() {
                    *pending = None;
                }
            });
        });
    if !keep_open {
        *pending = None;
    }
    out
}

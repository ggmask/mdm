use std::path::PathBuf;

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke, Ui, vec2};
use mdm_core::{ManagerSnapshot, protect_secret};
use mdm_models::{
    AppSettings, AudioOutputFormat, ComponentInstallSource, ComponentOp, DownloadEngineKind,
    DuplicatePolicy, FileCategory, ManagedEngineKind, ThemeMode, VideoOutputFormat,
    VideoQualityPreset,
};

use crate::components::{
    animated_progress_bar, category_icon, format_bytes, icon_action_button, primary_icon_button,
    secondary_icon_button, status_badge,
};
use crate::icons::{Icon, IconName};
use crate::theme::{MdmPalette, accent_options};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    General,
    Downloads,
    Categories,
    Video,
    Torrent,
    Network,
    Appearance,
    Components,
    Advanced,
}

impl SettingsSection {
    pub fn all() -> &'static [Self] {
        &[
            Self::General,
            Self::Downloads,
            Self::Categories,
            Self::Video,
            Self::Torrent,
            Self::Network,
            Self::Appearance,
            Self::Components,
            Self::Advanced,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Downloads => "Downloads",
            Self::Categories => "Categories",
            Self::Video => "Video & Audio",
            Self::Torrent => "Torrents",
            Self::Network => "Network & Proxy",
            Self::Appearance => "Appearance",
            Self::Components => "Components",
            Self::Advanced => "Advanced",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::General => IconName::Settings,
            Self::Downloads => IconName::Download,
            Self::Categories => IconName::FolderOpen,
            Self::Video => IconName::Video,
            Self::Torrent => IconName::Magnet,
            Self::Network => IconName::Network,
            Self::Appearance => IconName::Eye,
            Self::Components => IconName::AppWindow,
            Self::Advanced => IconName::FileText,
        }
    }
}

pub struct SettingsPageState {
    pub section: SettingsSection,
    pub draft: Option<AppSettings>,
    pub proxy_pass_input: String,
    pub show_proxy_pass: bool,
    pub global_dl_kb: String,
    pub global_ul_kb: String,
    pub torrent_dl_kb: String,
    pub torrent_ul_kb: String,
    pub torrent_seed_ratio_input: String,
    pub ignored_domains_input: String,
    pub category_exts_inputs: Vec<String>,
    pub dirty: bool,
}

impl Default for SettingsPageState {
    fn default() -> Self {
        Self {
            section: SettingsSection::General,
            draft: None,
            proxy_pass_input: String::new(),
            show_proxy_pass: false,
            global_dl_kb: "0".to_string(),
            global_ul_kb: "0".to_string(),
            torrent_dl_kb: "0".to_string(),
            torrent_ul_kb: "0".to_string(),
            torrent_seed_ratio_input: "1.0".to_string(),
            ignored_domains_input: String::new(),
            category_exts_inputs: Vec::new(),
            dirty: false,
        }
    }
}

impl SettingsPageState {
    pub fn sync_from_snapshot(&mut self, settings: &AppSettings) {
        if self.draft.is_none() || !self.dirty {
            self.load_from(settings);
        }
    }

    pub fn load_from(&mut self, settings: &AppSettings) {
        self.draft = Some(settings.clone());
        self.global_dl_kb = settings
            .network
            .global_download_limit_bps
            .map(|b| (b / 1024).to_string())
            .unwrap_or_else(|| "0".to_string());
        self.global_ul_kb = settings
            .network
            .global_upload_limit_bps
            .map(|b| (b / 1024).to_string())
            .unwrap_or_else(|| "0".to_string());
        self.torrent_dl_kb = settings
            .torrent
            .global_download_limit_bps
            .map(|b| (b / 1024).to_string())
            .unwrap_or_else(|| "0".to_string());
        self.torrent_ul_kb = settings
            .torrent
            .global_upload_limit_bps
            .map(|b| (b / 1024).to_string())
            .unwrap_or_else(|| "0".to_string());
        self.torrent_seed_ratio_input = settings
            .torrent
            .default_seed_ratio
            .map(|r| {
                format!("{r:.2}")
                    .trim_end_matches('0')
                    .trim_end_matches('.')
                    .to_string()
            })
            .unwrap_or_else(|| "0".to_string());
        self.ignored_domains_input = settings.clipboard.ignored_domains.join(", ");
        self.category_exts_inputs = settings
            .categories
            .iter()
            .map(|c| c.extensions.join(", "))
            .collect();
        self.proxy_pass_input.clear();
        self.dirty = false;
    }
}

pub enum SettingsPageAction {
    None,
    Save(Box<AppSettings>),
    ResetDefaults,
    RefreshComponents(bool),
    InstallOrUpdateComponent(ManagedEngineKind),
    InstallAllMissingComponents,
    RepairComponent(ManagedEngineKind),
    CancelComponentOp(ManagedEngineKind),
    RollbackComponent(ManagedEngineKind),
    UninstallComponent(ManagedEngineKind),
    BackupDatabase(PathBuf),
    RestoreDatabase(PathBuf),
    ExportJsonConfig(PathBuf),
    ExportDiagnostics(PathBuf),
    OpenDataDir(PathBuf),
}

pub fn render_settings_page(
    ui: &mut Ui,
    palette: &MdmPalette,
    snap: &ManagerSnapshot,
    state: &mut SettingsPageState,
    recent_logs: &[String],
) -> SettingsPageAction {
    state.sync_from_snapshot(&snap.settings);
    let mut action = SettingsPageAction::None;

    // Header
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(
                RichText::new("Settings & Preferences")
                    .size(22.0)
                    .strong()
                    .color(palette.text_primary),
            );
            ui.label(
                RichText::new("Configure behavior, download queues, file categories, engines, network, and appearance")
                    .size(12.5)
                    .color(palette.text_muted),
            );
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if primary_icon_button(ui, palette, IconName::Save, "Save Settings").clicked()
                && let Some(mut draft) = state.draft.clone()
            {
                let dl_kb = state.global_dl_kb.trim().parse::<u64>().unwrap_or(0);
                let ul_kb = state.global_ul_kb.trim().parse::<u64>().unwrap_or(0);
                draft.network.global_download_limit_bps =
                    (dl_kb > 0).then_some(dl_kb.saturating_mul(1024));
                draft.network.global_upload_limit_bps =
                    (ul_kb > 0).then_some(ul_kb.saturating_mul(1024));

                let t_dl_kb = state.torrent_dl_kb.trim().parse::<u64>().unwrap_or(0);
                let t_ul_kb = state.torrent_ul_kb.trim().parse::<u64>().unwrap_or(0);
                draft.torrent.global_download_limit_bps =
                    (t_dl_kb > 0).then_some(t_dl_kb.saturating_mul(1024));
                draft.torrent.global_upload_limit_bps =
                    (t_ul_kb > 0).then_some(t_ul_kb.saturating_mul(1024));

                let ratio = state
                    .torrent_seed_ratio_input
                    .trim()
                    .parse::<f64>()
                    .unwrap_or(0.0);
                draft.torrent.default_seed_ratio =
                    (ratio.is_finite() && ratio > 0.0).then_some(ratio);

                let mut secret_err = None;
                if !state.proxy_pass_input.is_empty() {
                    match protect_secret(&state.proxy_pass_input) {
                        Ok(enc) => draft.network.proxy_password_protected = Some(enc),
                        Err(e) => secret_err = Some(e.to_string()),
                    }
                }

                draft.clipboard.ignored_domains = state
                    .ignored_domains_input
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();

                for (rule, raw_exts) in draft
                    .categories
                    .iter_mut()
                    .zip(state.category_exts_inputs.iter())
                {
                    rule.extensions = raw_exts
                        .split(',')
                        .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
                        .filter(|e| !e.is_empty())
                        .collect();
                }

                if let Some(err_msg) = secret_err {
                    ui.colored_label(palette.danger, format!("Failed to encrypt proxy password: {err_msg}"));
                } else {
                    // Keep `state.dirty = true` until `AsyncResult::SettingsSaved` confirms persistence.
                    draft.general.language = "en-US".to_string();
                    action = SettingsPageAction::Save(Box::new(draft));
                }
            }

            if state.dirty {
                if secondary_icon_button(ui, palette, IconName::RefreshCw, "Discard").clicked() {
                    state.load_from(&snap.settings);
                    return;
                }
                ui.horizontal(|ui| {
                    Icon::new(IconName::TriangleAlert)
                        .size(14.0)
                        .color(palette.warning)
                        .paint(ui);
                    status_badge(ui, "Unsaved changes", palette.warning);
                });
            }
        });
    });

    ui.add_space(12.0);

    let mut reset_requested = false;
    let Some(ref mut s) = state.draft else {
        return action;
    };

    // Modern 2-Column Layout: Left Section Rail + Right Scrollable Settings Cards
    let avail = ui.available_rect_before_wrap();
    let total_h = avail.height().max(260.0);
    let rail_w = 184.0_f32;
    let gap = 14.0_f32;
    let left_rect = egui::Rect::from_min_size(avail.min, vec2(rail_w, total_h));
    let right_min_x = (avail.min.x + rail_w + gap).min(avail.max.x);
    let right_rect = egui::Rect::from_min_max(egui::pos2(right_min_x, avail.min.y), avail.max);
    ui.allocate_rect(avail, egui::Sense::hover());

    // Left Section Rail
    let mut left_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(left_rect)
            .layout(egui::Layout::top_down(egui::Align::LEFT)),
    );
    Frame::new()
        .fill(palette.bg_card)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(8))
        .show(&mut left_ui, |ui| {
            ui.set_width(rail_w - 16.0);
            egui::ScrollArea::vertical()
                .id_salt("settings_rail_scroll")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for &sec in SettingsSection::all() {
                        let selected = state.section == sec;
                        let fill = if selected {
                            palette.accent_soft
                        } else {
                            Color32::TRANSPARENT
                        };
                        let fg = if selected {
                            palette.accent
                        } else {
                            palette.text_secondary
                        };
                        let resp = Frame::new()
                            .fill(fill)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    Icon::new(sec.icon()).size(16.0).color(fg).paint(ui);
                                    ui.add_space(4.0);
                                    ui.label(RichText::new(sec.label()).size(13.0).color(fg));
                                });
                            })
                            .response
                            .interact(egui::Sense::click())
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        if resp.clicked() {
                            state.section = sec;
                        }
                        ui.add_space(2.0);
                    }
                });
        });

    // Right Content Area
    let mut right_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(right_rect)
            .layout(egui::Layout::top_down(egui::Align::LEFT)),
    );
    egui::ScrollArea::vertical()
        .id_salt("settings_content_scroll")
        .auto_shrink([false, false])
        .show(&mut right_ui, |ui| {
            let content_w = ui.available_width().max(260.0);
            ui.set_width(content_w);
            match state.section {
                        SettingsSection::General => {
                            settings_group_card(
                                ui,
                                palette,
                                IconName::Settings,
                                "Startup & Window Behavior",
                                "Control Windows integration, launch state, confirmations, and storage",
                                |ui| {
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Start automatically with Windows",
                                        "Register MDM to launch at user sign-in",
                                        &mut s.general.start_with_windows,
                                    );
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Start minimized",
                                        "Launch directly to the Windows system tray",
                                        &mut s.general.start_minimized,
                                    );
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Minimize to tray on close",
                                        "Keep downloads running in the background when closing the window",
                                        &mut s.general.minimize_to_tray,
                                    );
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Confirm before starting downloads",
                                        "Review destination and settings before queuing",
                                        &mut s.general.confirm_before_download,
                                    );
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Confirm exit with active downloads",
                                        "Prompt when closing while transfers are active",
                                        &mut s.general.confirm_before_exit_with_active,
                                    );
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Desktop & in-app notifications",
                                        "Show completion and error toasts",
                                        &mut s.general.notifications_enabled,
                                    );
                                    // Interface is English (US) only.
                                    state.dirty |= path_row(
                                        ui,
                                        palette,
                                        "Default download folder",
                                        &mut s.general.default_download_dir,
                                    );
                                },
                            );

                            ui.add_space(10.0);

                            settings_group_card(
                                ui,
                                palette,
                                IconName::Clipboard,
                                "Clipboard Monitoring",
                                "Detect copied URLs and magnet links automatically",
                                |ui| {
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Monitor clipboard for URLs",
                                        "Watch for HTTP, video, and magnet links copied to clipboard",
                                        &mut s.clipboard.enabled,
                                    );
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Ask before downloading",
                                        "Show a confirmation popup instead of silent auto-add",
                                        &mut s.clipboard.ask_before_downloading,
                                    );
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Auto-add direct file links",
                                        "Queue direct binary URLs without opening the modal",
                                        &mut s.clipboard.auto_add_direct_links,
                                    );
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Ignore duplicate URLs",
                                        "Skip links that already exist in your download list",
                                        &mut s.clipboard.ignore_duplicate_urls,
                                    );
                                    setting_row(ui, palette, "Ignored domains (comma-separated)", |ui| {
                                        if ui
                                            .add(
                                                egui::TextEdit::singleline(
                                                    &mut state.ignored_domains_input,
                                                )
                                                .desired_width(280.0)
                                                .hint_text("localhost, 127.0.0.1"),
                                            )
                                            .changed()
                                        {
                                            state.dirty = true;
                                        }
                                    });
                                },
                            );
                        }

                        SettingsSection::Downloads => {
                            settings_group_card(
                                ui,
                                palette,
                                IconName::ListOrdered,
                                "Concurrency & Connections",
                                "Tune parallel transfers and multi-segment connections",
                                |ui| {
                                    setting_row(ui, palette, "Default HTTP connections per task", |ui| {
                                        state.dirty |= ui
                                            .add(
                                                egui::DragValue::new(
                                                    &mut s.downloads.default_connections,
                                                )
                                                .range(1..=32),
                                            )
                                            .changed();
                                    });
                                    setting_row(ui, palette, "Global max concurrent connections", |ui| {
                                        state.dirty |= ui
                                            .add(
                                                egui::DragValue::new(
                                                    &mut s.downloads.max_concurrent_connections,
                                                )
                                                .range(1..=128),
                                            )
                                            .changed();
                                    });
                                    setting_row(ui, palette, "Max simultaneous HTTP downloads", |ui| {
                                        state.dirty |= ui
                                            .add(
                                                egui::DragValue::new(
                                                    &mut s.downloads.max_simultaneous_downloads,
                                                )
                                                .range(1..=20),
                                            )
                                            .changed();
                                    });
                                    setting_row(ui, palette, "Max simultaneous video downloads", |ui| {
                                        state.dirty |= ui
                                            .add(
                                                egui::DragValue::new(
                                                    &mut s.downloads.max_simultaneous_video,
                                                )
                                                .range(1..=10),
                                            )
                                            .changed();
                                    });
                                    setting_row(ui, palette, "Max simultaneous torrent downloads", |ui| {
                                        state.dirty |= ui
                                            .add(
                                                egui::DragValue::new(
                                                    &mut s.downloads.max_simultaneous_torrent,
                                                )
                                                .range(1..=15),
                                            )
                                            .changed();
                                    });
                                },
                            );

                            ui.add_space(10.0);

                            settings_group_card(
                                ui,
                                palette,
                                IconName::File,
                                "Files, Naming & Reliability",
                                "Configure collision rules, partial extensions, retries, and TLS",
                                |ui| {
                                    setting_row(ui, palette, "Default category", |ui| {
                                        egui::ComboBox::from_id_salt("set_def_cat")
                                            .selected_text(s.downloads.default_category.label())
                                            .show_ui(ui, |ui| {
                                                for &cat in FileCategory::all() {
                                                    if ui
                                                        .selectable_value(
                                                            &mut s.downloads.default_category,
                                                            cat,
                                                            cat.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        state.dirty = true;
                                                    }
                                                }
                                            });
                                    });
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Auto-categorize downloads",
                                        "Route completed/queued files into category directories",
                                        &mut s.downloads.auto_categorize,
                                    );
                                    setting_row(ui, palette, "Filename template", |ui| {
                                        state.dirty |= ui
                                            .add(
                                                egui::TextEdit::singleline(
                                                    &mut s.downloads.filename_template,
                                                )
                                                .desired_width(220.0)
                                                .hint_text("{filename}.{ext}"),
                                            )
                                            .changed();
                                    });
                                    setting_row(ui, palette, "Duplicate file handling", |ui| {
                                        egui::ComboBox::from_id_salt("set_dup_pol")
                                            .selected_text(s.downloads.duplicate_policy.label())
                                            .show_ui(ui, |ui| {
                                                for p in [
                                                    DuplicatePolicy::AutoRename,
                                                    DuplicatePolicy::Ask,
                                                    DuplicatePolicy::Skip,
                                                    DuplicatePolicy::Overwrite,
                                                ] {
                                                    if ui
                                                        .selectable_value(
                                                            &mut s.downloads.duplicate_policy,
                                                            p,
                                                            p.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        state.dirty = true;
                                                    }
                                                }
                                            });
                                    });
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Use .mdm-partial temporary naming",
                                        "Rename to final filename only after download & checksum finish",
                                        &mut s.downloads.use_mdm_partial_extension,
                                    );
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Auto-retry transient failures",
                                        "Automatically retry temporary HTTP/network errors",
                                        &mut s.downloads.auto_retry,
                                    );
                                    setting_row(ui, palette, "Retries & delay", |ui| {
                                        state.dirty |= ui
                                            .add(
                                                egui::DragValue::new(
                                                    &mut s.downloads.retry_delay_secs,
                                                )
                                                .range(1..=120),
                                            )
                                            .changed();
                                        ui.label("Delay (s):");
                                        ui.add_space(8.0);
                                        state.dirty |= ui
                                            .add(
                                                egui::DragValue::new(
                                                    &mut s.downloads.max_retries,
                                                )
                                                .range(0..=10),
                                            )
                                            .changed();
                                        ui.label("Max retries:");
                                    });
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Enforce TLS certificate verification",
                                        "Recommended for security; disable only for trusted self-signed hosts",
                                        &mut s.downloads.verify_tls,
                                    );
                                },
                            );
                        }

                        SettingsSection::Categories => {
                            settings_group_card(
                                ui,
                                palette,
                                IconName::FolderOpen,
                                "Category Folders & Extension Rules",
                                "Customize destination folders and file extensions for automatic organization",
                                |ui| {
                                    while state.category_exts_inputs.len() < s.categories.len() {
                                        let idx = state.category_exts_inputs.len();
                                        state
                                            .category_exts_inputs
                                            .push(s.categories[idx].extensions.join(", "));
                                    }

                                    for (idx, rule) in s.categories.iter_mut().enumerate() {
                                        let cat_icon = category_icon(
                                            rule.category,
                                            if rule.category == FileCategory::Torrents {
                                                DownloadEngineKind::Torrent
                                            } else {
                                                DownloadEngineKind::Http
                                            },
                                        );
                                        Frame::new()
                                            .fill(palette.bg_input)
                                            .stroke(Stroke::new(1.0, palette.border))
                                            .corner_radius(CornerRadius::same(9))
                                            .inner_margin(Margin::symmetric(12, 10))
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    Icon::new(cat_icon)
                                                        .size(16.0)
                                                        .color(palette.accent)
                                                        .paint(ui);
                                                    ui.label(
                                                        RichText::new(rule.category.label())
                                                            .strong()
                                                            .size(13.0),
                                                    );
                                                });
                                                ui.add_space(6.0);
                                                state.dirty |= path_row(
                                                    ui,
                                                    palette,
                                                    "Save folder",
                                                    &mut rule.directory,
                                                );
                                                ui.add_space(4.0);
                                                setting_row(
                                                    ui,
                                                    palette,
                                                    "Extensions (comma-separated)",
                                                    |ui| {
                                                        if ui
                                                            .add(
                                                                egui::TextEdit::singleline(
                                                                    &mut state.category_exts_inputs[idx],
                                                                )
                                                                .desired_width(280.0)
                                                                .hint_text("mp4, mkv, webm"),
                                                            )
                                                            .changed()
                                                        {
                                                            state.dirty = true;
                                                        }
                                                    },
                                                );
                                            });
                                        ui.add_space(6.0);
                                    }
                                },
                            );
                        }

                        SettingsSection::Video => {
                            settings_group_card(
                                ui,
                                palette,
                                IconName::Video,
                                "Video & Audio Defaults",
                                "Default presets applied when downloading from YouTube and video sites",
                                |ui| {
                                    setting_row(ui, palette, "Default video quality", |ui| {
                                        egui::ComboBox::from_id_salt("set_vid_q")
                                            .selected_text(s.video.default_quality.label())
                                            .show_ui(ui, |ui| {
                                                for &q in VideoQualityPreset::all_video_presets() {
                                                    if ui
                                                        .selectable_value(
                                                            &mut s.video.default_quality,
                                                            q,
                                                            q.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        state.dirty = true;
                                                    }
                                                }
                                            });
                                    });
                                    setting_row(ui, palette, "Default video format", |ui| {
                                        egui::ComboBox::from_id_salt("set_vid_fmt")
                                            .selected_text(
                                                s.video.default_video_format.as_str().to_uppercase(),
                                            )
                                            .show_ui(ui, |ui| {
                                                for f in [
                                                    VideoOutputFormat::Mp4,
                                                    VideoOutputFormat::Mkv,
                                                    VideoOutputFormat::Webm,
                                                ] {
                                                    if ui
                                                        .selectable_value(
                                                            &mut s.video.default_video_format,
                                                            f,
                                                            f.as_str().to_uppercase(),
                                                        )
                                                        .changed()
                                                    {
                                                        state.dirty = true;
                                                    }
                                                }
                                            });
                                    });
                                    setting_row(ui, palette, "Default audio format & bitrate", |ui| {
                                        egui::ComboBox::from_id_salt("set_aud_br")
                                            .selected_text(format!(
                                                "{} kbps",
                                                s.video.default_audio_bitrate_kbps
                                            ))
                                            .show_ui(ui, |ui| {
                                                for br in [128_u32, 192, 256, 320] {
                                                    if ui
                                                        .selectable_value(
                                                            &mut s.video.default_audio_bitrate_kbps,
                                                            br,
                                                            format!("{br} kbps"),
                                                        )
                                                        .changed()
                                                    {
                                                        state.dirty = true;
                                                    }
                                                }
                                            });
                                        egui::ComboBox::from_id_salt("set_aud_fmt")
                                            .selected_text(s.video.default_audio_format.label())
                                            .show_ui(ui, |ui| {
                                                for f in [
                                                    AudioOutputFormat::Best,
                                                    AudioOutputFormat::Mp3,
                                                    AudioOutputFormat::M4a,
                                                    AudioOutputFormat::Wav,
                                                    AudioOutputFormat::Flac,
                                                ] {
                                                    if ui
                                                        .selectable_value(
                                                            &mut s.video.default_audio_format,
                                                            f,
                                                            f.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        state.dirty = true;
                                                    }
                                                }
                                            });
                                    });
                                },
                            );

                            ui.add_space(10.0);

                            settings_group_card(
                                ui,
                                palette,
                                IconName::FileText,
                                "Subtitles, Metadata & yt-dlp",
                                "Automatic embedding, playlist folder organization, and CLI options",
                                |ui| {
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Download subtitles by default",
                                        "Fetch subtitles automatically when available",
                                        &mut s.video.download_subtitles_by_default,
                                    );
                                    setting_row(ui, palette, "Preferred subtitle language", |ui| {
                                        state.dirty |= ui
                                            .add(
                                                egui::TextEdit::singleline(
                                                    &mut s.video.subtitle_language,
                                                )
                                                .desired_width(120.0)
                                                .hint_text("en"),
                                            )
                                            .changed();
                                    });
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Embed thumbnail",
                                        "Write cover art into compatible media files",
                                        &mut s.video.embed_thumbnail,
                                    );
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Embed metadata",
                                        "Write uploader, title, and chapters metadata",
                                        &mut s.video.embed_metadata,
                                    );
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Organize playlists into subfolders",
                                        "Save playlist videos inside a playlist-named folder",
                                        &mut s.video.organize_playlists_in_folders,
                                    );
                                    setting_row(ui, palette, "Extra yt-dlp flags", |ui| {
                                        state.dirty |= ui
                                            .add(
                                                egui::TextEdit::singleline(
                                                    &mut s.video.extra_ytdlp_args,
                                                )
                                                .desired_width(280.0)
                                                .hint_text("--sponsorblock-remove sponsor"),
                                            )
                                            .changed();
                                    });
                                },
                            );
                        }

                        SettingsSection::Torrent => {
                            settings_group_card(
                                ui,
                                palette,
                                IconName::Magnet,
                                "Torrent Storage & Bandwidth",
                                "Managed aria2c storage folder and global BitTorrent speed caps",
                                |ui| {
                                    state.dirty |= path_row(
                                        ui,
                                        palette,
                                        "Torrent download folder",
                                        &mut s.torrent.download_dir,
                                    );
                                    setting_row(ui, palette, "Torrent download limit (KB/s, 0=unlimited)", |ui| {
                                        if ui
                                            .add(
                                                egui::TextEdit::singleline(
                                                    &mut state.torrent_dl_kb,
                                                )
                                                .desired_width(110.0),
                                            )
                                            .changed()
                                        {
                                            state.dirty = true;
                                        }
                                    });
                                    setting_row(ui, palette, "Torrent upload limit (KB/s, 0=unlimited)", |ui| {
                                        if ui
                                            .add(
                                                egui::TextEdit::singleline(
                                                    &mut state.torrent_ul_kb,
                                                )
                                                .desired_width(110.0),
                                            )
                                            .changed()
                                        {
                                            state.dirty = true;
                                        }
                                    });
                                },
                            );

                            ui.add_space(10.0);

                            settings_group_card(
                                ui,
                                palette,
                                IconName::Network,
                                "Peers, Seeding & RPC",
                                "Peer discovery, seeding ratio policy, and local aria2c RPC port",
                                |ui| {
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Enable DHT",
                                        "Distributed Hash Table for trackerless peer discovery",
                                        &mut s.torrent.enable_dht,
                                    );
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Enable Peer Exchange (PEX)",
                                        "Exchange peer lists directly with connected swarm peers",
                                        &mut s.torrent.enable_pex,
                                    );
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Seed after completion",
                                        "Continue seeding completed torrents up to the seed ratio limit",
                                        &mut s.torrent.seed_after_completion,
                                    );
                                    setting_row(ui, palette, "Default seed ratio (0=unlimited)", |ui| {
                                        if ui
                                            .add(
                                                egui::TextEdit::singleline(
                                                    &mut state.torrent_seed_ratio_input,
                                                )
                                                .desired_width(90.0)
                                                .hint_text("1.0"),
                                            )
                                            .changed()
                                        {
                                            state.dirty = true;
                                        }
                                    });
                                    setting_row(ui, palette, "Max peers per torrent", |ui| {
                                        state.dirty |= ui
                                            .add(
                                                egui::DragValue::new(
                                                    &mut s.torrent.max_peers_per_torrent,
                                                )
                                                .range(5..=300),
                                            )
                                            .changed();
                                    });
                                    setting_row(ui, palette, "Local aria2 RPC port (127.0.0.1)", |ui| {
                                        state.dirty |= ui
                                            .add(
                                                egui::DragValue::new(&mut s.torrent.rpc_port)
                                                    .range(1024..=65535),
                                            )
                                            .changed();
                                    });
                                },
                            );
                        }

                        SettingsSection::Network => {
                            settings_group_card(
                                ui,
                                palette,
                                IconName::ArrowDown,
                                "Global Bandwidth, Timeouts & User-Agent",
                                "Throttle total throughput and configure HTTP client defaults",
                                |ui| {
                                    setting_row(ui, palette, "Global download limit (KB/s, 0=unlimited)", |ui| {
                                        if ui
                                            .add(
                                                egui::TextEdit::singleline(&mut state.global_dl_kb)
                                                    .desired_width(110.0),
                                            )
                                            .changed()
                                        {
                                            state.dirty = true;
                                        }
                                    });
                                    setting_row(ui, palette, "Global upload limit (KB/s, 0=unlimited)", |ui| {
                                        if ui
                                            .add(
                                                egui::TextEdit::singleline(&mut state.global_ul_kb)
                                                    .desired_width(110.0),
                                            )
                                            .changed()
                                        {
                                            state.dirty = true;
                                        }
                                    });
                                    setting_row(ui, palette, "Timeouts (seconds)", |ui| {
                                        state.dirty |= ui
                                            .add(
                                                egui::DragValue::new(
                                                    &mut s.network.read_timeout_secs,
                                                )
                                                .range(10..=300),
                                            )
                                            .changed();
                                        ui.label("Read:");
                                        ui.add_space(8.0);
                                        state.dirty |= ui
                                            .add(
                                                egui::DragValue::new(
                                                    &mut s.network.connect_timeout_secs,
                                                )
                                                .range(5..=120),
                                            )
                                            .changed();
                                        ui.label("Connect:");
                                    });
                                    setting_row(ui, palette, "Network retries", |ui| {
                                        state.dirty |= ui
                                            .add(
                                                egui::DragValue::new(&mut s.network.retry_count)
                                                    .range(0..=10),
                                            )
                                            .changed();
                                    });
                                    setting_row(ui, palette, "Default User-Agent", |ui| {
                                        state.dirty |= ui
                                            .add(
                                                egui::TextEdit::singleline(&mut s.network.user_agent)
                                                    .desired_width(280.0),
                                            )
                                            .changed();
                                    });
                                },
                            );

                            ui.add_space(10.0);

                            settings_group_card(
                                ui,
                                palette,
                                IconName::Network,
                                "HTTP / SOCKS Proxy",
                                "Credentials are protected at rest using Windows DPAPI encryption",
                                |ui| {
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Enable proxy",
                                        "Route HTTP/HTTPS traffic through the specified proxy server",
                                        &mut s.network.proxy_enabled,
                                    );
                                    if s.network.proxy_enabled {
                                        setting_row(ui, palette, "Proxy URL", |ui| {
                                            state.dirty |= ui
                                                .add(
                                                    egui::TextEdit::singleline(
                                                        &mut s.network.proxy_url,
                                                    )
                                                    .desired_width(280.0)
                                                    .hint_text("http://127.0.0.1:8080"),
                                                )
                                                .changed();
                                        });
                                        setting_row(ui, palette, "Username", |ui| {
                                            state.dirty |= ui
                                                .add(
                                                    egui::TextEdit::singleline(
                                                        &mut s.network.proxy_username,
                                                    )
                                                    .desired_width(200.0),
                                                )
                                                .changed();
                                        });
                                        setting_row(ui, palette, "Password", |ui| {
                                            if s.network.proxy_password_protected.is_some()
                                                && secondary_icon_button(
                                                    ui,
                                                    palette,
                                                    IconName::Trash2,
                                                    "Clear",
                                                )
                                                .clicked()
                                            {
                                                s.network.proxy_password_protected = None;
                                                state.proxy_pass_input.clear();
                                                state.dirty = true;
                                            }
                                            let eye_icon = if state.show_proxy_pass {
                                                IconName::EyeOff
                                            } else {
                                                IconName::Eye
                                            };
                                            if crate::components::icon_action_button(
                                                ui,
                                                palette,
                                                eye_icon,
                                                "Toggle password visibility",
                                                palette.text_primary,
                                            )
                                            .clicked()
                                            {
                                                state.show_proxy_pass = !state.show_proxy_pass;
                                            }
                                            if ui
                                                .add(
                                                    egui::TextEdit::singleline(
                                                        &mut state.proxy_pass_input,
                                                    )
                                                    .password(!state.show_proxy_pass)
                                                    .desired_width(170.0)
                                                    .hint_text(
                                                        if s.network.proxy_password_protected.is_some() {
                                                            "Saved (enter to replace)"
                                                        } else {
                                                            "Optional password"
                                                        },
                                                    ),
                                                )
                                                .changed()
                                            {
                                                state.dirty = true;
                                            }
                                        });
                                    }
                                },
                            );
                        }

                        SettingsSection::Appearance => {
                            settings_group_card(
                                ui,
                                palette,
                                IconName::Eye,
                                "Theme & Accent Color",
                                "Switch dark/light mode and customize accent highlights",
                                |ui| {
                                    setting_row(ui, palette, "Theme mode", |ui| {
                                        for t in [
                                            ThemeMode::System,
                                            ThemeMode::Light,
                                            ThemeMode::Dark,
                                        ] {
                                            if ui
                                                .selectable_value(
                                                    &mut s.appearance.theme,
                                                    t,
                                                    t.label(),
                                                )
                                                .changed()
                                            {
                                                state.dirty = true;
                                            }
                                        }
                                    });
                                    setting_row(ui, palette, "Accent color", |ui| {
                                        for &acc in accent_options().iter().rev() {
                                            let [r, g, b] = acc.rgb();
                                            let selected = s.appearance.accent == acc;
                                            let dot_col = Color32::from_rgb(r, g, b);
                                            let fill = if selected {
                                                palette.accent_soft
                                            } else {
                                                Color32::TRANSPARENT
                                            };
                                            let stroke = if selected {
                                                Stroke::new(1.0, palette.accent)
                                            } else {
                                                Stroke::new(1.0, palette.border)
                                            };
                                            let resp = Frame::new()
                                                .fill(fill)
                                                .stroke(stroke)
                                                .corner_radius(CornerRadius::same(99))
                                                .inner_margin(Margin::symmetric(10, 4))
                                                .show(ui, |ui| {
                                                    ui.horizontal(|ui| {
                                                        let (dr, _) = ui.allocate_exact_size(
                                                            vec2(10.0, 10.0),
                                                            egui::Sense::hover(),
                                                        );
                                                        ui.painter().circle_filled(
                                                            dr.center(),
                                                            5.0,
                                                            dot_col,
                                                        );
                                                        ui.label(
                                                            RichText::new(acc.label())
                                                                .size(12.0),
                                                        );
                                                    });
                                                })
                                                .response
                                                .interact(egui::Sense::click())
                                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                                            if resp.clicked() {
                                                s.appearance.accent = acc;
                                                state.dirty = true;
                                            }
                                        }
                                    });
                                },
                            );

                            ui.add_space(10.0);

                            settings_group_card(
                                ui,
                                palette,
                                IconName::LayoutDashboard,
                                "Density & Rendering",
                                "Tune row density, animations, and live UI update rate",
                                |ui| {
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Compact list density",
                                        "Show denser download cards to fit more items on screen",
                                        &mut s.appearance.compact_mode,
                                    );
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Enable progress bar animations",
                                        "Animate active transfer shimmer bars",
                                        &mut s.appearance.animations_enabled,
                                    );
                                    setting_row(ui, palette, "UI refresh rate (updates/sec)", |ui| {
                                        state.dirty |= ui
                                            .add(
                                                egui::DragValue::new(
                                                    &mut s.appearance.ui_updates_per_sec,
                                                )
                                                .range(2..=15),
                                            )
                                            .changed();
                                    });
                                },
                            );
                        }

                        SettingsSection::Components => {
                            let missing_count = snap
                                .engines
                                .iter()
                                .filter(|e| !e.healthy || !e.secondary_binaries_ok)
                                .count();
                            let any_busy = snap.engines.iter().any(|e| e.active_op.is_some());

                            settings_group_card(
                                ui,
                                palette,
                                IconName::RefreshCw,
                                "Component Manager & Update Policy",
                                "Install, update, repair, roll back, and uninstall external download components",
                                |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        if missing_count == 0 && !snap.engines.is_empty() {
                                            status_badge(ui, "All Components Ready", palette.success);
                                        } else {
                                            status_badge(
                                                ui,
                                                &format!("{missing_count} Component(s) Need Attention"),
                                                palette.warning,
                                            );
                                        }
                                        ui.label(
                                            RichText::new(format!(
                                                "Managed store: {}",
                                                s.advanced.data_dir.join("components").display()
                                            ))
                                            .size(11.0)
                                            .color(palette.text_muted),
                                        );
                                    });
                                    ui.add_space(6.0);
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Check for component updates on startup",
                                        "Inspect official GitHub release tags for yt-dlp, FFmpeg, and aria2",
                                        &mut s.engines.auto_check_updates,
                                    );
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Auto-update MDM-managed components",
                                        "Automatically install newer verified releases for MDM-managed components",
                                        &mut s.engines.auto_update_engines,
                                    );
                                    ui.add_space(6.0);
                                    ui.horizontal_wrapped(|ui| {
                                        if ui
                                            .add_enabled_ui(!any_busy, |ui| {
                                                secondary_icon_button(
                                                    ui,
                                                    palette,
                                                    IconName::RefreshCw,
                                                    "Verify Health",
                                                )
                                            })
                                            .inner
                                            .clicked()
                                        {
                                            action = SettingsPageAction::RefreshComponents(false);
                                        }
                                        if ui
                                            .add_enabled_ui(!any_busy, |ui| {
                                                secondary_icon_button(
                                                    ui,
                                                    palette,
                                                    IconName::ExternalLink,
                                                    "Check Online Updates",
                                                )
                                            })
                                            .inner
                                            .clicked()
                                        {
                                            action = SettingsPageAction::RefreshComponents(true);
                                        }
                                        if missing_count > 0
                                            && ui
                                                .add_enabled_ui(!any_busy, |ui| {
                                                    primary_icon_button(
                                                        ui,
                                                        palette,
                                                        IconName::Download,
                                                        "Install All Missing",
                                                    )
                                                })
                                                .inner
                                                .clicked()
                                        {
                                            action = SettingsPageAction::InstallAllMissingComponents;
                                        }
                                    });
                                },
                            );

                            ui.add_space(10.0);

                            settings_group_card(
                                ui,
                                palette,
                                IconName::AppWindow,
                                "Installed & Available Components",
                                "Every download component uses mandatory SHA-256 verification and versioned storage",
                                |ui| {
                                    for eng in &snap.engines {
                                        let busy = eng.active_op.is_some();
                                        let is_healthy = eng.healthy && eng.secondary_binaries_ok;
                                        Frame::new()
                                            .fill(palette.bg_input)
                                            .stroke(Stroke::new(1.0, palette.border))
                                            .corner_radius(CornerRadius::same(9))
                                            .inner_margin(Margin::symmetric(12, 10))
                                            .show(ui, |ui| {
                                                ui.horizontal_wrapped(|ui| {
                                                    Icon::new(if is_healthy {
                                                        IconName::CircleCheck
                                                    } else {
                                                        IconName::TriangleAlert
                                                    })
                                                    .size(16.0)
                                                    .color(if is_healthy {
                                                        palette.success
                                                    } else if eng.installed {
                                                        palette.warning
                                                    } else {
                                                        palette.danger
                                                    })
                                                    .paint(ui);
                                                    ui.label(
                                                        RichText::new(eng.kind.label())
                                                            .size(13.5)
                                                            .strong(),
                                                    );
                                                    if is_healthy {
                                                        status_badge(
                                                            ui,
                                                            eng.version
                                                                .as_deref()
                                                                .unwrap_or("Healthy"),
                                                            palette.success,
                                                        );
                                                    } else if eng.installed {
                                                        status_badge(
                                                            ui,
                                                            "Repair Needed",
                                                            palette.warning,
                                                        );
                                                    } else {
                                                        status_badge(
                                                            ui,
                                                            "Not Installed",
                                                            palette.danger,
                                                        );
                                                    }
                                                    status_badge(
                                                        ui,
                                                        eng.install_source.label(),
                                                        match eng.install_source {
                                                            ComponentInstallSource::MdmManaged => palette.accent,
                                                            ComponentInstallSource::NotFound => palette.text_muted,
                                                            _ => palette.info,
                                                        },
                                                    );
                                                    if let Some(ref latest) = eng.latest_version {
                                                        let badge_txt = if eng.update_available {
                                                            format!("Update: {latest}")
                                                        } else {
                                                            format!("Latest: {latest}")
                                                        };
                                                        status_badge(
                                                            ui,
                                                            &badge_txt,
                                                            if eng.update_available {
                                                                palette.warning
                                                            } else {
                                                                palette.info
                                                            },
                                                        );
                                                    }
                                                });

                                                ui.add_space(4.0);
                                                let mut meta_parts = Vec::new();
                                                if !eng.required_by.is_empty() {
                                                    meta_parts.push(format!(
                                                        "Required by: {}",
                                                        eng.required_by.join(", ")
                                                    ));
                                                }
                                                if !eng.license.is_empty() {
                                                    meta_parts.push(format!("License: {}", eng.license));
                                                }
                                                if let Some(sz) = eng.size_bytes
                                                    && sz > 0
                                                {
                                                    meta_parts.push(format!("Size: {}", format_bytes(sz)));
                                                }
                                                if !meta_parts.is_empty() {
                                                    ui.label(
                                                        RichText::new(meta_parts.join("  ·  "))
                                                            .size(11.5)
                                                            .color(palette.text_secondary),
                                                    );
                                                }

                                                if let Some(ref sec_st) = eng.secondary_status {
                                                    ui.label(
                                                        RichText::new(format!("Paired check: {sec_st}"))
                                                            .size(11.0)
                                                            .color(if eng.secondary_binaries_ok {
                                                                palette.success
                                                            } else {
                                                                palette.warning
                                                            }),
                                                    );
                                                }

                                                if let Some(ref p) = eng.path {
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "Path: {}",
                                                            p.to_string_lossy()
                                                        ))
                                                        .size(11.0)
                                                        .color(palette.text_muted),
                                                    );
                                                }

                                                if let Some(ref prev) = eng.previous_version {
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "Rollback available: v{prev}"
                                                        ))
                                                        .size(11.0)
                                                        .color(palette.text_muted),
                                                    );
                                                }

                                                if let Some(ref err) = eng.error {
                                                    ui.add_space(2.0);
                                                    ui.label(
                                                        RichText::new(err)
                                                            .size(11.0)
                                                            .color(palette.danger),
                                                    );
                                                }

                                                if let Some(op) = eng.active_op {
                                                    ui.add_space(4.0);
                                                    ui.horizontal(|ui| {
                                                        Icon::new(IconName::LoaderCircle)
                                                            .size(14.0)
                                                            .color(palette.accent)
                                                            .paint_spinning(ui);
                                                        let label_text = match eng.op_progress {
                                                            Some(p) if p > 0.0 => {
                                                                format!(
                                                                    "{} ({}%)",
                                                                    op.label(),
                                                                    (p * 100.0).round().clamp(0.0, 100.0) as u32
                                                                )
                                                            }
                                                            _ => op.label().to_string(),
                                                        };
                                                        ui.label(
                                                            RichText::new(label_text)
                                                                .size(11.5)
                                                                .color(palette.accent),
                                                        );
                                                        if matches!(
                                                            op,
                                                            ComponentOp::Installing
                                                                | ComponentOp::Updating
                                                                | ComponentOp::Repairing
                                                        ) {
                                                            ui.with_layout(
                                                                egui::Layout::right_to_left(
                                                                    egui::Align::Center,
                                                                ),
                                                                |ui| {
                                                                    if icon_action_button(
                                                                        ui,
                                                                        palette,
                                                                        IconName::X,
                                                                        "Cancel component download",
                                                                        palette.danger,
                                                                    )
                                                                    .clicked()
                                                                    {
                                                                        action = SettingsPageAction::CancelComponentOp(
                                                                            eng.kind,
                                                                        );
                                                                    }
                                                                },
                                                            );
                                                        }
                                                    });
                                                    animated_progress_bar(
                                                        ui,
                                                        palette,
                                                        eng.op_progress.unwrap_or(0.35),
                                                        true,
                                                        palette.accent,
                                                        4.0,
                                                    );
                                                }

                                                ui.add_space(6.0);
                                                ui.add_enabled_ui(!busy, |ui| {
                                                    ui.horizontal_wrapped(|ui| {
                                                        let install_lbl = if !eng.installed {
                                                            "Install"
                                                        } else if eng.update_available {
                                                            "Update"
                                                        } else if eng.install_source != ComponentInstallSource::MdmManaged {
                                                            "Switch to Managed"
                                                        } else {
                                                            "Reinstall"
                                                        };

                                                        if !eng.installed || eng.update_available {
                                                            if primary_icon_button(
                                                                ui,
                                                                palette,
                                                                IconName::Download,
                                                                install_lbl,
                                                            )
                                                            .clicked()
                                                            {
                                                                action = SettingsPageAction::InstallOrUpdateComponent(eng.kind);
                                                            }
                                                        } else if secondary_icon_button(
                                                            ui,
                                                            palette,
                                                            IconName::Download,
                                                            install_lbl,
                                                        )
                                                        .clicked()
                                                        {
                                                            action = SettingsPageAction::InstallOrUpdateComponent(eng.kind);
                                                        }

                                                        if (eng.installed || eng.lifecycle == mdm_models::ComponentLifecycleState::Corrupted)
                                                            && secondary_icon_button(
                                                                ui,
                                                                palette,
                                                                IconName::RefreshCw,
                                                                "Repair",
                                                            )
                                                            .clicked()
                                                        {
                                                            action = SettingsPageAction::RepairComponent(eng.kind);
                                                        }

                                                        if eng.previous_version.is_some()
                                                            && secondary_icon_button(
                                                                ui,
                                                                palette,
                                                                IconName::History,
                                                                "Rollback",
                                                            )
                                                            .clicked()
                                                        {
                                                            action = SettingsPageAction::RollbackComponent(eng.kind);
                                                        }

                                                        let can_uninstall = matches!(
                                                            eng.install_source,
                                                            ComponentInstallSource::MdmManaged
                                                                | ComponentInstallSource::LegacyManaged
                                                        ) || eng.lifecycle == mdm_models::ComponentLifecycleState::Corrupted;

                                                        if can_uninstall
                                                            && secondary_icon_button(
                                                                ui,
                                                                palette,
                                                                IconName::Trash2,
                                                                "Uninstall",
                                                            )
                                                            .clicked()
                                                        {
                                                            action = SettingsPageAction::UninstallComponent(eng.kind);
                                                        }

                                                        if secondary_icon_button(
                                                            ui,
                                                            palette,
                                                            IconName::FolderOpen,
                                                            "Browse .exe",
                                                        )
                                                        .clicked()
                                                            && let Some(p) = rfd::FileDialog::new()
                                                                .add_filter("Executable", &["exe"])
                                                                .pick_file()
                                                        {
                                                            match eng.kind {
                                                                ManagedEngineKind::YtDlp => {
                                                                    s.engines.ytdlp_path = Some(p)
                                                                }
                                                                ManagedEngineKind::Aria2 => {
                                                                    s.engines.aria2_path = Some(p)
                                                                }
                                                                ManagedEngineKind::Ffmpeg => {
                                                                    s.engines.ffmpeg_path = Some(p)
                                                                }
                                                                ManagedEngineKind::Deno => {
                                                                    s.engines.deno_path = Some(p)
                                                                }
                                                            }
                                                            state.dirty = true;
                                                        }

                                                        let has_override = match eng.kind {
                                                            ManagedEngineKind::YtDlp => {
                                                                s.engines.ytdlp_path.is_some()
                                                            }
                                                            ManagedEngineKind::Aria2 => {
                                                                s.engines.aria2_path.is_some()
                                                            }
                                                            ManagedEngineKind::Ffmpeg => {
                                                                s.engines.ffmpeg_path.is_some()
                                                            }
                                                            ManagedEngineKind::Deno => {
                                                                s.engines.deno_path.is_some()
                                                            }
                                                        };
                                                        if has_override
                                                            && secondary_icon_button(
                                                                ui,
                                                                palette,
                                                                IconName::X,
                                                                "Clear Override",
                                                            )
                                                            .clicked()
                                                        {
                                                            match eng.kind {
                                                                ManagedEngineKind::YtDlp => {
                                                                    s.engines.ytdlp_path = None
                                                                }
                                                                ManagedEngineKind::Aria2 => {
                                                                    s.engines.aria2_path = None
                                                                }
                                                                ManagedEngineKind::Ffmpeg => {
                                                                    s.engines.ffmpeg_path = None
                                                                }
                                                                ManagedEngineKind::Deno => {
                                                                    s.engines.deno_path = None
                                                                }
                                                            }
                                                            state.dirty = true;
                                                        }
                                                    });
                                                });
                                            });
                                        ui.add_space(6.0);
                                    }
                                },
                            );
                        }

                        SettingsSection::Advanced => {
                            settings_group_card(
                                ui,
                                palette,
                                IconName::Power,
                                "Protocols, Logging & Power",
                                "Low-level protocol toggles, logging verbosity, and auto-exit timing",
                                |ui| {
                                    setting_row(ui, palette, "Logging verbosity", |ui| {
                                        egui::ComboBox::from_id_salt("set_log_level")
                                            .selected_text(&s.advanced.log_level)
                                            .show_ui(ui, |ui| {
                                                for lvl in ["trace", "debug", "info", "warn", "error"]
                                                {
                                                    if ui
                                                        .selectable_value(
                                                            &mut s.advanced.log_level,
                                                            lvl.to_string(),
                                                            lvl,
                                                        )
                                                        .changed()
                                                    {
                                                        state.dirty = true;
                                                    }
                                                }
                                            });
                                    });
                                    state.dirty |= toggle_row(
                                        ui,
                                        palette,
                                        "Allow FTP download URLs",
                                        "Permit ftp:// links in addition to HTTP/HTTPS",
                                        &mut s.advanced.ftp_enabled,
                                    );
                                    setting_row(ui, palette, "Auto-exit countdown delay (seconds)", |ui| {
                                        state.dirty |= ui
                                            .add(
                                                egui::DragValue::new(
                                                    &mut s.advanced.shutdown_delay_secs,
                                                )
                                                .range(3..=120),
                                            )
                                            .changed();
                                    });
                                },
                            );

                            ui.add_space(10.0);

                            settings_group_card(
                                ui,
                                palette,
                                IconName::Save,
                                "Data, Backups & Reset",
                                "Back up or restore SQLite state, export diagnostics, or reset defaults",
                                |ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "Application data directory: {}",
                                            s.advanced.data_dir.display()
                                        ))
                                        .size(12.0)
                                        .color(palette.text_secondary),
                                    );
                                    ui.add_space(8.0);
                                    ui.horizontal_wrapped(|ui| {
                                        if secondary_icon_button(
                                            ui,
                                            palette,
                                            IconName::ExternalLink,
                                            "Open Data Folder",
                                        )
                                        .clicked()
                                        {
                                            action = SettingsPageAction::OpenDataDir(
                                                s.advanced.data_dir.clone(),
                                            );
                                        }
                                        if secondary_icon_button(
                                            ui,
                                            palette,
                                            IconName::Save,
                                            "Backup Database...",
                                        )
                                        .clicked()
                                            && let Some(dest) = rfd::FileDialog::new()
                                                .set_file_name("mdm-backup.db")
                                                .save_file()
                                        {
                                            action = SettingsPageAction::BackupDatabase(dest);
                                        }
                                        if secondary_icon_button(
                                            ui,
                                            palette,
                                            IconName::FolderOpen,
                                            "Restore Database...",
                                        )
                                        .clicked()
                                            && let Some(src) = rfd::FileDialog::new().pick_file()
                                        {
                                            action = SettingsPageAction::RestoreDatabase(src);
                                        }
                                        if secondary_icon_button(
                                            ui,
                                            palette,
                                            IconName::FileText,
                                            "Export Settings JSON...",
                                        )
                                        .clicked()
                                            && let Some(dest) = rfd::FileDialog::new()
                                                .set_file_name("mdm-settings-backup.json")
                                                .save_file()
                                        {
                                            action = SettingsPageAction::ExportJsonConfig(dest);
                                        }
                                        if secondary_icon_button(
                                            ui,
                                            palette,
                                            IconName::Clipboard,
                                            "Export Diagnostics...",
                                        )
                                        .clicked()
                                            && let Some(dest) = rfd::FileDialog::new()
                                                .set_file_name("mdm-diagnostics.txt")
                                                .save_file()
                                        {
                                            action = SettingsPageAction::ExportDiagnostics(dest);
                                        }
                                        if secondary_icon_button(
                                            ui,
                                            palette,
                                            IconName::Trash2,
                                            "Reset All Settings",
                                        )
                                        .clicked()
                                        {
                                            reset_requested = true;
                                            action = SettingsPageAction::ResetDefaults;
                                        }
                                    });
                                },
                            );

                            ui.add_space(10.0);

                            settings_group_card(
                                ui,
                                palette,
                                IconName::FileText,
                                "Recent Diagnostics Log (Redacted)",
                                "Sensitive tokens and proxy passwords are masked automatically",
                                |ui| {
                                    egui::ScrollArea::vertical()
                                        .id_salt("settings_diag_log_scroll")
                                        .max_height(200.0)
                                        .show(ui, |ui| {
                                            if recent_logs.is_empty() {
                                                ui.label(
                                                    RichText::new("No diagnostic entries recorded yet.")
                                                        .size(11.5)
                                                        .color(palette.text_muted),
                                                );
                                            } else {
                                                for line in recent_logs.iter().rev().take(80).rev() {
                                                    ui.label(
                                                        RichText::new(line)
                                                            .monospace()
                                                            .size(11.0)
                                                            .color(palette.text_muted),
                                                    );
                                                }
                                            }
                                        });
                                },
                            );
                        }
                    }
            ui.add_space(12.0);
        });

    if reset_requested {
        state.draft = None;
    }

    action
}

fn settings_group_card(
    ui: &mut Ui,
    palette: &MdmPalette,
    icon: IconName,
    title: &str,
    subtitle: &str,
    add_contents: impl FnOnce(&mut Ui),
) {
    let target_w = ui.available_width().max(260.0);
    Frame::new()
        .fill(palette.bg_card)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width((target_w - 34.0).max(220.0));
            ui.horizontal(|ui| {
                Icon::new(icon).size(17.0).color(palette.accent).paint(ui);
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(title)
                            .size(14.5)
                            .strong()
                            .color(palette.text_primary),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(subtitle).size(11.5).color(palette.text_muted),
                        )
                        .wrap(),
                    );
                });
            });
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);
            add_contents(ui);
        });
}

fn setting_row(ui: &mut Ui, palette: &MdmPalette, label: &str, control: impl FnOnce(&mut Ui)) {
    let row_w = ui.available_width().max(220.0);
    let label_w = (row_w * 0.48).clamp(140.0, 340.0);
    ui.allocate_ui_with_layout(
        vec2(row_w, 0.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_height(26.0);
            ui.allocate_ui_with_layout(
                vec2(label_w, 0.0),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(label).size(12.5).color(palette.text_primary),
                        )
                        .wrap(),
                    );
                },
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control);
        },
    );
    ui.add_space(4.0);
}

fn toggle_row(
    ui: &mut Ui,
    palette: &MdmPalette,
    title: &str,
    hint: &str,
    value: &mut bool,
) -> bool {
    let mut changed = false;
    let row_w = ui.available_width().max(220.0);
    let label_w = (row_w - 42.0).max(140.0);
    ui.allocate_ui_with_layout(
        vec2(row_w, 0.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.allocate_ui_with_layout(
                vec2(label_w, 0.0),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    ui.label(RichText::new(title).size(12.5).color(palette.text_primary));
                    ui.add(
                        egui::Label::new(RichText::new(hint).size(11.0).color(palette.text_muted))
                            .wrap(),
                    );
                },
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                changed = ui.checkbox(value, "").changed();
            });
        },
    );
    ui.add_space(6.0);
    changed
}

fn path_row(ui: &mut Ui, palette: &MdmPalette, label: &str, path: &mut PathBuf) -> bool {
    let mut changed = false;
    let row_w = ui.available_width().max(260.0);
    let label_w = (row_w * 0.36).clamp(110.0, 240.0);
    let input_w = (row_w * 0.44).clamp(150.0, 270.0);
    ui.allocate_ui_with_layout(
        vec2(row_w, 0.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_height(28.0);
            ui.allocate_ui_with_layout(
                vec2(label_w, 0.0),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(label).size(12.5).color(palette.text_primary),
                        )
                        .wrap(),
                    );
                },
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if secondary_icon_button(ui, palette, IconName::FolderOpen, "Browse").clicked()
                    && let Some(dir) = rfd::FileDialog::new().pick_folder()
                {
                    *path = dir;
                    changed = true;
                }
                let mut s = path.to_string_lossy().to_string();
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut s)
                            .desired_width(input_w)
                            .min_size(vec2(input_w, 28.0)),
                    )
                    .changed()
                {
                    *path = PathBuf::from(s);
                    changed = true;
                }
            });
        },
    );
    ui.add_space(4.0);
    changed
}

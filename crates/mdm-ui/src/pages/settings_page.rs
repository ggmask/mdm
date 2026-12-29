use std::path::PathBuf;

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke, Ui, vec2};
use mdm_core::{
    AppUpdateAsset, AppUpdateInfo, BUY_ME_A_COFFEE_URL, ISSUES_URL, ManagerSnapshot, RELEASES_URL,
    REPO_URL, is_likely_installed_copy, protect_secret,
};
use mdm_models::{
    AppSettings, AudioOutputFormat, ComponentInstallSource, ComponentLifecycleState, ComponentOp,
    DownloadEngineKind, DuplicatePolicy, FileCategory, ManagedEngineKind, ThemeMode,
    VideoOutputFormat, VideoQualityPreset,
};

use crate::components::{
    animated_progress_bar, category_icon, danger_icon_button, format_bytes, icon_action_button,
    primary_icon_button, secondary_icon_button, status_badge,
};
use crate::icons::{Icon, IconName};
use crate::theme::{MdmPalette, accent_options};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    General,
    Downloads,
    Video,
    Torrent,
    Network,
    Appearance,
    Components,
    Advanced,
    About,
}

impl SettingsSection {
    pub fn preferences() -> &'static [Self] {
        &[
            Self::General,
            Self::Downloads,
            Self::Video,
            Self::Torrent,
            Self::Network,
            Self::Appearance,
        ]
    }

    pub fn system() -> &'static [Self] {
        &[Self::Components, Self::Advanced, Self::About]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Downloads => "Downloads",
            Self::Video => "Video & Audio",
            Self::Torrent => "Torrents",
            Self::Network => "Network",
            Self::Appearance => "Appearance",
            Self::Components => "Components",
            Self::Advanced => "Advanced",
            Self::About => "About",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::General => "Startup behavior, system tray, notifications, and clipboard watcher",
            Self::Downloads => "Default folder, category rules, concurrency, and automatic retries",
            Self::Video => "Default quality, formats, subtitles, and playlist handling",
            Self::Torrent => "Save folder, speed caps, peer discovery, and seeding defaults",
            Self::Network => "Global bandwidth limits and HTTP / SOCKS proxy settings",
            Self::Appearance => "Theme mode, accent color, density, and animations",
            Self::Components => "Install, update, repair, or manage external download engines",
            Self::Advanced => "Security, timeouts, backups, diagnostics, and power-user options",
            Self::About => "Version info, GitHub updates, support, and open-source credits",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::General => IconName::Settings,
            Self::Downloads => IconName::Download,
            Self::Video => IconName::Video,
            Self::Torrent => IconName::Magnet,
            Self::Network => IconName::Network,
            Self::Appearance => IconName::Eye,
            Self::Components => IconName::AppWindow,
            Self::Advanced => IconName::FileText,
            Self::About => IconName::Info,
        }
    }
}

#[derive(Debug, Default)]
pub struct AppUpdateUiState {
    pub checking: bool,
    pub info: Option<AppUpdateInfo>,
    pub error: Option<String>,
    pub downloading: bool,
    pub download_progress: f32,
    pub download_status: String,
    pub downloaded_path: Option<PathBuf>,
    pub downloaded_is_installer: bool,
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
    pub categories_expanded: bool,
    pub confirm_reset: bool,
    pub app_update: AppUpdateUiState,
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
            categories_expanded: false,
            confirm_reset: false,
            app_update: AppUpdateUiState::default(),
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
        self.confirm_reset = false;
        self.dirty = false;
    }

    fn build_draft_for_save(&self) -> Result<AppSettings, String> {
        let mut draft = self
            .draft
            .clone()
            .ok_or_else(|| "No settings draft loaded".to_string())?;

        let dl_kb = self.global_dl_kb.trim().parse::<u64>().unwrap_or(0);
        let ul_kb = self.global_ul_kb.trim().parse::<u64>().unwrap_or(0);
        draft.network.global_download_limit_bps = (dl_kb > 0).then_some(dl_kb.saturating_mul(1024));
        draft.network.global_upload_limit_bps = (ul_kb > 0).then_some(ul_kb.saturating_mul(1024));

        let t_dl_kb = self.torrent_dl_kb.trim().parse::<u64>().unwrap_or(0);
        let t_ul_kb = self.torrent_ul_kb.trim().parse::<u64>().unwrap_or(0);
        draft.torrent.global_download_limit_bps =
            (t_dl_kb > 0).then_some(t_dl_kb.saturating_mul(1024));
        draft.torrent.global_upload_limit_bps =
            (t_ul_kb > 0).then_some(t_ul_kb.saturating_mul(1024));

        let ratio = self
            .torrent_seed_ratio_input
            .trim()
            .parse::<f64>()
            .unwrap_or(0.0);
        draft.torrent.default_seed_ratio = (ratio.is_finite() && ratio > 0.0).then_some(ratio);

        if !self.proxy_pass_input.is_empty() {
            match protect_secret(&self.proxy_pass_input) {
                Ok(enc) => draft.network.proxy_password_protected = Some(enc),
                Err(e) => return Err(format!("Failed to encrypt proxy password: {e}")),
            }
        }

        draft.clipboard.ignored_domains = self
            .ignored_domains_input
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        for (rule, raw_exts) in draft
            .categories
            .iter_mut()
            .zip(self.category_exts_inputs.iter())
        {
            rule.extensions = raw_exts
                .split(',')
                .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
                .filter(|e| !e.is_empty())
                .collect();
        }

        // Keep retry count consistent across HTTP and download manager layers.
        draft.network.retry_count = draft.downloads.max_retries;
        // Interface is English (US) only.
        draft.general.language = "en-US".to_string();
        Ok(draft)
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
    CheckAppUpdate,
    DownloadAppUpdate {
        asset: AppUpdateAsset,
        is_installer: bool,
    },
    CancelAppUpdate,
    LaunchAppUpdate {
        path: PathBuf,
        is_installer: bool,
    },
    OpenUrl(String),
}

pub fn render_settings_page(
    ui: &mut Ui,
    palette: &MdmPalette,
    snap: &ManagerSnapshot,
    state: &mut SettingsPageState,
    recent_logs: &[String],
    brand_tex: Option<&egui::TextureHandle>,
) -> SettingsPageAction {
    state.sync_from_snapshot(&snap.settings);
    let mut action = SettingsPageAction::None;
    let mut save_error: Option<String> = None;

    let missing_components = snap
        .engines
        .iter()
        .filter(|e| !e.healthy || !e.secondary_binaries_ok)
        .count();

    // Top Header Bar
    ui.horizontal_wrapped(|ui| {
        ui.vertical(|ui| {
            ui.label(
                RichText::new("Settings")
                    .size(18.5)
                    .strong()
                    .color(palette.text_primary),
            );
            ui.label(
                RichText::new("Manage how Mask Download Manager behaves, downloads, and looks")
                    .size(11.5)
                    .color(palette.text_muted),
            );
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let save_resp = ui
                .add_enabled_ui(state.dirty, |ui| {
                    primary_icon_button(ui, palette, IconName::Save, "Save Changes")
                })
                .inner;
            if save_resp.clicked() {
                match state.build_draft_for_save() {
                    Ok(draft) => {
                        // Keep `state.dirty = true` until `AsyncResult::SettingsSaved` confirms persistence.
                        action = SettingsPageAction::Save(Box::new(draft));
                    }
                    Err(msg) => save_error = Some(msg),
                }
            }

            if state.dirty {
                if secondary_icon_button(ui, palette, IconName::RefreshCw, "Discard").clicked() {
                    state.load_from(&snap.settings);
                    return;
                }
                status_badge(ui, "Unsaved changes", palette.warning);
            }
        });
    });

    if let Some(err) = save_error {
        ui.add_space(4.0);
        ui.label(RichText::new(err).size(12.0).color(palette.danger));
    }

    ui.add_space(12.0);

    let mut reset_requested = false;
    let Some(ref mut s) = state.draft else {
        return action;
    };

    // Two-column layout: adaptive grouped left rail + clean scrollable content area.
    let avail = ui.available_rect_before_wrap();
    let total_h = avail.height().max(260.0);
    let compact_rail = avail.width() < 640.0;
    let rail_w = if compact_rail { 46.0_f32 } else { 164.0_f32 };
    let gap = 12.0_f32;
    let left_rect = egui::Rect::from_min_size(avail.min, vec2(rail_w, total_h));
    let right_min_x = (avail.min.x + rail_w + gap).min(avail.max.x);
    let right_rect = egui::Rect::from_min_max(egui::pos2(right_min_x, avail.min.y), avail.max);
    ui.allocate_rect(avail, egui::Sense::hover());

    // Left Navigation Rail
    let mut left_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(left_rect)
            .layout(egui::Layout::top_down(egui::Align::LEFT)),
    );
    Frame::new()
        .fill(palette.bg_card)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::same(if compact_rail { 5 } else { 8 }))
        .show(&mut left_ui, |ui| {
            ui.set_width(rail_w - if compact_rail { 10.0 } else { 16.0 });
            egui::ScrollArea::vertical()
                .id_salt("settings_rail_scroll")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if !compact_rail {
                        rail_group_label(ui, palette, "PREFERENCES");
                    }
                    for &sec in SettingsSection::preferences() {
                        if rail_item(ui, palette, sec, state.section == sec, None, compact_rail) {
                            state.section = sec;
                            state.confirm_reset = false;
                        }
                    }

                    ui.add_space(8.0);
                    if !compact_rail {
                        rail_group_label(ui, palette, "SYSTEM");
                    }
                    let app_update_ready = state
                        .app_update
                        .info
                        .as_ref()
                        .is_some_and(|i| i.update_available);
                    for &sec in SettingsSection::system() {
                        let badge = match sec {
                            SettingsSection::Components if missing_components > 0 => {
                                Some(missing_components.to_string())
                            }
                            SettingsSection::About if app_update_ready => Some("New".to_string()),
                            _ => None,
                        };
                        if rail_item(
                            ui,
                            palette,
                            sec,
                            state.section == sec,
                            badge.as_deref(),
                            compact_rail,
                        ) {
                            state.section = sec;
                            state.confirm_reset = false;
                        }
                    }
                });
        });

    // Right Scrollable Content Pane
    let mut right_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(right_rect)
            .layout(egui::Layout::top_down(egui::Align::LEFT)),
    );
    egui::ScrollArea::vertical()
        .id_salt("settings_content_scroll")
        .auto_shrink([false, false])
        .show(&mut right_ui, |ui| {
            let content_w = ui.available_width().clamp(280.0, 860.0);
            ui.set_width(content_w);

            // Section Title Banner
            ui.horizontal(|ui| {
                Icon::new(state.section.icon())
                    .size(18.0)
                    .color(palette.accent)
                    .paint(ui);
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(state.section.label())
                            .size(16.5)
                            .strong()
                            .color(palette.text_primary),
                    );
                    ui.label(
                        RichText::new(state.section.subtitle())
                            .size(12.0)
                            .color(palette.text_muted),
                    );
                });
            });
            ui.add_space(10.0);

            match state.section {
                SettingsSection::General => {
                    settings_group_card(
                        ui,
                        palette,
                        IconName::Settings,
                        "Startup & Window",
                        "Control how MDM launches, closes, and notifies you",
                        |ui| {
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Start with Windows",
                                "Launch MDM automatically when you sign in",
                                &mut s.general.start_with_windows,
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Start minimized to tray",
                                "Keep the main window hidden on startup",
                                &mut s.general.start_minimized,
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Minimize to tray when closing",
                                "Keep downloads running in the background",
                                &mut s.general.minimize_to_tray,
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Desktop notifications",
                                "Show alerts when downloads finish or fail",
                                &mut s.general.notifications_enabled,
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Warn before exiting active transfers",
                                "Ask for confirmation if downloads are still running",
                                &mut s.general.confirm_before_exit_with_active,
                            );
                        },
                    );

                    ui.add_space(10.0);

                    settings_group_card(
                        ui,
                        palette,
                        IconName::Clipboard,
                        "Clipboard Catcher",
                        "Detect download links automatically when copied",
                        |ui| {
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Monitor clipboard for links",
                                "Watch for HTTP, video, and magnet URLs",
                                &mut s.clipboard.enabled,
                            );
                            if s.clipboard.enabled {
                                ui.add_space(2.0);
                                ui.separator();
                                ui.add_space(6.0);
                                state.dirty |= toggle_row(
                                    ui,
                                    palette,
                                    "Ask before adding",
                                    "Show a confirmation prompt instead of starting silently",
                                    &mut s.clipboard.ask_before_downloading,
                                );
                                state.dirty |= toggle_row(
                                    ui,
                                    palette,
                                    "Auto-add direct file links",
                                    "Queue recognized binary links without opening the dialog",
                                    &mut s.clipboard.auto_add_direct_links,
                                );
                                state.dirty |= toggle_row(
                                    ui,
                                    palette,
                                    "Skip duplicate URLs",
                                    "Ignore links already present in your download list",
                                    &mut s.clipboard.ignore_duplicate_urls,
                                );
                                setting_row(
                                    ui,
                                    palette,
                                    "Ignored domains",
                                    Some("Comma-separated hostnames to never capture"),
                                    |ui| {
                                        if ui
                                            .add(
                                                egui::TextEdit::singleline(
                                                    &mut state.ignored_domains_input,
                                                )
                                                .desired_width(250.0)
                                                .hint_text("localhost, 127.0.0.1"),
                                            )
                                            .changed()
                                        {
                                            state.dirty = true;
                                        }
                                    },
                                );
                            }
                        },
                    );
                }

                SettingsSection::Downloads => {
                    settings_group_card(
                        ui,
                        palette,
                        IconName::FolderOpen,
                        "Save Location & Naming",
                        "Choose where files go and how duplicates are handled",
                        |ui| {
                            state.dirty |= path_row(
                                ui,
                                palette,
                                "Default download folder",
                                &mut s.general.default_download_dir,
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Auto-sort into category folders",
                                "Route files into Videos, Music, Archives, Documents, etc.",
                                &mut s.downloads.auto_categorize,
                            );
                            setting_row(ui, palette, "Default category", None, |ui| {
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
                            setting_row(ui, palette, "When a file already exists", None, |ui| {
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
                        },
                    );

                    ui.add_space(10.0);

                    settings_group_card(
                        ui,
                        palette,
                        IconName::ListOrdered,
                        "Concurrency & Speed",
                        "Balance download speed and simultaneous transfers",
                        |ui| {
                            setting_row(
                                ui,
                                palette,
                                "Connections per direct file",
                                Some("Splits supported files into parallel chunks (1–32)"),
                                |ui| {
                                    state.dirty |= ui
                                        .add(
                                            egui::DragValue::new(
                                                &mut s.downloads.default_connections,
                                            )
                                            .range(1..=32),
                                        )
                                        .changed();
                                },
                            );
                            setting_row(
                                ui,
                                palette,
                                "Simultaneous downloads",
                                Some("Maximum active tasks per engine"),
                                |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new("Direct")
                                                .size(11.5)
                                                .color(palette.text_muted),
                                        );
                                        state.dirty |= ui
                                            .add(
                                                egui::DragValue::new(
                                                    &mut s.downloads.max_simultaneous_downloads,
                                                )
                                                .range(1..=20),
                                            )
                                            .changed();
                                        ui.add_space(8.0);
                                        ui.label(
                                            RichText::new("Video")
                                                .size(11.5)
                                                .color(palette.text_muted),
                                        );
                                        state.dirty |= ui
                                            .add(
                                                egui::DragValue::new(
                                                    &mut s.downloads.max_simultaneous_video,
                                                )
                                                .range(1..=10),
                                            )
                                            .changed();
                                        ui.add_space(8.0);
                                        ui.label(
                                            RichText::new("Torrent")
                                                .size(11.5)
                                                .color(palette.text_muted),
                                        );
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
                        },
                    );

                    ui.add_space(10.0);

                    settings_group_card(
                        ui,
                        palette,
                        IconName::RefreshCw,
                        "Automatic Retries",
                        "Recover automatically from temporary connection drops",
                        |ui| {
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Auto-retry failed downloads",
                                "Re-try transient HTTP and network errors automatically",
                                &mut s.downloads.auto_retry,
                            );
                            if s.downloads.auto_retry {
                                setting_row(ui, palette, "Retry policy", None, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new("Max retries")
                                                .size(11.5)
                                                .color(palette.text_muted),
                                        );
                                        state.dirty |= ui
                                            .add(
                                                egui::DragValue::new(&mut s.downloads.max_retries)
                                                    .range(0..=10),
                                            )
                                            .changed();
                                        ui.add_space(10.0);
                                        ui.label(
                                            RichText::new("Delay (s)")
                                                .size(11.5)
                                                .color(palette.text_muted),
                                        );
                                        state.dirty |= ui
                                            .add(
                                                egui::DragValue::new(
                                                    &mut s.downloads.retry_delay_secs,
                                                )
                                                .range(1..=120),
                                            )
                                            .changed();
                                    });
                                });
                            }
                        },
                    );

                    ui.add_space(10.0);

                    // Collapsible Category Folders & Extensions card (replaces separate noisy tab).
                    let target_w = ui.available_width().max(260.0);
                    Frame::new()
                        .fill(palette.bg_card)
                        .stroke(Stroke::new(1.0, palette.border))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_width((target_w - 34.0).max(220.0));
                            ui.horizontal(|ui| {
                                Icon::new(IconName::FolderOpen)
                                    .size(17.0)
                                    .color(palette.accent)
                                    .paint(ui);
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new("Category Folders & File Types")
                                            .size(14.5)
                                            .strong()
                                            .color(palette.text_primary),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "{} categories configured for automatic sorting",
                                            s.categories.len()
                                        ))
                                        .size(11.5)
                                        .color(palette.text_muted),
                                    );
                                });
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let lbl = if state.categories_expanded {
                                            "Hide"
                                        } else {
                                            "Customize"
                                        };
                                        let ic = if state.categories_expanded {
                                            IconName::ChevronUp
                                        } else {
                                            IconName::ChevronDown
                                        };
                                        if secondary_icon_button(ui, palette, ic, lbl).clicked() {
                                            state.categories_expanded = !state.categories_expanded;
                                        }
                                    },
                                );
                            });

                            if state.categories_expanded {
                                ui.add_space(8.0);
                                ui.separator();
                                ui.add_space(8.0);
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
                                                    .size(15.0)
                                                    .color(palette.accent)
                                                    .paint(ui);
                                                ui.label(
                                                    RichText::new(rule.category.label())
                                                        .strong()
                                                        .size(12.5),
                                                );
                                            });
                                            ui.add_space(6.0);
                                            state.dirty |= path_row(
                                                ui,
                                                palette,
                                                "Folder",
                                                &mut rule.directory,
                                            );
                                            setting_row(
                                                ui,
                                                palette,
                                                "Extensions",
                                                Some("Comma-separated, e.g. mp4, mkv"),
                                                |ui| {
                                                    if ui
                                                        .add(
                                                            egui::TextEdit::singleline(
                                                                &mut state.category_exts_inputs
                                                                    [idx],
                                                            )
                                                            .desired_width(250.0)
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
                            }
                        });
                }

                SettingsSection::Video => {
                    settings_group_card(
                        ui,
                        palette,
                        IconName::Video,
                        "Quality & Format Defaults",
                        "Pre-selected options when adding YouTube and website media links",
                        |ui| {
                            setting_row(ui, palette, "Video quality", None, |ui| {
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
                            setting_row(ui, palette, "Video container", None, |ui| {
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
                            setting_row(ui, palette, "Audio extraction", None, |ui| {
                                ui.horizontal(|ui| {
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
                                });
                            });
                        },
                    );

                    ui.add_space(10.0);

                    settings_group_card(
                        ui,
                        palette,
                        IconName::FileText,
                        "Subtitles, Metadata & Playlists",
                        "Automatic extras applied during video downloads",
                        |ui| {
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Download subtitles automatically",
                                "Fetch captions when available",
                                &mut s.video.download_subtitles_by_default,
                            );
                            if s.video.download_subtitles_by_default {
                                setting_row(
                                    ui,
                                    palette,
                                    "Subtitle language",
                                    Some("ISO code such as en, es, or hi"),
                                    |ui| {
                                        state.dirty |= ui
                                            .add(
                                                egui::TextEdit::singleline(
                                                    &mut s.video.subtitle_language,
                                                )
                                                .desired_width(110.0)
                                                .hint_text("en"),
                                            )
                                            .changed();
                                    },
                                );
                            }
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Embed cover thumbnail",
                                "Attach artwork directly into compatible audio/video files",
                                &mut s.video.embed_thumbnail,
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Embed title & chapter metadata",
                                "Include uploader, description, and chapters",
                                &mut s.video.embed_metadata,
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Save playlists in subfolders",
                                "Group playlist items inside a named directory",
                                &mut s.video.organize_playlists_in_folders,
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Number playlist videos",
                                "Prefix playlist filenames with 01 - , 02 - , ...",
                                &mut s.video.number_playlist_videos,
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Auto-remux finished video to MP4",
                                "Stream-copy .ts/.mkv into .mp4 without re-encoding",
                                &mut s.video.remux_to_mp4,
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Save sidecar subtitles (.srt)",
                                "Keep subtitles as standalone .srt files next to the video",
                                &mut s.video.write_subtitles_file,
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Allow auto-generated captions",
                                "Fallback to automatic captions when manual subs are missing",
                                &mut s.video.auto_subtitles,
                            );
                            setting_row(
                                ui,
                                palette,
                                "SponsorBlock",
                                Some("Mark sponsor segments as chapters or remove them"),
                                |ui| {
                                    egui::ComboBox::from_id_salt("video_sponsorblock")
                                        .selected_text(s.video.sponsorblock.label())
                                        .show_ui(ui, |ui| {
                                            for mode in [
                                                mdm_models::SponsorBlockMode::Off,
                                                mdm_models::SponsorBlockMode::Mark,
                                                mdm_models::SponsorBlockMode::Remove,
                                            ] {
                                                if ui
                                                    .selectable_value(
                                                        &mut s.video.sponsorblock,
                                                        mode,
                                                        mode.label(),
                                                    )
                                                    .changed()
                                                {
                                                    state.dirty = true;
                                                }
                                            }
                                        });
                                },
                            );
                            setting_row(
                                ui,
                                palette,
                                "Preferred video codec",
                                Some("Select codec preference when multiple formats exist"),
                                |ui| {
                                    egui::ComboBox::from_id_salt("video_codec_pref")
                                        .selected_text(s.video.preferred_codec.label())
                                        .show_ui(ui, |ui| {
                                            for codec in [
                                                mdm_models::PreferredVideoCodec::Auto,
                                                mdm_models::PreferredVideoCodec::H264,
                                                mdm_models::PreferredVideoCodec::Vp9,
                                                mdm_models::PreferredVideoCodec::Av1,
                                            ] {
                                                if ui
                                                    .selectable_value(
                                                        &mut s.video.preferred_codec,
                                                        codec,
                                                        codec.label(),
                                                    )
                                                    .changed()
                                                {
                                                    state.dirty = true;
                                                }
                                            }
                                        });
                                },
                            );
                        },
                    );
                }

                SettingsSection::Torrent => {
                    settings_group_card(
                        ui,
                        palette,
                        IconName::Magnet,
                        "Storage & Speed Caps",
                        "Where torrents are saved and optional BitTorrent speed limits",
                        |ui| {
                            state.dirty |= path_row(
                                ui,
                                palette,
                                "Torrent download folder",
                                &mut s.torrent.download_dir,
                            );
                            state.dirty |= speed_limit_row(
                                ui,
                                palette,
                                "Download limit",
                                &mut state.torrent_dl_kb,
                            );
                            state.dirty |= speed_limit_row(
                                ui,
                                palette,
                                "Upload limit",
                                &mut state.torrent_ul_kb,
                            );
                        },
                    );

                    ui.add_space(10.0);

                    settings_group_card(
                        ui,
                        palette,
                        IconName::Network,
                        "Peers & Seeding",
                        "Control discovery protocols and sharing after completion",
                        |ui| {
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Enable DHT",
                                "Discover peers without relying solely on trackers",
                                &mut s.torrent.enable_dht,
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Enable Peer Exchange (PEX)",
                                "Share peer lists directly with connected swarm peers",
                                &mut s.torrent.enable_pex,
                            );
                            setting_row(
                                ui,
                                palette,
                                "Max peers per torrent",
                                Some("Higher values can improve swarm speed (5–300)"),
                                |ui| {
                                    state.dirty |= ui
                                        .add(
                                            egui::DragValue::new(
                                                &mut s.torrent.max_peers_per_torrent,
                                            )
                                            .range(5..=300),
                                        )
                                        .changed();
                                },
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Seed after completion",
                                "Continue uploading until the target ratio is reached",
                                &mut s.torrent.seed_after_completion,
                            );
                            if s.torrent.seed_after_completion {
                                setting_row(
                                    ui,
                                    palette,
                                    "Target seed ratio",
                                    Some("Enter 0 for unlimited seeding"),
                                    |ui| {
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
                                    },
                                );
                            }
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Flat multi-file torrents",
                                "Save multi-file torrents directly into destination without wrapper folder",
                                &mut s.torrent.no_wrapper_folder,
                            );
                        },
                    );
                }

                SettingsSection::Network => {
                    settings_group_card(
                        ui,
                        palette,
                        IconName::ArrowDown,
                        "Global Speed Limits",
                        "Cap combined bandwidth used across all downloads",
                        |ui| {
                            state.dirty |= speed_limit_row(
                                ui,
                                palette,
                                "Global download limit",
                                &mut state.global_dl_kb,
                            );
                            state.dirty |= speed_limit_row(
                                ui,
                                palette,
                                "Global upload limit",
                                &mut state.global_ul_kb,
                            );
                        },
                    );

                    ui.add_space(10.0);

                    settings_group_card(
                        ui,
                        palette,
                        IconName::Network,
                        "HTTP / SOCKS Proxy",
                        "Credentials are encrypted on this PC using Windows DPAPI",
                        |ui| {
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Use a proxy server",
                                "Route HTTP/HTTPS traffic through your configured proxy",
                                &mut s.network.proxy_enabled,
                            );
                            if s.network.proxy_enabled {
                                ui.add_space(2.0);
                                ui.separator();
                                ui.add_space(6.0);
                                setting_row(
                                    ui,
                                    palette,
                                    "Proxy URL",
                                    Some("Supports http://, https://, and socks5://"),
                                    |ui| {
                                        state.dirty |= ui
                                            .add(
                                                egui::TextEdit::singleline(
                                                    &mut s.network.proxy_url,
                                                )
                                                .desired_width(260.0)
                                                .hint_text("http://127.0.0.1:8080"),
                                            )
                                            .changed();
                                    },
                                );
                                setting_row(ui, palette, "Username", None, |ui| {
                                    state.dirty |= ui
                                        .add(
                                            egui::TextEdit::singleline(
                                                &mut s.network.proxy_username,
                                            )
                                            .desired_width(200.0)
                                            .hint_text("Optional"),
                                        )
                                        .changed();
                                });
                                setting_row(ui, palette, "Password", None, |ui| {
                                    ui.horizontal(|ui| {
                                        if ui
                                            .add(
                                                egui::TextEdit::singleline(
                                                    &mut state.proxy_pass_input,
                                                )
                                                .password(!state.show_proxy_pass)
                                                .desired_width(175.0)
                                                .hint_text(
                                                    if s.network.proxy_password_protected.is_some()
                                                    {
                                                        "Saved (type to replace)"
                                                    } else {
                                                        "Optional"
                                                    },
                                                ),
                                            )
                                            .changed()
                                        {
                                            state.dirty = true;
                                        }
                                        let eye_icon = if state.show_proxy_pass {
                                            IconName::EyeOff
                                        } else {
                                            IconName::Eye
                                        };
                                        if icon_action_button(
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
                                    });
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
                        "Theme & Accent",
                        "Choose light or dark mode and your highlight color",
                        |ui| {
                            setting_row(ui, palette, "Theme mode", None, |ui| {
                                ui.horizontal(|ui| {
                                    for t in [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark]
                                    {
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
                            });
                            setting_row(ui, palette, "Accent color", None, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    for &acc in accent_options() {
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
                                            .inner_margin(Margin::symmetric(10, 5))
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
                                                    ui.label(RichText::new(acc.label()).size(12.0));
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
                            });
                        },
                    );

                    ui.add_space(10.0);

                    settings_group_card(
                        ui,
                        palette,
                        IconName::LayoutDashboard,
                        "Display & Motion",
                        "Adjust spacing and animation preferences",
                        |ui| {
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Compact list view",
                                "Show tighter rows so more downloads fit on screen",
                                &mut s.appearance.compact_mode,
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Progress bar animations",
                                "Show a subtle animated shimmer on active downloads",
                                &mut s.appearance.animations_enabled,
                            );
                        },
                    );
                }

                SettingsSection::Components => {
                    let any_busy = snap.engines.iter().any(|e| e.active_op.is_some());

                    settings_group_card(
                        ui,
                        palette,
                        IconName::RefreshCw,
                        "Update Policy",
                        "Official verified binaries downloaded with SHA-256 verification",
                        |ui| {
                            ui.horizontal_wrapped(|ui| {
                                if missing_components == 0 && !snap.engines.is_empty() {
                                    status_badge(ui, "All Components Ready", palette.success);
                                } else {
                                    status_badge(
                                        ui,
                                        &format!("{missing_components} Need Attention"),
                                        palette.warning,
                                    );
                                }
                                ui.label(
                                    RichText::new(format!(
                                        "Folder: {}",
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
                                "Check for updates on startup",
                                "Compare installed versions against official GitHub releases",
                                &mut s.engines.auto_check_updates,
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Auto-update managed components",
                                "Keep MDM-managed tools up to date automatically",
                                &mut s.engines.auto_update_engines,
                            );
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                if missing_components > 0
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
                                if ui
                                    .add_enabled_ui(!any_busy, |ui| {
                                        secondary_icon_button(
                                            ui,
                                            palette,
                                            IconName::ExternalLink,
                                            "Check Updates",
                                        )
                                    })
                                    .inner
                                    .clicked()
                                {
                                    action = SettingsPageAction::RefreshComponents(true);
                                }
                                if ui
                                    .add_enabled_ui(!any_busy, |ui| {
                                        secondary_icon_button(
                                            ui,
                                            palette,
                                            IconName::RefreshCw,
                                            "Verify All",
                                        )
                                    })
                                    .inner
                                    .clicked()
                                {
                                    action = SettingsPageAction::RefreshComponents(false);
                                }
                            });
                        },
                    );

                    ui.add_space(10.0);

                    settings_group_card(
                        ui,
                        palette,
                        IconName::AppWindow,
                        "Managed Engines",
                        "Install, update, repair, roll back, or select a custom executable",
                        |ui| {
                            for eng in &snap.engines {
                                let busy = eng.active_op.is_some();
                                let is_healthy = eng.healthy && eng.secondary_binaries_ok;
                                Frame::new()
                                    .fill(palette.bg_input)
                                    .stroke(Stroke::new(1.0, palette.border))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::symmetric(12, 10))
                                    .show(ui, |ui| {
                                        // Title & status badges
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
                                                    eng.version.as_deref().unwrap_or("Ready"),
                                                    palette.success,
                                                );
                                            } else if eng.installed {
                                                status_badge(ui, "Repair Needed", palette.warning);
                                            } else {
                                                status_badge(ui, "Not Installed", palette.danger);
                                            }
                                            if eng.update_available
                                                && let Some(ref latest) = eng.latest_version
                                            {
                                                status_badge(
                                                    ui,
                                                    &format!("Update: {latest}"),
                                                    palette.warning,
                                                );
                                            }
                                            status_badge(
                                                ui,
                                                eng.install_source.label(),
                                                match eng.install_source {
                                                    ComponentInstallSource::MdmManaged => {
                                                        palette.accent
                                                    }
                                                    ComponentInstallSource::NotFound => {
                                                        palette.text_muted
                                                    }
                                                    _ => palette.info,
                                                },
                                            );
                                        });

                                        // Concise single-line summary
                                        let mut summary = Vec::new();
                                        if !eng.required_by.is_empty() {
                                            summary.push(format!(
                                                "Used by {}",
                                                eng.required_by.join(", ")
                                            ));
                                        }
                                        if let Some(sz) = eng.size_bytes
                                            && sz > 0
                                        {
                                            summary.push(format_bytes(sz));
                                        }
                                        if let Some(ref prev) = eng.previous_version {
                                            summary.push(format!("Rollback v{prev}"));
                                        }
                                        if !summary.is_empty() {
                                            ui.add_space(3.0);
                                            ui.label(
                                                RichText::new(summary.join("  ·  "))
                                                    .size(11.5)
                                                    .color(palette.text_secondary),
                                            );
                                        }

                                        // Only surface paired-binary check when something is wrong.
                                        if !eng.secondary_binaries_ok
                                            && let Some(ref sec_st) = eng.secondary_status
                                        {
                                            ui.label(
                                                RichText::new(sec_st)
                                                    .size(11.0)
                                                    .color(palette.warning),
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
                                            ui.add_space(6.0);
                                            ui.horizontal(|ui| {
                                                Icon::new(IconName::LoaderCircle)
                                                    .size(14.0)
                                                    .color(palette.accent)
                                                    .paint_spinning(ui);
                                                let label_text = match eng.op_progress {
                                                    Some(p) if p > 0.0 => format!(
                                                        "{} ({}%)",
                                                        op.label(),
                                                        (p * 100.0).round().clamp(0.0, 100.0)
                                                            as u32
                                                    ),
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

                                        ui.add_space(8.0);
                                        ui.add_enabled_ui(!busy, |ui| {
                                            ui.horizontal_wrapped(|ui| {
                                                let install_lbl = if !eng.installed {
                                                    "Install"
                                                } else if eng.update_available {
                                                    "Update"
                                                } else if eng.install_source
                                                    != ComponentInstallSource::MdmManaged
                                                {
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
                                                        action = SettingsPageAction::InstallOrUpdateComponent(
                                                            eng.kind,
                                                        );
                                                    }
                                                } else if secondary_icon_button(
                                                    ui,
                                                    palette,
                                                    IconName::Download,
                                                    install_lbl,
                                                )
                                                .clicked()
                                                {
                                                    action = SettingsPageAction::InstallOrUpdateComponent(
                                                        eng.kind,
                                                    );
                                                }

                                                if (eng.installed
                                                    || eng.lifecycle
                                                        == ComponentLifecycleState::Corrupted)
                                                    && secondary_icon_button(
                                                        ui,
                                                        palette,
                                                        IconName::RefreshCw,
                                                        "Repair",
                                                    )
                                                    .clicked()
                                                {
                                                    action =
                                                        SettingsPageAction::RepairComponent(
                                                            eng.kind,
                                                        );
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
                                                    action =
                                                        SettingsPageAction::RollbackComponent(
                                                            eng.kind,
                                                        );
                                                }

                                                let can_uninstall = matches!(
                                                    eng.install_source,
                                                    ComponentInstallSource::MdmManaged
                                                        | ComponentInstallSource::LegacyManaged
                                                ) || eng.lifecycle
                                                    == ComponentLifecycleState::Corrupted;
                                                if can_uninstall
                                                    && secondary_icon_button(
                                                        ui,
                                                        palette,
                                                        IconName::Trash2,
                                                        "Uninstall",
                                                    )
                                                    .clicked()
                                                {
                                                    action =
                                                        SettingsPageAction::UninstallComponent(
                                                            eng.kind,
                                                        );
                                                }

                                                if secondary_icon_button(
                                                    ui,
                                                    palette,
                                                    IconName::FolderOpen,
                                                    "Custom .exe",
                                                )
                                                .clicked()
                                                    && let Some(p) = rfd::FileDialog::new()
                                                        .add_filter("Executable", &["exe"])
                                                        .pick_file()
                                                {
                                                    set_engine_override(&mut s.engines, eng.kind, Some(p));
                                                    state.dirty = true;
                                                }

                                                if has_engine_override(&s.engines, eng.kind)
                                                    && secondary_icon_button(
                                                        ui,
                                                        palette,
                                                        IconName::X,
                                                        "Clear Override",
                                                    )
                                                    .clicked()
                                                {
                                                    set_engine_override(&mut s.engines, eng.kind, None);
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
                        "Security & Engine Tuning",
                        "Low-level options intended for power users",
                        |ui| {
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Verify TLS certificates",
                                "Keep enabled for security; disable only for trusted self-signed servers",
                                &mut s.downloads.verify_tls,
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Allow FTP links",
                                "Native pure-Rust passive FTP (PASV/EPSV, SIZE, MDTM, REST resume)",
                                &mut s.advanced.ftp_enabled,
                            );
                            setting_row(
                                ui,
                                palette,
                                "HTTP protocol mode",
                                Some("HTTP/1.1 gives separate TCP congestion windows per segment"),
                                |ui| {
                                    egui::ComboBox::from_id_salt("http_version_mode")
                                        .selected_text(s.downloads.http_version.label())
                                        .show_ui(ui, |ui| {
                                            for mode in [
                                                mdm_models::HttpVersionMode::Http1PerWorker,
                                                mdm_models::HttpVersionMode::AutoHttp2,
                                            ] {
                                                if ui
                                                    .selectable_value(
                                                        &mut s.downloads.http_version,
                                                        mode,
                                                        mode.label(),
                                                    )
                                                    .changed()
                                                {
                                                    state.dirty = true;
                                                }
                                            }
                                        });
                                },
                            );
                            setting_row(
                                ui,
                                palette,
                                "Max connections per host",
                                Some("0 = unlimited (adaptive HostLimits still protects against 429/503)"),
                                |ui| {
                                    state.dirty |= ui
                                        .add(
                                            egui::DragValue::new(
                                                &mut s.downloads.max_connections_per_host,
                                            )
                                            .range(0..=32),
                                        )
                                        .changed();
                                },
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Windows Mark of the Web",
                                "Write Zone.Identifier ADS so SmartScreen protects downloaded files",
                                &mut s.downloads.mark_of_the_web,
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Preserve server timestamp",
                                "Apply HTTP Last-Modified / FTP MDTM date to completed files",
                                &mut s.downloads.use_server_timestamp,
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Auto-open finished files (safe types)",
                                "Executables, scripts, installers & disk images are always blocked",
                                &mut s.downloads.open_when_finished,
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Completion sound",
                                "Play a subtle system chime when a download completes",
                                &mut s.sounds.on_complete,
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Post-download antivirus scan",
                                "Automatically scan finished files (Windows Defender / ClamAV / Custom)",
                                &mut s.antivirus.enabled,
                            );
                            if s.antivirus.enabled {
                                setting_row(ui, palette, "Scanner", None, |ui| {
                                    egui::ComboBox::from_id_salt("av_scanner_kind")
                                        .selected_text(s.antivirus.kind.label())
                                        .show_ui(ui, |ui| {
                                            for kind in [
                                                mdm_models::AntivirusKind::Auto,
                                                mdm_models::AntivirusKind::Defender,
                                                mdm_models::AntivirusKind::ClamAv,
                                                mdm_models::AntivirusKind::Custom,
                                            ] {
                                                if ui
                                                    .selectable_value(
                                                        &mut s.antivirus.kind,
                                                        kind,
                                                        kind.label(),
                                                    )
                                                    .changed()
                                                {
                                                    state.dirty = true;
                                                }
                                            }
                                        });
                                });
                            }
                            ui.add_space(6.0);
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Enable local IPC API (127.0.0.1)",
                                "Allows CLI scripts (`mdm add|list|...`) via 256-bit Bearer token",
                                &mut s.automation.ipc_enabled,
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Enable AI Agent MCP Server",
                                "Allows AI agents via `mdm --mcp` (13 stdio JSON-RPC tools)",
                                &mut s.automation.mcp_enabled,
                            );
                            if s.automation.ipc_enabled || s.automation.mcp_enabled {
                                let ipc_info = mdm_core::ipc::read_ipc_info(&s.advanced.data_dir);
                                setting_row(
                                    ui,
                                    palette,
                                    "Browser Extension / IPC Endpoint",
                                    Some("Paste Port & Token into mdm-browser-extension Options"),
                                    |ui| {
                                        if let Some(info) = ipc_info {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(format!("127.0.0.1:{}", info.port))
                                                        .monospace()
                                                        .size(11.5)
                                                        .color(palette.accent),
                                                );
                                                if secondary_icon_button(
                                                    ui,
                                                    palette,
                                                    IconName::Copy,
                                                    "Copy Port",
                                                )
                                                .clicked()
                                                {
                                                    ui.ctx().copy_text(info.port.to_string());
                                                }
                                                if secondary_icon_button(
                                                    ui,
                                                    palette,
                                                    IconName::Copy,
                                                    "Copy Token",
                                                )
                                                .clicked()
                                                {
                                                    ui.ctx().copy_text(info.token);
                                                }
                                            });
                                        } else {
                                            ui.label(
                                                RichText::new("Restart MDM to activate IPC endpoint")
                                                    .size(11.0)
                                                    .color(palette.text_muted),
                                            );
                                        }
                                    },
                                );
                            }
                            setting_row(
                                ui,
                                palette,
                                "Hugging Face endpoint",
                                Some("Optional mirror URL (e.g. https://hf-mirror.com)"),
                                |ui| {
                                    state.dirty |= ui
                                        .add(
                                            egui::TextEdit::singleline(
                                                &mut s.hugging_face.endpoint,
                                            )
                                            .desired_width(240.0)
                                            .hint_text("https://huggingface.co"),
                                        )
                                        .changed();
                                },
                            );
                            state.dirty |= toggle_row(
                                ui,
                                palette,
                                "Use .mdm-partial temp extension",
                                "Rename to the final filename only after transfer & checksum succeed",
                                &mut s.downloads.use_mdm_partial_extension,
                            );
                            setting_row(
                                ui,
                                palette,
                                "Max global connections",
                                Some("Hard ceiling across all active HTTP tasks (1–128)"),
                                |ui| {
                                    state.dirty |= ui
                                        .add(
                                            egui::DragValue::new(
                                                &mut s.downloads.max_concurrent_connections,
                                            )
                                            .range(1..=128),
                                        )
                                        .changed();
                                },
                            );
                            setting_row(
                                ui,
                                palette,
                                "Filename template",
                                Some("Tokens: {filename}, {ext}"),
                                |ui| {
                                    state.dirty |= ui
                                        .add(
                                            egui::TextEdit::singleline(
                                                &mut s.downloads.filename_template,
                                            )
                                            .desired_width(220.0)
                                            .hint_text("{filename}.{ext}"),
                                        )
                                        .changed();
                                },
                            );
                            setting_row(ui, palette, "HTTP timeouts", None, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("Connect (s)")
                                            .size(11.5)
                                            .color(palette.text_muted),
                                    );
                                    state.dirty |= ui
                                        .add(
                                            egui::DragValue::new(
                                                &mut s.network.connect_timeout_secs,
                                            )
                                            .range(5..=120),
                                        )
                                        .changed();
                                    ui.add_space(10.0);
                                    ui.label(
                                        RichText::new("Read (s)")
                                            .size(11.5)
                                            .color(palette.text_muted),
                                    );
                                    state.dirty |= ui
                                        .add(
                                            egui::DragValue::new(&mut s.network.read_timeout_secs)
                                                .range(10..=300),
                                        )
                                        .changed();
                                });
                            });
                            setting_row(ui, palette, "Default User-Agent", None, |ui| {
                                state.dirty |= ui
                                    .add(
                                        egui::TextEdit::singleline(&mut s.network.user_agent)
                                            .desired_width(260.0),
                                    )
                                    .changed();
                            });
                            setting_row(
                                ui,
                                palette,
                                "Extra yt-dlp flags",
                                Some("Optional CLI args for website downloads"),
                                |ui| {
                                    state.dirty |= ui
                                        .add(
                                            egui::TextEdit::singleline(
                                                &mut s.video.extra_ytdlp_args,
                                            )
                                            .desired_width(260.0)
                                            .hint_text("--sponsorblock-remove sponsor"),
                                        )
                                        .changed();
                                },
                            );
                            setting_row(
                                ui,
                                palette,
                                "Local aria2 RPC port",
                                Some("Bound strictly to 127.0.0.1"),
                                |ui| {
                                    state.dirty |= ui
                                        .add(
                                            egui::DragValue::new(&mut s.torrent.rpc_port)
                                                .range(1024..=65535),
                                        )
                                        .changed();
                                },
                            );
                            setting_row(
                                ui,
                                palette,
                                "Auto-exit countdown (s)",
                                Some("Delay before scheduled exit completes"),
                                |ui| {
                                    state.dirty |= ui
                                        .add(
                                            egui::DragValue::new(
                                                &mut s.advanced.shutdown_delay_secs,
                                            )
                                            .range(3..=120),
                                        )
                                        .changed();
                                },
                            );
                        },
                    );

                    ui.add_space(10.0);

                    settings_group_card(
                        ui,
                        palette,
                        IconName::Save,
                        "Data, Backups & Reset",
                        "Back up or restore your database and settings",
                        |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "Data directory: {}",
                                    s.advanced.data_dir.display()
                                ))
                                .size(11.5)
                                .color(palette.text_secondary),
                            );
                            ui.add_space(8.0);
                            ui.horizontal_wrapped(|ui| {
                                if secondary_icon_button(
                                    ui,
                                    palette,
                                    IconName::ExternalLink,
                                    "Open Folder",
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
                                    "Backup DB...",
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
                                    "Restore DB...",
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
                                    "Export JSON...",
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
                            });

                            ui.add_space(10.0);
                            ui.separator();
                            ui.add_space(8.0);
                            ui.horizontal_wrapped(|ui| {
                                if state.confirm_reset {
                                    ui.label(
                                        RichText::new("Reset all preferences to defaults?")
                                            .size(12.0)
                                            .color(palette.danger),
                                    );
                                    if danger_icon_button(
                                        ui,
                                        palette,
                                        IconName::Trash2,
                                        "Confirm Reset",
                                    )
                                    .clicked()
                                    {
                                        state.confirm_reset = false;
                                        reset_requested = true;
                                        action = SettingsPageAction::ResetDefaults;
                                    }
                                    if secondary_icon_button(ui, palette, IconName::X, "Cancel")
                                        .clicked()
                                    {
                                        state.confirm_reset = false;
                                    }
                                } else if danger_icon_button(
                                    ui,
                                    palette,
                                    IconName::Trash2,
                                    "Reset All Settings",
                                )
                                .clicked()
                                {
                                    state.confirm_reset = true;
                                }
                            });
                        },
                    );

                    ui.add_space(10.0);

                    settings_group_card(
                        ui,
                        palette,
                        IconName::FileText,
                        "Diagnostics Log",
                        "Redacted runtime events (tokens and passwords are hidden automatically)",
                        |ui| {
                            setting_row(ui, palette, "Log verbosity", None, |ui| {
                                egui::ComboBox::from_id_salt("set_log_level")
                                    .selected_text(&s.advanced.log_level)
                                    .show_ui(ui, |ui| {
                                        for lvl in ["trace", "debug", "info", "warn", "error"] {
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
                            ui.add_space(4.0);
                            Frame::new()
                                .fill(palette.bg_input)
                                .stroke(Stroke::new(1.0, palette.border))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::same(8))
                                .show(ui, |ui| {
                                    egui::ScrollArea::vertical()
                                        .id_salt("settings_diag_log_scroll")
                                        .max_height(190.0)
                                        .show(ui, |ui| {
                                            if recent_logs.is_empty() {
                                                ui.label(
                                                    RichText::new(
                                                        "No diagnostic entries recorded yet.",
                                                    )
                                                    .size(11.5)
                                                    .color(palette.text_muted),
                                                );
                                            } else {
                                                for line in recent_logs.iter().rev().take(80).rev()
                                                {
                                                    ui.label(
                                                        RichText::new(line)
                                                            .monospace()
                                                            .size(11.0)
                                                            .color(palette.text_muted),
                                                    );
                                                }
                                            }
                                        });
                                });
                        },
                    );
                }

                SettingsSection::About => {
                    let current_ver = env!("CARGO_PKG_VERSION");
                    let is_installed = is_likely_installed_copy();

                    // Card 1: App identity + Buy Me a Coffee + GitHub links
                    settings_group_card(
                        ui,
                        palette,
                        IconName::Info,
                        "Mask Download Manager",
                        "Fast, native Windows desktop download manager built with Rust, egui, Tokio & SQLite",
                        |ui| {
                            ui.horizontal(|ui| {
                                if let Some(tex) = brand_tex {
                                    ui.add(
                                        egui::Image::new((tex.id(), vec2(48.0, 48.0)))
                                            .corner_radius(CornerRadius::same(10)),
                                    );
                                } else {
                                    Icon::new(IconName::Download)
                                        .size(40.0)
                                        .color(palette.accent)
                                        .paint(ui);
                                }
                                ui.add_space(8.0);
                                ui.vertical(|ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(
                                            RichText::new("Mask Download Manager")
                                                .size(16.0)
                                                .strong()
                                                .color(palette.text_primary),
                                        );
                                        status_badge(
                                            ui,
                                            &format!("v{current_ver}"),
                                            palette.accent,
                                        );
                                        let arch_label = if cfg!(target_arch = "aarch64") {
                                            "ARM64"
                                        } else if cfg!(target_arch = "x86_64") {
                                            "x64"
                                        } else {
                                            std::env::consts::ARCH
                                        };
                                        let platform_badge = if is_installed {
                                            format!("Windows {arch_label} · Installed")
                                        } else {
                                            format!("Windows {arch_label} · Portable")
                                        };
                                        status_badge(ui, &platform_badge, palette.info);
                                    });
                                    ui.label(
                                        RichText::new(
                                            "Open-source downloads for HTTP/HTTPS/FTP, online video & audio, and BitTorrent.",
                                        )
                                        .size(12.0)
                                        .color(palette.text_secondary),
                                    );
                                });
                            });

                            ui.add_space(12.0);
                            ui.horizontal_wrapped(|ui| {
                                if support_coffee_button(ui, "Buy Me a Coffee").clicked() {
                                    action =
                                        SettingsPageAction::OpenUrl(BUY_ME_A_COFFEE_URL.into());
                                }
                                if secondary_icon_button(
                                    ui,
                                    palette,
                                    IconName::ExternalLink,
                                    "GitHub",
                                )
                                .clicked()
                                {
                                    action = SettingsPageAction::OpenUrl(REPO_URL.into());
                                }
                                if secondary_icon_button(
                                    ui,
                                    palette,
                                    IconName::History,
                                    "Releases",
                                )
                                .clicked()
                                {
                                    action = SettingsPageAction::OpenUrl(RELEASES_URL.into());
                                }
                                if secondary_icon_button(
                                    ui,
                                    palette,
                                    IconName::TriangleAlert,
                                    "Report Issue",
                                )
                                .clicked()
                                {
                                    action = SettingsPageAction::OpenUrl(ISSUES_URL.into());
                                }
                            });
                        },
                    );

                    ui.add_space(10.0);

                    // Card 2: Software Updates (GitHub Releases)
                    settings_group_card(
                        ui,
                        palette,
                        IconName::RefreshCw,
                        "Software Updates",
                        "Check GitHub Releases for the latest version and update directly",
                        |ui| {
                            let upd = &state.app_update;
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(format!("Current version: v{current_ver}"))
                                        .size(12.5)
                                        .strong()
                                        .color(palette.text_primary),
                                );
                                if let Some(ref info) = upd.info {
                                    if info.update_available {
                                        status_badge(
                                            ui,
                                            &format!("Update available: v{}", info.latest_version),
                                            palette.warning,
                                        );
                                    } else {
                                        status_badge(ui, "Up to date", palette.success);
                                    }
                                }
                            });

                            ui.add_space(8.0);
                            let busy = upd.checking || upd.downloading;
                            ui.horizontal_wrapped(|ui| {
                                if upd.checking {
                                    Icon::new(IconName::LoaderCircle)
                                        .size(15.0)
                                        .color(palette.accent)
                                        .paint_spinning(ui);
                                    ui.label(
                                        RichText::new("Checking GitHub Releases...")
                                            .size(12.0)
                                            .color(palette.accent),
                                    );
                                } else if ui
                                    .add_enabled_ui(!busy, |ui| {
                                        if upd.info.as_ref().is_some_and(|i| i.update_available) {
                                            secondary_icon_button(
                                                ui,
                                                palette,
                                                IconName::RefreshCw,
                                                "Check Again",
                                            )
                                        } else {
                                            primary_icon_button(
                                                ui,
                                                palette,
                                                IconName::RefreshCw,
                                                "Check for Updates",
                                            )
                                        }
                                    })
                                    .inner
                                    .clicked()
                                {
                                    action = SettingsPageAction::CheckAppUpdate;
                                }
                            });

                            if let Some(ref err) = upd.error {
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(err).size(11.5).color(palette.danger),
                                );
                            }

                            if let Some(ref info) = upd.info
                                && info.update_available
                            {
                                ui.add_space(10.0);
                                ui.separator();
                                ui.add_space(8.0);

                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "New version {} is ready to download",
                                            info.tag_name
                                        ))
                                        .size(13.0)
                                        .strong()
                                        .color(palette.text_primary),
                                    );
                                    if let Some(ref pub_at) = info.published_at
                                        && let Some(date) = pub_at.get(..10)
                                    {
                                        ui.label(
                                            RichText::new(format!("Released {date}"))
                                                .size(11.5)
                                                .color(palette.text_muted),
                                        );
                                    }
                                });

                                if !info.release_notes.is_empty() {
                                    ui.add_space(6.0);
                                    Frame::new()
                                        .fill(palette.bg_input)
                                        .stroke(Stroke::new(1.0, palette.border))
                                        .corner_radius(CornerRadius::same(8))
                                        .inner_margin(Margin::same(10))
                                        .show(ui, |ui| {
                                            egui::ScrollArea::vertical()
                                                .id_salt("about_release_notes_scroll")
                                                .max_height(150.0)
                                                .show(ui, |ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(&info.release_notes)
                                                                .size(11.5)
                                                                .color(palette.text_secondary),
                                                        )
                                                        .wrap(),
                                                    );
                                                });
                                        });
                                }

                                ui.add_space(8.0);

                                if upd.downloading {
                                    ui.horizontal(|ui| {
                                        Icon::new(IconName::LoaderCircle)
                                            .size(14.0)
                                            .color(palette.accent)
                                            .paint_spinning(ui);
                                        ui.label(
                                            RichText::new(&upd.download_status)
                                                .size(12.0)
                                                .color(palette.accent),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if icon_action_button(
                                                    ui,
                                                    palette,
                                                    IconName::X,
                                                    "Cancel update download",
                                                    palette.danger,
                                                )
                                                .clicked()
                                                {
                                                    action = SettingsPageAction::CancelAppUpdate;
                                                }
                                            },
                                        );
                                    });
                                    animated_progress_bar(
                                        ui,
                                        palette,
                                        upd.download_progress,
                                        true,
                                        palette.accent,
                                        5.0,
                                    );
                                } else if let Some(ref dl_path) = upd.downloaded_path {
                                    ui.horizontal_wrapped(|ui| {
                                        Icon::new(IconName::CircleCheck)
                                            .size(16.0)
                                            .color(palette.success)
                                            .paint(ui);
                                        ui.label(
                                            RichText::new(format!(
                                                "Downloaded {}",
                                                dl_path
                                                    .file_name()
                                                    .map(|n| n.to_string_lossy().to_string())
                                                    .unwrap_or_default()
                                            ))
                                            .size(12.0)
                                            .color(palette.success),
                                        );
                                    });
                                    ui.add_space(6.0);
                                    ui.horizontal_wrapped(|ui| {
                                        let lbl = if upd.downloaded_is_installer {
                                            "Install & Restart"
                                        } else {
                                            "Show in Folder"
                                        };
                                        let ic = if upd.downloaded_is_installer {
                                            IconName::Download
                                        } else {
                                            IconName::FolderOpen
                                        };
                                        if primary_icon_button(ui, palette, ic, lbl).clicked() {
                                            action = SettingsPageAction::LaunchAppUpdate {
                                                path: dl_path.clone(),
                                                is_installer: upd.downloaded_is_installer,
                                            };
                                        }
                                        if secondary_icon_button(
                                            ui,
                                            palette,
                                            IconName::ExternalLink,
                                            "View on GitHub",
                                        )
                                        .clicked()
                                        {
                                            action = SettingsPageAction::OpenUrl(
                                                info.release_url.clone(),
                                            );
                                        }
                                    });
                                } else {
                                    ui.horizontal_wrapped(|ui| {
                                        if let Some(ref inst) = info.installer_asset {
                                            let sz = if inst.size_bytes > 0 {
                                                format!(" ({})", format_bytes(inst.size_bytes))
                                            } else {
                                                String::new()
                                            };
                                            let label = format!("Download Installer{sz}");
                                            let clicked = if is_installed
                                                || info.portable_asset.is_none()
                                            {
                                                primary_icon_button(
                                                    ui,
                                                    palette,
                                                    IconName::Download,
                                                    &label,
                                                )
                                                .clicked()
                                            } else {
                                                secondary_icon_button(
                                                    ui,
                                                    palette,
                                                    IconName::Download,
                                                    &label,
                                                )
                                                .clicked()
                                            };
                                            if clicked {
                                                action = SettingsPageAction::DownloadAppUpdate {
                                                    asset: inst.clone(),
                                                    is_installer: true,
                                                };
                                            }
                                        }
                                        if let Some(ref port) = info.portable_asset {
                                            let sz = if port.size_bytes > 0 {
                                                format!(" ({})", format_bytes(port.size_bytes))
                                            } else {
                                                String::new()
                                            };
                                            let label = format!("Download Portable{sz}");
                                            let clicked = !is_installed
                                                && info.installer_asset.is_some();
                                            let resp = if clicked {
                                                primary_icon_button(
                                                    ui,
                                                    palette,
                                                    IconName::Download,
                                                    &label,
                                                )
                                            } else {
                                                secondary_icon_button(
                                                    ui,
                                                    palette,
                                                    IconName::Download,
                                                    &label,
                                                )
                                            };
                                            if resp.clicked() {
                                                action = SettingsPageAction::DownloadAppUpdate {
                                                    asset: port.clone(),
                                                    is_installer: false,
                                                };
                                            }
                                        }
                                        if secondary_icon_button(
                                            ui,
                                            palette,
                                            IconName::ExternalLink,
                                            "View on GitHub",
                                        )
                                        .clicked()
                                        {
                                            action = SettingsPageAction::OpenUrl(
                                                info.release_url.clone(),
                                            );
                                        }
                                    });
                                }
                            }
                        },
                    );

                    ui.add_space(10.0);

                    // Card 3: License & Open-Source Credits
                    settings_group_card(
                        ui,
                        palette,
                        IconName::FileText,
                        "License & Open-Source Credits",
                        "Released under the MIT License · © 2026 Mask Download Manager Contributors",
                        |ui| {
                            let credits = [
                                ("yt-dlp", "The Unlicense — Online video & audio extraction"),
                                ("FFmpeg & FFprobe", "GPLv3 — Media muxing & conversion"),
                                ("aria2", "GPLv2+ — BitTorrent & magnet engine"),
                                ("Deno", "MIT — JavaScript runtime for yt-dlp"),
                                ("egui / eframe", "MIT / Apache-2.0 — Native Rust GUI"),
                                ("Tokio / reqwest / rusqlite", "MIT / Apache-2.0 — Async, HTTP & SQLite"),
                            ];
                            egui::Grid::new("about_credits_grid")
                                .num_columns(2)
                                .spacing([18.0, 6.0])
                                .show(ui, |ui| {
                                    for (name, desc) in credits {
                                        ui.label(
                                            RichText::new(name)
                                                .size(12.0)
                                                .strong()
                                                .color(palette.text_primary),
                                        );
                                        ui.label(
                                            RichText::new(desc)
                                                .size(11.5)
                                                .color(palette.text_secondary),
                                        );
                                        ui.end_row();
                                    }
                                });
                        },
                    );
                }
            }
            ui.add_space(16.0);
        });

    if reset_requested {
        state.draft = None;
    }

    action
}

fn has_engine_override(engines: &mdm_models::EngineSettings, kind: ManagedEngineKind) -> bool {
    match kind {
        ManagedEngineKind::YtDlp => engines.ytdlp_path.is_some(),
        ManagedEngineKind::Aria2 => engines.aria2_path.is_some(),
        ManagedEngineKind::Ffmpeg => engines.ffmpeg_path.is_some(),
        ManagedEngineKind::Deno => engines.deno_path.is_some(),
    }
}

fn set_engine_override(
    engines: &mut mdm_models::EngineSettings,
    kind: ManagedEngineKind,
    path: Option<PathBuf>,
) {
    match kind {
        ManagedEngineKind::YtDlp => engines.ytdlp_path = path,
        ManagedEngineKind::Aria2 => engines.aria2_path = path,
        ManagedEngineKind::Ffmpeg => engines.ffmpeg_path = path,
        ManagedEngineKind::Deno => engines.deno_path = path,
    }
}

fn rail_group_label(ui: &mut Ui, palette: &MdmPalette, text: &str) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add_space(10.0);
        ui.label(
            RichText::new(text)
                .size(10.5)
                .strong()
                .color(palette.text_muted),
        );
    });
    ui.add_space(4.0);
}

fn rail_item(
    ui: &mut Ui,
    palette: &MdmPalette,
    sec: SettingsSection,
    selected: bool,
    badge_text: Option<&str>,
    compact: bool,
) -> bool {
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
    if compact {
        let w = ui.available_width().max(28.0);
        let (rect, resp) = ui.allocate_exact_size(vec2(w, 30.0), egui::Sense::click());
        let bg = if selected {
            palette.accent_soft
        } else if resp.hovered() {
            palette.bg_card_hover
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, CornerRadius::same(6), bg);
        if selected {
            let bar = egui::Rect::from_min_max(
                egui::pos2(rect.left() + 1.0, rect.top() + 5.0),
                egui::pos2(rect.left() + 3.5, rect.bottom() - 5.0),
            );
            ui.painter()
                .rect_filled(bar, CornerRadius::same(2), palette.accent);
        }
        Icon::new(sec.icon())
            .size(16.0)
            .color(if selected {
                palette.accent
            } else if resp.hovered() {
                palette.text_primary
            } else {
                fg
            })
            .paint_in(ui, rect);
        if badge_text.is_some() {
            let dot_center = egui::pos2(rect.right() - 6.0, rect.top() + 6.0);
            ui.painter().circle_filled(dot_center, 3.0, palette.warning);
        }
        ui.add_space(2.0);
        return resp
            .on_hover_text(sec.label())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked();
    }

    let resp = Frame::new()
        .fill(fill)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                Icon::new(sec.icon()).size(15.0).color(fg).paint(ui);
                ui.add_space(4.0);
                ui.label(RichText::new(sec.label()).size(12.5).color(fg));
                if let Some(txt) = badge_text {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        status_badge(ui, txt, palette.warning);
                    });
                }
            });
        })
        .response
        .interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    ui.add_space(2.0);
    resp.clicked()
}

fn support_coffee_button(ui: &mut Ui, label: &str) -> egui::Response {
    let font_id = egui::FontId::proportional(12.0);
    let pre_galley =
        ui.painter()
            .layout_no_wrap(label.to_string(), font_id.clone(), Color32::PLACEHOLDER);
    let text_size = pre_galley.size();
    let desired_w = (text_size.x + 14.0 + 5.0 + 18.0).max(104.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(desired_w, 27.0), egui::Sense::click());
    let fill = if resp.is_pointer_button_down_on() {
        Color32::from_rgb(235, 198, 0)
    } else if resp.hovered() {
        Color32::from_rgb(255, 229, 70)
    } else {
        Color32::from_rgb(255, 221, 0)
    };
    let fg = Color32::from_rgb(30, 26, 16);
    ui.painter().rect(
        rect,
        CornerRadius::same(6),
        fill,
        Stroke::new(1.0, Color32::from_rgb(214, 180, 0)),
        egui::StrokeKind::Middle,
    );
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 16.0, rect.center().y),
        vec2(13.5, 13.5),
    );
    Icon::new(IconName::ExternalLink)
        .size(13.5)
        .color(fg)
        .paint_in(ui, icon_rect);
    let text_pos = egui::pos2(rect.left() + 28.0, rect.center().y - text_size.y * 0.5);
    ui.painter()
        .text(text_pos, egui::Align2::LEFT_TOP, label, font_id, fg);
    resp.on_hover_text("https://buymeacoffee.com/ggmask")
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn settings_group_card(
    ui: &mut Ui,
    palette: &MdmPalette,
    icon: IconName,
    title: &str,
    subtitle: &str,
    add_contents: impl FnOnce(&mut Ui),
) {
    let target_w = ui.available_width().max(240.0);
    Frame::new()
        .fill(palette.bg_card)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width((target_w - 26.0).max(200.0));
            ui.horizontal(|ui| {
                Icon::new(icon).size(15.5).color(palette.accent).paint(ui);
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(title)
                            .size(13.0)
                            .strong()
                            .color(palette.text_primary),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(subtitle).size(11.0).color(palette.text_muted),
                        )
                        .wrap(),
                    );
                });
            });
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);
            add_contents(ui);
        });
}

fn setting_row(
    ui: &mut Ui,
    palette: &MdmPalette,
    label: &str,
    hint: Option<&str>,
    control: impl FnOnce(&mut Ui),
) {
    let row_w = ui.available_width().max(220.0);
    let label_w = (row_w * 0.45).clamp(130.0, 320.0);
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
                    if let Some(h) = hint {
                        ui.add(
                            egui::Label::new(RichText::new(h).size(11.0).color(palette.text_muted))
                                .wrap(),
                        );
                    }
                },
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control);
        },
    );
    ui.add_space(6.0);
}

fn speed_limit_row(ui: &mut Ui, palette: &MdmPalette, label: &str, kb_input: &mut String) -> bool {
    let mut changed = false;
    let parsed_kb = kb_input.trim().parse::<u64>().unwrap_or(0);
    let preview = if parsed_kb == 0 {
        "Unlimited".to_string()
    } else if parsed_kb >= 1024 {
        format!("= {:.1} MB/s", parsed_kb as f64 / 1024.0)
    } else {
        format!("= {parsed_kb} KB/s")
    };
    setting_row(
        ui,
        palette,
        label,
        Some("KB/s — enter 0 for unlimited"),
        |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(preview).size(11.5).color(palette.text_muted));
                if ui
                    .add(
                        egui::TextEdit::singleline(kb_input)
                            .desired_width(96.0)
                            .hint_text("0"),
                    )
                    .changed()
                {
                    changed = true;
                }
            });
        },
    );
    changed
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
    let label_w = (row_w * 0.34).clamp(100.0, 220.0);
    let input_w = (row_w * 0.44).clamp(140.0, 270.0);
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
    ui.add_space(6.0);
    changed
}

use std::path::PathBuf;

use egui::{RichText, Ui};
use mdm_core::ManagerSnapshot;
use mdm_core::grabber::{GrabScope, GrabbedItem, GrabberConfig};
use mdm_core::huggingface::HfFileEntry;
use mdm_core::zip_peek::RemoteZipEntry;
use mdm_models::DownloadStatistics;

use crate::components::{
    danger_icon_button, format_bytes, primary_icon_button, secondary_icon_button, section_card,
    status_badge,
};
use crate::icons::IconName;
use crate::theme::MdmPalette;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolsTab {
    Batch,
    Grabber,
    HuggingFace,
    ZipPeek,
    Statistics,
    Trash,
}

impl ToolsTab {
    pub fn all() -> &'static [Self] {
        &[
            Self::Batch,
            Self::Grabber,
            Self::HuggingFace,
            Self::ZipPeek,
            Self::Statistics,
            Self::Trash,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Batch => "Batch URLs",
            Self::Grabber => "Site Grabber",
            Self::HuggingFace => "AI Models (HF)",
            Self::ZipPeek => "Remote ZIP Peek",
            Self::Statistics => "Statistics",
            Self::Trash => "Trash",
        }
    }
}

pub struct ToolsPageState {
    pub tab: ToolsTab,
    // Batch URL expander
    pub batch_input: String,
    pub batch_save_dir: String,
    pub batch_preview: Vec<String>,
    pub batch_error: Option<String>,
    // Site Grabber
    pub grab_url: String,
    pub grab_depth: u32,
    pub grab_max_pages: u32,
    pub grab_scope: GrabScope,
    pub grab_exts: String,
    pub grab_include_embedded: bool,
    pub grab_busy: bool,
    pub grab_results: Vec<GrabbedItem>,
    pub grab_error: Option<String>,
    // Hugging Face
    pub hf_input: String,
    pub hf_busy: bool,
    pub hf_repo_id: Option<String>,
    pub hf_files: Vec<HfFileEntry>,
    pub hf_error: Option<String>,
    // Remote ZIP Peek
    pub zip_url: String,
    pub zip_busy: bool,
    pub zip_entries: Vec<RemoteZipEntry>,
    pub zip_error: Option<String>,
    // Persistent stats cache
    pub stats: DownloadStatistics,
    pub stats_loaded: bool,
}

impl Default for ToolsPageState {
    fn default() -> Self {
        Self {
            tab: ToolsTab::Batch,
            batch_input: String::new(),
            batch_save_dir: String::new(),
            batch_preview: Vec::new(),
            batch_error: None,
            grab_url: String::new(),
            grab_depth: 2,
            grab_max_pages: 50,
            grab_scope: GrabScope::SameHost,
            grab_exts: "zip,7z,rar,tar,gz,pdf,mp4,mkv,mp3,png,jpg".into(),
            grab_include_embedded: true,
            grab_busy: false,
            grab_results: Vec::new(),
            grab_error: None,
            hf_input: String::new(),
            hf_busy: false,
            hf_repo_id: None,
            hf_files: Vec::new(),
            hf_error: None,
            zip_url: String::new(),
            zip_busy: false,
            zip_entries: Vec::new(),
            zip_error: None,
            stats: DownloadStatistics::default(),
            stats_loaded: false,
        }
    }
}

pub enum ToolsPageAction {
    None,
    QueueBatchUrls {
        urls: Vec<String>,
        save_dir: Option<PathBuf>,
    },
    StartGrab(GrabberConfig),
    FetchHfModel(String),
    InspectRemoteZip(String),
    ExtractRemoteZipEntry {
        url: String,
        entry: RemoteZipEntry,
    },
    RefreshStats,
    ClearStats,
    RestoreTask(String),
    EmptyTrash,
}

pub fn render_tools_page(
    ui: &mut Ui,
    palette: &MdmPalette,
    snap: &ManagerSnapshot,
    state: &mut ToolsPageState,
) -> ToolsPageAction {
    let mut action = ToolsPageAction::None;

    ui.horizontal_wrapped(|ui| {
        ui.vertical(|ui| {
            ui.label(
                RichText::new("Power Tools")
                    .size(18.5)
                    .strong()
                    .color(palette.text_primary),
            );
            ui.label(
                RichText::new(
                    "Batch URL patterns, SSRF-safe Site Grabber, Hugging Face models, Remote ZIP peek, Statistics & Trash",
                )
                .size(11.5)
                .color(palette.text_muted),
            );
        });
    });

    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        for &tab in ToolsTab::all() {
            let resp = ui.selectable_label(state.tab == tab, tab.label());
            if resp.clicked() {
                state.tab = tab;
                if tab == ToolsTab::Statistics && !state.stats_loaded {
                    action = ToolsPageAction::RefreshStats;
                }
            }
        }
    });
    ui.add_space(8.0);

    egui::ScrollArea::vertical().show(ui, |ui| match state.tab {
        ToolsTab::Batch => {
            render_batch_tab(ui, palette, state, &mut action);
        }
        ToolsTab::Grabber => {
            render_grabber_tab(ui, palette, state, &mut action);
        }
        ToolsTab::HuggingFace => {
            render_hf_tab(ui, palette, state, &mut action);
        }
        ToolsTab::ZipPeek => {
            render_zip_peek_tab(ui, palette, state, &mut action);
        }
        ToolsTab::Statistics => {
            render_stats_tab(ui, palette, state, &mut action);
        }
        ToolsTab::Trash => {
            render_trash_tab(ui, palette, snap, &mut action);
        }
    });

    action
}

fn render_batch_tab(
    ui: &mut Ui,
    palette: &MdmPalette,
    state: &mut ToolsPageState,
    action: &mut ToolsPageAction,
) {
    section_card(ui, palette, |ui| {
        ui.label(
            RichText::new("Batch URL Pattern Expander")
                .size(13.5)
                .strong(),
        );
        ui.label(
            RichText::new(
                "One URL or pattern per line. Supports [001-100], [0-20:2], [a-z], [A-Z], and # comments.",
            )
            .size(11.5)
            .color(palette.text_muted),
        );
        ui.add_space(6.0);
        ui.add(
            egui::TextEdit::multiline(&mut state.batch_input)
                .desired_rows(5)
                .desired_width(f32::INFINITY)
                .hint_text("https://example.com/archive-[001-010].zip"),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Save folder (optional):");
            ui.add(
                egui::TextEdit::singleline(&mut state.batch_save_dir)
                    .desired_width(260.0)
                    .hint_text("Default download folder"),
            );
            if secondary_icon_button(ui, palette, IconName::Search, "Preview").clicked() {
                match mdm_core::batch::parse_batch_input(&state.batch_input) {
                    Ok(urls) => {
                        state.batch_preview = urls;
                        state.batch_error = None;
                    }
                    Err(e) => {
                        state.batch_preview.clear();
                        state.batch_error = Some(e);
                    }
                }
            }
            if !state.batch_preview.is_empty()
                && primary_icon_button(
                    ui,
                    palette,
                    IconName::Plus,
                    &format!("Queue {} URLs", state.batch_preview.len()),
                )
                .clicked()
            {
                let save_dir = (!state.batch_save_dir.trim().is_empty())
                    .then(|| PathBuf::from(state.batch_save_dir.trim()));
                *action = ToolsPageAction::QueueBatchUrls {
                    urls: state.batch_preview.clone(),
                    save_dir,
                };
            }
        });
        if let Some(ref err) = state.batch_error {
            ui.label(RichText::new(err).color(palette.danger).size(11.5));
        }
        if !state.batch_preview.is_empty() {
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!(
                    "Preview ({} URLs, showing first 40):",
                    state.batch_preview.len()
                ))
                .size(11.5)
                .color(palette.text_muted),
            );
            for u in state.batch_preview.iter().take(40) {
                ui.label(RichText::new(u).monospace().size(11.0));
            }
        }
    });
}

fn render_grabber_tab(
    ui: &mut Ui,
    palette: &MdmPalette,
    state: &mut ToolsPageState,
    action: &mut ToolsPageAction,
) {
    section_card(ui, palette, |ui| {
        ui.label(
            RichText::new("Safe Site Grabber (SSRF-Protected)")
                .size(13.5)
                .strong(),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Start URL:");
            ui.add(
                egui::TextEdit::singleline(&mut state.grab_url)
                    .desired_width(360.0)
                    .hint_text("https://example.com/downloads/"),
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Depth:");
            ui.add(egui::DragValue::new(&mut state.grab_depth).range(0..=5));
            ui.label("Max pages:");
            ui.add(egui::DragValue::new(&mut state.grab_max_pages).range(1..=500));
            ui.label("Scope:");
            egui::ComboBox::from_id_salt("grab_scope")
                .selected_text(state.grab_scope.label())
                .show_ui(ui, |ui| {
                    for scope in [
                        GrabScope::SameHost,
                        GrabScope::SameDomain,
                        GrabScope::SubPath,
                        GrabScope::Any,
                    ] {
                        ui.selectable_value(&mut state.grab_scope, scope, scope.label());
                    }
                });
            ui.checkbox(&mut state.grab_include_embedded, "Include img/video/audio");
        });
        ui.horizontal(|ui| {
            ui.label("Extensions:");
            ui.add(egui::TextEdit::singleline(&mut state.grab_exts).desired_width(280.0));
            if ui
                .add_enabled_ui(
                    !state.grab_busy && !state.grab_url.trim().is_empty(),
                    |ui| {
                        primary_icon_button(
                            ui,
                            palette,
                            IconName::Search,
                            if state.grab_busy {
                                "Crawling..."
                            } else {
                                "Crawl Site"
                            },
                        )
                    },
                )
                .inner
                .clicked()
            {
                let extensions = state
                    .grab_exts
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                *action = ToolsPageAction::StartGrab(GrabberConfig {
                    start_url: state.grab_url.trim().to_string(),
                    max_depth: state.grab_depth,
                    max_pages: state.grab_max_pages,
                    scope: state.grab_scope,
                    extensions,
                    include_embedded: state.grab_include_embedded,
                    exclude_substrings: vec!["logout".into(), "signout".into()],
                    allow_local_targets: false,
                });
            }
        });
        if let Some(ref err) = state.grab_error {
            ui.label(RichText::new(err).color(palette.danger).size(11.5));
        }
        if !state.grab_results.is_empty() {
            ui.add_space(6.0);
            let selected_urls: Vec<String> = state
                .grab_results
                .iter()
                .filter(|r| r.selected)
                .map(|r| r.url.clone())
                .collect();
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("Found {} files:", state.grab_results.len())).strong(),
                );
                if secondary_icon_button(ui, palette, IconName::CircleCheck, "All").clicked() {
                    for r in &mut state.grab_results {
                        r.selected = true;
                    }
                }
                if secondary_icon_button(ui, palette, IconName::CircleX, "None").clicked() {
                    for r in &mut state.grab_results {
                        r.selected = false;
                    }
                }
                if !selected_urls.is_empty()
                    && primary_icon_button(
                        ui,
                        palette,
                        IconName::Download,
                        &format!("Download {} Selected", selected_urls.len()),
                    )
                    .clicked()
                {
                    *action = ToolsPageAction::QueueBatchUrls {
                        urls: selected_urls,
                        save_dir: None,
                    };
                }
            });
            for item in &mut state.grab_results {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut item.selected, &item.filename);
                    status_badge(ui, &item.extension, palette.info);
                });
            }
        }
    });
}

fn render_hf_tab(
    ui: &mut Ui,
    palette: &MdmPalette,
    state: &mut ToolsPageState,
    action: &mut ToolsPageAction,
) {
    section_card(ui, palette, |ui| {
        ui.label(
            RichText::new("Hugging Face Model Downloader")
                .size(13.5)
                .strong(),
        );
        ui.label(
            RichText::new("Enter a model ID (e.g. Qwen/Qwen3-8B) or full Hugging Face URL.")
                .size(11.5)
                .color(palette.text_muted),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut state.hf_input)
                    .desired_width(320.0)
                    .hint_text("Qwen/Qwen3-8B"),
            );
            if ui
                .add_enabled_ui(!state.hf_busy && !state.hf_input.trim().is_empty(), |ui| {
                    primary_icon_button(
                        ui,
                        palette,
                        IconName::Search,
                        if state.hf_busy {
                            "Loading..."
                        } else {
                            "Fetch Files"
                        },
                    )
                })
                .inner
                .clicked()
            {
                *action = ToolsPageAction::FetchHfModel(state.hf_input.trim().to_string());
            }
        });
        if let Some(ref err) = state.hf_error {
            ui.label(RichText::new(err).color(palette.danger).size(11.5));
        }
        if !state.hf_files.is_empty() {
            ui.add_space(6.0);
            let selected_urls: Vec<String> = state
                .hf_files
                .iter()
                .filter(|f| f.selected)
                .map(|f| f.download_url.clone())
                .collect();
            ui.horizontal(|ui| {
                if let Some(ref rid) = state.hf_repo_id {
                    ui.label(
                        RichText::new(format!("{rid} ({} files)", state.hf_files.len())).strong(),
                    );
                }
                if !selected_urls.is_empty()
                    && primary_icon_button(
                        ui,
                        palette,
                        IconName::Download,
                        &format!("Queue {} Files", selected_urls.len()),
                    )
                    .clicked()
                {
                    *action = ToolsPageAction::QueueBatchUrls {
                        urls: selected_urls,
                        save_dir: None,
                    };
                }
            });
            for f in &mut state.hf_files {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut f.selected, &f.rfilename);
                    if let Some(sz) = f.size {
                        status_badge(ui, &format_bytes(sz), palette.accent);
                    }
                    if f.sha256.is_some() {
                        status_badge(ui, "SHA-256", palette.success);
                    }
                });
            }
        }
    });
}

fn render_zip_peek_tab(
    ui: &mut Ui,
    palette: &MdmPalette,
    state: &mut ToolsPageState,
    action: &mut ToolsPageAction,
) {
    section_card(ui, palette, |ui| {
        ui.label(
            RichText::new("Remote ZIP Peek & Single-File Extract")
                .size(13.5)
                .strong(),
        );
        ui.label(
            RichText::new(
                "Reads the ZIP central directory via HTTP Range requests — extract individual files without downloading the full archive.",
            )
            .size(11.5)
            .color(palette.text_muted),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut state.zip_url)
                    .desired_width(380.0)
                    .hint_text("https://example.com/large-archive.zip"),
            );
            if ui
                .add_enabled_ui(!state.zip_busy && !state.zip_url.trim().is_empty(), |ui| {
                    primary_icon_button(
                        ui,
                        palette,
                        IconName::Search,
                        if state.zip_busy {
                            "Inspecting..."
                        } else {
                            "Inspect ZIP"
                        },
                    )
                })
                .inner
                .clicked()
            {
                *action = ToolsPageAction::InspectRemoteZip(state.zip_url.trim().to_string());
            }
        });
        if let Some(ref err) = state.zip_error {
            ui.label(RichText::new(err).color(palette.danger).size(11.5));
        }
        if !state.zip_entries.is_empty() {
            ui.add_space(6.0);
            for entry in &state.zip_entries {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&entry.name).monospace().size(11.5));
                    status_badge(ui, &format_bytes(entry.uncompressed_size), palette.accent);
                    if entry.can_extract()
                        && secondary_icon_button(ui, palette, IconName::Download, "Extract")
                            .clicked()
                    {
                        *action = ToolsPageAction::ExtractRemoteZipEntry {
                            url: state.zip_url.trim().to_string(),
                            entry: entry.clone(),
                        };
                    }
                });
            }
        }
    });
}

fn render_stats_tab(
    ui: &mut Ui,
    palette: &MdmPalette,
    state: &ToolsPageState,
    action: &mut ToolsPageAction,
) {
    section_card(ui, palette, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Persistent Download Statistics")
                    .size(13.5)
                    .strong(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if danger_icon_button(ui, palette, IconName::Trash2, "Reset Stats").clicked() {
                    *action = ToolsPageAction::ClearStats;
                }
                if secondary_icon_button(ui, palette, IconName::RefreshCw, "Refresh").clicked() {
                    *action = ToolsPageAction::RefreshStats;
                }
            });
        });
        ui.add_space(6.0);
        ui.label(
            RichText::new(format!(
                "All-time total: {} across {} completed download(s)",
                format_bytes(state.stats.total_bytes),
                state.stats.total_count
            ))
            .strong()
            .color(palette.accent),
        );
        if !state.stats.top_hosts.is_empty() {
            ui.add_space(8.0);
            ui.label(RichText::new("Top Hosts").strong());
            for h in &state.stats.top_hosts {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&h.host).monospace().size(11.5));
                    status_badge(ui, &format_bytes(h.bytes), palette.info);
                    ui.label(
                        RichText::new(format!("({} files)", h.count))
                            .size(11.0)
                            .color(palette.text_muted),
                    );
                });
            }
        }
        if !state.stats.by_category.is_empty() {
            ui.add_space(8.0);
            ui.label(RichText::new("By Category").strong());
            for c in &state.stats.by_category {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&c.category).size(11.5));
                    status_badge(ui, &format_bytes(c.bytes), palette.success);
                    ui.label(
                        RichText::new(format!("({} files)", c.count))
                            .size(11.0)
                            .color(palette.text_muted),
                    );
                });
            }
        }
    });
}

fn render_trash_tab(
    ui: &mut Ui,
    palette: &MdmPalette,
    snap: &ManagerSnapshot,
    action: &mut ToolsPageAction,
) {
    let trashed: Vec<_> = snap.tasks.iter().filter(|t| t.trashed).collect();
    section_card(ui, palette, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("Trash ({})", trashed.len()))
                    .size(13.5)
                    .strong(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !trashed.is_empty()
                    && danger_icon_button(ui, palette, IconName::Trash2, "Empty Trash").clicked()
                {
                    *action = ToolsPageAction::EmptyTrash;
                }
            });
        });
        ui.add_space(6.0);
        if trashed.is_empty() {
            ui.label(RichText::new("Trash is empty.").color(palette.text_muted));
        } else {
            for t in trashed {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&t.name).strong());
                    status_badge(ui, t.status.label(), palette.text_muted);
                    if secondary_icon_button(ui, palette, IconName::RefreshCw, "Restore").clicked()
                    {
                        *action = ToolsPageAction::RestoreTask(t.id.clone());
                    }
                });
            }
        }
    });
}

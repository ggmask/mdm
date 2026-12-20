use egui::{RichText, Ui};
use mdm_models::{DownloadEngineKind, DownloadState, EngineMetadata};

use crate::components::{
    TaskRowOpts, UiCommand, danger_icon_button, empty_state_with_logo, format_duration,
    format_speed, pill_filter_button, primary_icon_button, secondary_icon_button, status_badge,
    task_row_card,
};
use crate::icons::{Icon, IconName};
use crate::pages::PageRenderCtx;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EngineTab {
    #[default]
    All,
    Active,
    Completed,
    Paused,
    Seeding,
    Failed,
}

impl EngineTab {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Active => "Active",
            Self::Completed => "Completed",
            Self::Paused => "Paused",
            Self::Seeding => "Seeding",
            Self::Failed => "Failed",
        }
    }

    pub fn matches(self, status: DownloadState, metadata: &EngineMetadata) -> bool {
        match self {
            Self::All => true,
            Self::Active => status.is_active(),
            Self::Completed => status == DownloadState::Completed,
            Self::Paused => matches!(
                status,
                DownloadState::Paused
                    | DownloadState::Pausing
                    | DownloadState::Queued
                    | DownloadState::Pending
            ),
            Self::Seeding => matches!(metadata, EngineMetadata::Torrent(tm) if tm.is_seeding),
            Self::Failed => matches!(status, DownloadState::Failed | DownloadState::Cancelled),
        }
    }
}

pub type TorrentTab = EngineTab;

pub fn render_engine_downloads_page(
    ui: &mut Ui,
    page: &PageRenderCtx<'_>,
    engine_kind: DownloadEngineKind,
    tab: &mut EngineTab,
    commands: &mut Vec<UiCommand>,
) {
    let palette = page.palette;
    let snap = page.snap;
    let selected_task = page.selected_task;
    let brand_tex = page.brand_tex;
    let (title, subtitle, cta_icon, cta_label, empty_title, empty_sub) = match engine_kind {
        DownloadEngineKind::Http => (
            "Direct Downloads",
            "Direct HTTP, HTTPS, and FTP segmented downloads with multi-connection resume",
            IconName::Plus,
            "Add Direct Download",
            "No direct downloads yet",
            "Click Add Direct Download to start an HTTP, HTTPS, or FTP file transfer",
        ),
        DownloadEngineKind::Video => (
            "Website Downloads",
            "Videos, audio tracks, and playlists extracted from websites via managed yt-dlp",
            IconName::Plus,
            "Add Website Video",
            "No website downloads yet",
            "Click Add Website Video to fetch YouTube, Vimeo, TikTok, or media page links",
        ),
        DownloadEngineKind::Torrent => (
            "Torrents",
            "Powered by managed aria2c with DHT, PEX, selective files, and seeding controls",
            IconName::Plus,
            "Add Magnet / .torrent",
            "No torrents yet",
            "Click Add Magnet / .torrent or drag & drop a .torrent file anywhere",
        ),
    };

    let filtered: Vec<_> = snap
        .tasks
        .iter()
        .filter(|t| t.engine == engine_kind)
        .filter(|t| tab.matches(t.status, &t.metadata))
        .collect();

    ui.horizontal_wrapped(|ui| {
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(title)
                        .size(18.5)
                        .strong()
                        .color(palette.text_primary),
                );
                status_badge(ui, &format!("{}", filtered.len()), palette.accent);
            });
            ui.label(RichText::new(subtitle).size(11.5).color(palette.text_muted));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if primary_icon_button(ui, palette, cta_icon, cta_label).clicked() {
                commands.push(new_download_cmd(engine_kind));
            }
            let has_active_engine_task = snap.tasks.iter().any(|t| {
                t.engine == engine_kind
                    && (t.status.is_active()
                        || matches!(t.status, DownloadState::Queued | DownloadState::Pending))
            });
            if has_active_engine_task
                && danger_icon_button(ui, palette, IconName::X, "Cancel All")
                    .on_hover_text("Cancel all active and queued downloads in this section")
                    .clicked()
            {
                commands.push(UiCommand::CancelAllActiveForEngine(engine_kind));
            }
        });
    });

    ui.add_space(10.0);
    let tabs: &[EngineTab] = if engine_kind == DownloadEngineKind::Torrent {
        &[
            EngineTab::All,
            EngineTab::Active,
            EngineTab::Completed,
            EngineTab::Paused,
            EngineTab::Seeding,
            EngineTab::Failed,
        ]
    } else {
        &[
            EngineTab::All,
            EngineTab::Active,
            EngineTab::Completed,
            EngineTab::Paused,
            EngineTab::Failed,
        ]
    };

    ui.horizontal_wrapped(|ui| {
        for &t in tabs {
            if pill_filter_button(ui, palette, t.label(), *tab == t).clicked() {
                *tab = t;
            }
        }
    });
    ui.add_space(10.0);

    if filtered.is_empty() {
        let is_all_empty =
            *tab == EngineTab::All && !snap.tasks.iter().any(|t| t.engine == engine_kind);
        let (et, es, cta) = if is_all_empty {
            (empty_title, empty_sub, Some(cta_label))
        } else {
            (
                "No matching downloads",
                "Try switching tabs above or adding a new download",
                None,
            )
        };
        if empty_state_with_logo(ui, palette, brand_tex, et, es, cta) {
            commands.push(new_download_cmd(engine_kind));
        }
        return;
    }

    let opts = TaskRowOpts {
        compact: snap.settings.appearance.compact_mode,
        animations_enabled: snap.settings.appearance.animations_enabled,
    };
    egui::ScrollArea::vertical().show(ui, |ui| {
        for task in filtered {
            task_row_card(
                ui,
                palette,
                task,
                selected_task == Some(task.id.as_str()),
                opts,
                commands,
            );
            match task.metadata {
                EngineMetadata::Torrent(ref tm) => {
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        status_badge(ui, &format!("Peers: {}", tm.peers), palette.info);
                        status_badge(ui, &format!("Seeds: {}", tm.seeds), palette.success);
                        status_badge(ui, &format!("Ratio: {:.2}", tm.ratio), palette.accent);
                        Icon::new(IconName::ArrowUp)
                            .size(13.0)
                            .color(palette.info)
                            .paint(ui);
                        ui.label(
                            RichText::new(format_speed(task.upload_speed_bps))
                                .size(11.5)
                                .color(palette.text_muted),
                        );
                        if tm.is_seeding
                            && secondary_icon_button(ui, palette, IconName::X, "Stop Seeding")
                                .clicked()
                        {
                            commands.push(UiCommand::StopTorrentSeeding(task.id.clone()));
                        }
                    });
                }
                EngineMetadata::Video(ref vm) => {
                    ui.horizontal_wrapped(|ui| {
                        ui.add_space(12.0);
                        if !vm.quality_label.is_empty() {
                            status_badge(ui, &vm.quality_label, palette.accent);
                        }
                        if !vm.output_format.is_empty() {
                            status_badge(ui, &vm.output_format.to_uppercase(), palette.info);
                        }
                        if let Some(ref up) = vm.uploader
                            && !up.is_empty()
                        {
                            status_badge(ui, up, palette.text_muted);
                        }
                        if vm.duration_secs.is_some() {
                            ui.label(
                                RichText::new(format_duration(vm.duration_secs))
                                    .size(11.5)
                                    .color(palette.text_muted),
                            );
                        }
                    });
                }
                EngineMetadata::Http(ref hm) => {
                    ui.horizontal_wrapped(|ui| {
                        ui.add_space(12.0);
                        status_badge(
                            ui,
                            &format!("{} conns", hm.requested_connections.max(1)),
                            palette.info,
                        );
                        status_badge(
                            ui,
                            if hm.accept_ranges {
                                "Resumable"
                            } else {
                                "Single Stream"
                            },
                            if hm.accept_ranges {
                                palette.success
                            } else {
                                palette.text_muted
                            },
                        );
                        if let Some(ref ct) = hm.content_type
                            && !ct.is_empty()
                        {
                            ui.label(RichText::new(ct).size(11.5).color(palette.text_muted));
                        }
                    });
                }
            }
            ui.add_space(8.0);
        }
    });
}

fn new_download_cmd(kind: DownloadEngineKind) -> UiCommand {
    match kind {
        DownloadEngineKind::Http => UiCommand::OpenAddDirectModal(None),
        DownloadEngineKind::Video => UiCommand::OpenAddVideoModal(None),
        DownloadEngineKind::Torrent => UiCommand::OpenAddTorrentModal(None),
    }
}

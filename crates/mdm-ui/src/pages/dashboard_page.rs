use egui::{RichText, Ui};
use mdm_core::ManagerSnapshot;
use mdm_models::DownloadState;

use crate::components::{
    TaskRowOpts, UiCommand, danger_icon_button, format_bytes, format_speed, primary_icon_button,
    secondary_icon_button, section_card, stat_card, status_badge, task_row_card,
};
use crate::icons::{Icon, IconName};
use crate::theme::MdmPalette;
use crate::widgets::network_speed_graph;

pub enum DashboardAction {
    None,
    OpenComponentsSettings,
    GoToAllDownloads,
}

pub fn render_dashboard_page(
    ui: &mut Ui,
    palette: &MdmPalette,
    snap: &ManagerSnapshot,
    selected_task: Option<&str>,
    commands: &mut Vec<UiCommand>,
) -> DashboardAction {
    let mut action = DashboardAction::None;

    ui.horizontal_wrapped(|ui| {
        ui.vertical(|ui| {
            ui.label(
                RichText::new("Dashboard")
                    .size(18.5)
                    .strong()
                    .color(palette.text_primary),
            );
            ui.label(
                RichText::new("Live throughput, active transfers, and component health")
                    .size(11.5)
                    .color(palette.text_muted),
            );
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if primary_icon_button(ui, palette, IconName::Plus, "New Download").clicked() {
                commands.push(UiCommand::OpenAddHttpModal(None));
            }
            if snap.stats.active_count > 0
                && secondary_icon_button(ui, palette, IconName::Pause, "Pause All").clicked()
            {
                commands.push(UiCommand::PauseAll);
            }
        });
    });

    ui.add_space(8.0);

    let s = &snap.stats;
    if ui.available_width() >= 680.0 {
        ui.columns(4, |cols| {
            stat_card(
                &mut cols[0],
                palette,
                "Active Transfers",
                &s.active_count.to_string(),
                Some(&format!("{} queued", s.queued_count)),
                palette.accent,
            );
            stat_card(
                &mut cols[1],
                palette,
                "Download Speed",
                &format_speed(s.current_download_bps),
                Some(&format!(
                    "Peak {}",
                    format_speed(s.session_peak_download_bps)
                )),
                palette.accent,
            );
            stat_card(
                &mut cols[2],
                palette,
                "Upload Speed",
                &format_speed(s.current_upload_bps),
                Some(&format!("Peak {}", format_speed(s.session_peak_upload_bps))),
                palette.info,
            );
            stat_card(
                &mut cols[3],
                palette,
                "Completed",
                &s.completed_count.to_string(),
                Some(&format!("{} saved", format_bytes(s.total_downloaded_bytes))),
                palette.success,
            );
        });
    } else {
        ui.columns(2, |cols| {
            stat_card(
                &mut cols[0],
                palette,
                "Active Transfers",
                &s.active_count.to_string(),
                Some(&format!("{} queued", s.queued_count)),
                palette.accent,
            );
            stat_card(
                &mut cols[1],
                palette,
                "Download Speed",
                &format_speed(s.current_download_bps),
                Some(&format!(
                    "Peak {}",
                    format_speed(s.session_peak_download_bps)
                )),
                palette.accent,
            );
        });
        ui.add_space(6.0);
        ui.columns(2, |cols| {
            stat_card(
                &mut cols[0],
                palette,
                "Upload Speed",
                &format_speed(s.current_upload_bps),
                Some(&format!("Peak {}", format_speed(s.session_peak_upload_bps))),
                palette.info,
            );
            stat_card(
                &mut cols[1],
                palette,
                "Completed",
                &s.completed_count.to_string(),
                Some(&format!("{} saved", format_bytes(s.total_downloaded_bytes))),
                palette.success,
            );
        });
    }

    ui.add_space(8.0);

    network_speed_graph(
        ui,
        palette,
        &snap.speed_history,
        snap.settings.appearance.graph_window_secs,
        s.session_peak_download_bps,
        s.session_peak_upload_bps,
    );

    ui.add_space(10.0);

    // Engine Health Strip (clean header + wrapped badges so nothing ever overlaps on narrow screens)
    section_card(ui, palette, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Engine & Runtime Health")
                    .size(13.0)
                    .strong()
                    .color(palette.text_primary),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if secondary_icon_button(ui, palette, IconName::Settings, "Manage Components")
                    .clicked()
                {
                    action = DashboardAction::OpenComponentsSettings;
                }
            });
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            for eng in &snap.engines {
                let ok = eng.healthy && eng.secondary_binaries_ok;
                let col = if ok {
                    palette.success
                } else if eng.installed {
                    palette.warning
                } else {
                    palette.danger
                };
                let label = if let Some(ref v) = eng.version {
                    format!("{}: {}", eng.kind.label(), v)
                } else {
                    format!("{}: Missing", eng.kind.label())
                };
                status_badge(ui, &label, col);
            }
        });
    });

    ui.add_space(10.0);

    // Active / Queued Transfers Preview
    let active_tasks: Vec<_> = snap
        .tasks
        .iter()
        .filter(|t| {
            t.status.is_active()
                || matches!(t.status, DownloadState::Queued | DownloadState::Pending)
        })
        .collect();

    ui.horizontal(|ui| {
        Icon::new(IconName::Download)
            .size(15.0)
            .color(palette.accent)
            .paint(ui);
        ui.label(
            RichText::new(format!("Active & Queued ({})", active_tasks.len()))
                .size(14.0)
                .strong()
                .color(palette.text_primary),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if secondary_icon_button(ui, palette, IconName::ArrowRight, "View All").clicked() {
                action = DashboardAction::GoToAllDownloads;
            }
            if !active_tasks.is_empty()
                && danger_icon_button(ui, palette, IconName::X, "Cancel All")
                    .on_hover_text("Cancel all active and queued downloads")
                    .clicked()
            {
                commands.push(UiCommand::CancelAllActive);
            }
        });
    });
    ui.add_space(6.0);

    if active_tasks.is_empty() {
        section_card(ui, palette, |ui| {
            ui.label(
                RichText::new("No active or queued transfers right now.")
                    .size(12.5)
                    .color(palette.text_muted),
            );
        });
    } else {
        let opts = TaskRowOpts {
            compact: snap.settings.appearance.compact_mode,
            animations_enabled: snap.settings.appearance.animations_enabled,
        };
        egui::ScrollArea::vertical().show(ui, |ui| {
            for task in active_tasks {
                task_row_card(
                    ui,
                    palette,
                    task,
                    selected_task == Some(task.id.as_str()),
                    opts,
                    commands,
                );
                ui.add_space(6.0);
            }
        });
    }

    action
}

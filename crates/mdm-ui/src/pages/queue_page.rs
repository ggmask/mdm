use egui::{RichText, Ui};
use mdm_core::ManagerSnapshot;
use mdm_models::{DownloadState, Priority, QueueConfig, QueueKind, QueueRunState};

use crate::components::{
    UiCommand, danger_icon_button, icon_action_button, primary_icon_button, secondary_icon_button,
    section_card, status_badge,
};
use crate::icons::IconName;
use crate::theme::MdmPalette;

pub enum QueuePageAction {
    None,
    SetQueueState(QueueKind, QueueRunState),
    MoveUp(String),
    MoveDown(String),
    UpdateConfig(QueueConfig),
}

pub fn render_queue_page(
    ui: &mut Ui,
    palette: &MdmPalette,
    snap: &ManagerSnapshot,
    selected_kind: &mut QueueKind,
    commands: &mut Vec<UiCommand>,
) -> QueuePageAction {
    let mut action = QueuePageAction::None;

    ui.label(
        RichText::new("Queue Management")
            .size(18.5)
            .strong()
            .color(palette.text_primary),
    );
    ui.label(
        RichText::new("Centralized concurrency limits, queue ordering, and priority control")
            .size(11.5)
            .color(palette.text_muted),
    );
    ui.add_space(8.0);

    section_card(ui, palette, |ui| {
        let mut cfg = snap.queue_config.clone();
        let mut changed = false;

        ui.horizontal_wrapped(|ui| {
            ui.label("Max General:");
            let r1 = ui.add(egui::DragValue::new(&mut cfg.max_simultaneous_general).range(1..=20));
            changed |= r1.drag_stopped() || r1.lost_focus();
            ui.separator();
            ui.label("Max Video:");
            let r2 = ui.add(egui::DragValue::new(&mut cfg.max_simultaneous_video).range(1..=10));
            changed |= r2.drag_stopped() || r2.lost_focus();
            ui.separator();
            ui.label("Max Torrents:");
            let r3 = ui.add(egui::DragValue::new(&mut cfg.max_simultaneous_torrent).range(1..=15));
            changed |= r3.drag_stopped() || r3.lost_focus();
            ui.separator();
            ui.label("Max Connections:");
            let r4 =
                ui.add(egui::DragValue::new(&mut cfg.max_concurrent_connections).range(1..=128));
            changed |= r4.drag_stopped() || r4.lost_focus();
            ui.separator();
            changed |= ui
                .checkbox(&mut cfg.auto_start_next, "Auto-start next")
                .changed();
            ui.separator();
            ui.label("When done:");
            egui::ComboBox::from_id_salt("post_queue_action")
                .selected_text(cfg.post_queue_action.label())
                .show_ui(ui, |ui| {
                    for &pa in mdm_models::PostQueueAction::all() {
                        if ui
                            .selectable_value(&mut cfg.post_queue_action, pa, pa.label())
                            .changed()
                        {
                            changed = true;
                        }
                    }
                });
        });
        if cfg.post_queue_action == mdm_models::PostQueueAction::RunCommand {
            ui.add_space(4.0);
            let mut cmd_str = cfg.post_queue_command.clone().unwrap_or_default();
            ui.horizontal(|ui| {
                ui.label("Command:");
                if ui
                    .add(egui::TextEdit::singleline(&mut cmd_str).desired_width(340.0))
                    .changed()
                {
                    cfg.post_queue_command = (!cmd_str.trim().is_empty()).then_some(cmd_str);
                    changed = true;
                }
            });
        }
        if changed {
            action = QueuePageAction::UpdateConfig(cfg);
        }
    });

    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        for kind in [QueueKind::General, QueueKind::Video, QueueKind::Torrent] {
            ui.selectable_value(selected_kind, kind, kind.label());
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let state = match *selected_kind {
                QueueKind::General => snap.queue_config.general_state,
                QueueKind::Video => snap.queue_config.video_state,
                QueueKind::Torrent => snap.queue_config.torrent_state,
            };
            status_badge(
                ui,
                state.label(),
                match state {
                    QueueRunState::Running => palette.success,
                    QueueRunState::Paused => palette.warning,
                    QueueRunState::Stopped => palette.danger,
                },
            );
            if secondary_icon_button(ui, palette, IconName::X, "Stop Queue").clicked() {
                action = QueuePageAction::SetQueueState(*selected_kind, QueueRunState::Stopped);
            }
            let has_active_in_queue = snap.queue_items.iter().any(|item| {
                item.queue_kind == *selected_kind
                    && snap.tasks.iter().any(|t| {
                        t.id == item.task_id
                            && (t.status.is_active()
                                || matches!(
                                    t.status,
                                    DownloadState::Queued | DownloadState::Pending
                                ))
                    })
            });
            if has_active_in_queue
                && danger_icon_button(ui, palette, IconName::X, "Cancel Active")
                    .on_hover_text("Cancel all active and queued items in this queue")
                    .clicked()
            {
                commands.push(UiCommand::CancelQueueActive(*selected_kind));
            }
            if secondary_icon_button(ui, palette, IconName::Pause, "Pause Queue").clicked() {
                action = QueuePageAction::SetQueueState(*selected_kind, QueueRunState::Paused);
            }
            if primary_icon_button(ui, palette, IconName::Play, "Start Queue").clicked() {
                action = QueuePageAction::SetQueueState(*selected_kind, QueueRunState::Running);
            }
        });
    });

    ui.add_space(8.0);
    let items: Vec<_> = snap
        .queue_items
        .iter()
        .filter(|i| i.queue_kind == *selected_kind)
        .collect();

    if items.is_empty() {
        section_card(ui, palette, |ui| {
            ui.label(RichText::new("No items in this queue.").color(palette.text_muted));
        });
    } else {
        let task_map: std::collections::HashMap<&str, _> =
            snap.tasks.iter().map(|t| (t.id.as_str(), t)).collect();
        egui::ScrollArea::vertical().show(ui, |ui| {
            for item in items {
                let task_opt = task_map.get(item.task_id.as_str()).copied();
                let title = task_opt.map(|t| t.name.as_str()).unwrap_or(&item.task_id);
                let status_str = task_opt.map(|t| t.status.label()).unwrap_or("Unknown");
                section_card(ui, palette, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("#{}", item.position))
                                .monospace()
                                .color(palette.text_muted),
                        );
                        ui.label(RichText::new(title).strong());
                        status_badge(ui, status_str, palette.accent);
                        status_badge(ui, item.priority.label(), palette.info);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if icon_action_button(
                                ui,
                                palette,
                                IconName::X,
                                "Cancel / Remove from queue",
                                palette.danger,
                            )
                            .clicked()
                            {
                                commands.push(UiCommand::CancelTask(item.task_id.clone()));
                            }
                            if icon_action_button(
                                ui,
                                palette,
                                IconName::ChevronDown,
                                "Move down",
                                palette.text_primary,
                            )
                            .clicked()
                            {
                                action = QueuePageAction::MoveDown(item.task_id.clone());
                            }
                            if icon_action_button(
                                ui,
                                palette,
                                IconName::ChevronUp,
                                "Move up",
                                palette.text_primary,
                            )
                            .clicked()
                            {
                                action = QueuePageAction::MoveUp(item.task_id.clone());
                            }
                            egui::ComboBox::from_id_salt(("q_prio", item.task_id.as_str()))
                                .selected_text(item.priority.label())
                                .show_ui(ui, |ui| {
                                    for p in [
                                        Priority::Critical,
                                        Priority::High,
                                        Priority::Normal,
                                        Priority::Low,
                                    ] {
                                        if ui
                                            .selectable_label(item.priority == p, p.label())
                                            .clicked()
                                        {
                                            commands.push(UiCommand::SetPriority {
                                                id: item.task_id.clone(),
                                                priority: p,
                                            });
                                        }
                                    }
                                });
                        });
                    });
                });
                ui.add_space(4.0);
            }
        });
    }

    action
}

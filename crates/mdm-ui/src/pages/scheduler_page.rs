use egui::{RichText, Ui};
use mdm_core::ManagerSnapshot;
use mdm_models::{
    DownloadId, QueueKind, ScheduleAction, ScheduleRepeat, ScheduleRule, new_download_id,
};

use crate::components::{icon_action_button, primary_icon_button, section_card, status_badge};
use crate::icons::IconName;
use crate::theme::MdmPalette;

pub struct SchedulerPageState {
    pub name: String,
    pub action: ScheduleAction,
    pub queue_kind: QueueKind,
    pub target_task_id: Option<DownloadId>,
    pub start_date: String,
    pub start_time: String,
    pub stop_time: String,
    pub repeat: ScheduleRepeat,
    pub auto_pause_on_stop: bool,
}

impl Default for SchedulerPageState {
    fn default() -> Self {
        Self {
            name: "Nightly Downloads".to_string(),
            action: ScheduleAction::StartQueue,
            queue_kind: QueueKind::General,
            target_task_id: None,
            start_date: String::new(),
            start_time: "01:00".to_string(),
            stop_time: "06:00".to_string(),
            repeat: ScheduleRepeat::Daily,
            auto_pause_on_stop: true,
        }
    }
}

pub enum SchedulerPageAction {
    None,
    Upsert(ScheduleRule),
    Delete(String),
}

pub fn render_scheduler_page(
    ui: &mut Ui,
    palette: &MdmPalette,
    snap: &ManagerSnapshot,
    state: &mut SchedulerPageState,
) -> SchedulerPageAction {
    let mut out = SchedulerPageAction::None;

    ui.label(
        RichText::new("Scheduler")
            .size(18.5)
            .strong()
            .color(palette.text_primary),
    );
    ui.label(
        RichText::new("Automate queue start/pause windows and timed task launches (local time)")
            .size(11.5)
            .color(palette.text_muted),
    );
    ui.add_space(10.0);

    section_card(ui, palette, |ui| {
        ui.label(
            RichText::new("Create Schedule Rule")
                .size(14.0)
                .strong()
                .color(palette.text_primary),
        );
        ui.add_space(6.0);

        ui.horizontal_wrapped(|ui| {
            ui.label("Name:");
            ui.add(egui::TextEdit::singleline(&mut state.name).desired_width(160.0));

            ui.label("Action:");
            egui::ComboBox::from_id_salt("sched_action_combo")
                .selected_text(state.action.label())
                .show_ui(ui, |ui| {
                    for act in [
                        ScheduleAction::StartQueue,
                        ScheduleAction::PauseQueue,
                        ScheduleAction::StopQueue,
                        ScheduleAction::StartTask,
                    ] {
                        ui.selectable_value(&mut state.action, act, act.label());
                    }
                });

            if state.action == ScheduleAction::StartTask {
                ui.label("Task:");
                let sel_label = state
                    .target_task_id
                    .as_deref()
                    .and_then(|id| snap.tasks.iter().find(|t| t.id == id))
                    .map(|t| t.name.as_str())
                    .unwrap_or("Select task...");
                egui::ComboBox::from_id_salt("sched_task_combo")
                    .selected_text(sel_label)
                    .show_ui(ui, |ui| {
                        for t in &snap.tasks {
                            if ui
                                .selectable_label(
                                    state.target_task_id.as_deref() == Some(t.id.as_str()),
                                    &t.name,
                                )
                                .clicked()
                            {
                                state.target_task_id = Some(t.id.clone());
                            }
                        }
                    });
            } else {
                ui.label("Queue:");
                egui::ComboBox::from_id_salt("sched_queue_combo")
                    .selected_text(state.queue_kind.label())
                    .show_ui(ui, |ui| {
                        for q in [QueueKind::General, QueueKind::Video, QueueKind::Torrent] {
                            ui.selectable_value(&mut state.queue_kind, q, q.label());
                        }
                    });
            }
        });

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label("Repeat:");
            egui::ComboBox::from_id_salt("sched_repeat_combo")
                .selected_text(state.repeat.label())
                .show_ui(ui, |ui| {
                    for r in [
                        ScheduleRepeat::Once,
                        ScheduleRepeat::Daily,
                        ScheduleRepeat::Weekdays,
                        ScheduleRepeat::Weekly,
                    ] {
                        ui.selectable_value(&mut state.repeat, r, r.label());
                    }
                });

            ui.label("Start (HH:MM):");
            ui.add(
                egui::TextEdit::singleline(&mut state.start_time)
                    .desired_width(60.0)
                    .hint_text("01:00"),
            );

            ui.label("Stop (optional HH:MM):");
            ui.add(
                egui::TextEdit::singleline(&mut state.stop_time)
                    .desired_width(60.0)
                    .hint_text("06:00"),
            );

            ui.label("Date (optional YYYY-MM-DD):");
            ui.add(
                egui::TextEdit::singleline(&mut state.start_date)
                    .desired_width(95.0)
                    .hint_text("2026-12-31"),
            );
        });

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.checkbox(
                &mut state.auto_pause_on_stop,
                "Pause queue when stop time arrives",
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let valid_time =
                    chrono::NaiveTime::parse_from_str(state.start_time.trim(), "%H:%M").is_ok();
                let valid_stop = state.stop_time.trim().is_empty()
                    || chrono::NaiveTime::parse_from_str(state.stop_time.trim(), "%H:%M").is_ok();
                let valid_date = state.start_date.trim().is_empty()
                    || chrono::NaiveDate::parse_from_str(state.start_date.trim(), "%Y-%m-%d")
                        .is_ok();
                let valid_target =
                    state.action != ScheduleAction::StartTask || state.target_task_id.is_some();
                let can_submit = valid_time
                    && valid_stop
                    && valid_date
                    && valid_target
                    && !state.name.trim().is_empty();
                if ui
                    .add_enabled_ui(can_submit, |ui| {
                        primary_icon_button(ui, palette, IconName::Plus, "Add Schedule")
                    })
                    .inner
                    .clicked()
                {
                    let rule = ScheduleRule {
                        id: new_download_id(),
                        name: state.name.trim().to_string(),
                        enabled: true,
                        action: state.action,
                        queue_kind: (state.action != ScheduleAction::StartTask)
                            .then_some(state.queue_kind),
                        target_task_id: (state.action == ScheduleAction::StartTask)
                            .then(|| state.target_task_id.clone())
                            .flatten(),
                        start_date: (!state.start_date.trim().is_empty())
                            .then(|| state.start_date.trim().to_string()),
                        start_time: state.start_time.trim().to_string(),
                        stop_time: (!state.stop_time.trim().is_empty())
                            .then(|| state.stop_time.trim().to_string()),
                        max_duration_mins: None,
                        repeat: state.repeat,
                        auto_pause_on_stop: state.auto_pause_on_stop,
                        auto_resume: false,
                        last_run_at: None,
                        next_run_at: None,
                        active_until: None,
                        weekly_weekday: None,
                        post_action: mdm_models::PostQueueAction::None,
                        post_action_command: None,
                    };
                    out = SchedulerPageAction::Upsert(rule);
                }
                if !can_submit {
                    let msg = if state.name.trim().is_empty() {
                        "Enter a rule name"
                    } else if !valid_time {
                        "Invalid start time (HH:MM)"
                    } else if !valid_stop {
                        "Invalid stop time (HH:MM)"
                    } else if !valid_date {
                        "Invalid date (YYYY-MM-DD)"
                    } else {
                        "Select a target task"
                    };
                    ui.label(RichText::new(msg).size(11.5).color(palette.warning));
                }
            });
        });
    });

    ui.add_space(10.0);

    if snap.schedules.is_empty() {
        section_card(ui, palette, |ui| {
            ui.label(
                RichText::new("No schedules configured yet. Add one above to automate queues.")
                    .color(palette.text_muted),
            );
        });
    } else {
        egui::ScrollArea::vertical().show(ui, |ui| {
            for rule in &snap.schedules {
                section_card(ui, palette, |ui| {
                    ui.horizontal(|ui| {
                        let mut enabled = rule.enabled;
                        if ui.checkbox(&mut enabled, "").changed() {
                            let mut updated = rule.clone();
                            updated.enabled = enabled;
                            out = SchedulerPageAction::Upsert(updated);
                        }
                        ui.label(RichText::new(&rule.name).strong().size(14.0));
                        status_badge(ui, rule.action.label(), palette.accent);
                        status_badge(ui, rule.repeat.label(), palette.info);
                        if let Some(qk) = rule.queue_kind {
                            status_badge(ui, qk.label(), palette.text_muted);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if icon_action_button(
                                ui,
                                palette,
                                IconName::Trash2,
                                "Delete schedule",
                                palette.danger,
                            )
                            .clicked()
                            {
                                out = SchedulerPageAction::Delete(rule.id.clone());
                            }
                        });
                    });
                    ui.add_space(4.0);
                    let stop_info = rule
                        .stop_time
                        .as_deref()
                        .map(|s| format!(" -> stop {s}"))
                        .unwrap_or_default();
                    let next_info = rule
                        .next_run_at
                        .map(|dt| {
                            dt.with_timezone(&chrono::Local)
                                .format("%Y-%m-%d %H:%M")
                                .to_string()
                        })
                        .unwrap_or_else(|| "Inactive / completed".to_string());
                    ui.label(
                        RichText::new(format!(
                            "Window: {}{}  ·  Next run: {}",
                            rule.start_time, stop_info, next_info
                        ))
                        .size(12.0)
                        .color(palette.text_secondary),
                    );
                });
                ui.add_space(6.0);
            }
        });
    }

    out
}

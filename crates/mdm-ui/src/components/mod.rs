use std::path::PathBuf;

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke, TextureHandle, Ui, vec2};
use mdm_models::{
    DownloadEngineKind, DownloadId, DownloadState, DownloadTask, FileCategory, Priority, QueueKind,
};

use crate::icons::{Icon, IconName};
use crate::theme::MdmPalette;

#[derive(Debug, Clone, Copy)]
pub struct TaskRowOpts {
    pub compact: bool,
    pub animations_enabled: bool,
}

#[derive(Debug, Clone)]
pub enum UiCommand {
    StartTask(DownloadId),
    PauseTask(DownloadId),
    ResumeTask(DownloadId),
    CancelTask(DownloadId),
    RetryTask(DownloadId),
    RemoveTask {
        id: DownloadId,
        delete_file: bool,
    },
    SetPriority {
        id: DownloadId,
        priority: Priority,
    },
    SetTaskSpeedLimit {
        id: DownloadId,
        limit_bps: Option<u64>,
    },
    OpenFile(DownloadId),
    OpenFolder(DownloadId),
    CopyUrl(String),
    SelectTaskDetails(DownloadId),
    OpenRefreshUrlModal(DownloadId),
    VerifyTaskSha256(DownloadId),
    UpdateTorrentFiles {
        id: DownloadId,
        selected_indices: Vec<usize>,
    },
    MoveCompletedFile {
        id: DownloadId,
        dir: PathBuf,
    },
    StopTorrentSeeding(DownloadId),
    PauseAll,
    ResumeAll,
    CancelAllActive,
    CancelAllActiveForEngine(DownloadEngineKind),
    CancelQueueActive(QueueKind),
    ClearFailedAndCancelled,
    ClearHistory,
    OpenAddHttpModal(Option<String>),
    OpenAddDirectModal(Option<String>),
    OpenAddVideoModal(Option<String>),
    OpenAddTorrentModal(Option<String>),
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    const TB: f64 = GB * 1024.0;
    let b = bytes as f64;
    if b >= TB {
        format!("{:.2} TB", b / TB)
    } else if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn format_speed(bps: u64) -> String {
    if bps == 0 {
        "0 B/s".to_string()
    } else {
        format!("{}/s", format_bytes(bps))
    }
}

pub fn format_eta(secs: Option<u64>) -> String {
    let Some(s) = secs else {
        return "--".to_string();
    };
    if s >= 3600 {
        format!("{}h {:02}m", s / 3600, (s % 3600) / 60)
    } else if s >= 60 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

pub fn format_duration(secs: Option<u64>) -> String {
    let Some(s) = secs else {
        return "--:--".to_string();
    };
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

pub fn section_card<R>(
    ui: &mut Ui,
    palette: &MdmPalette,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    Frame::new()
        .fill(palette.bg_card)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(16))
        .show(ui, add_contents)
        .inner
}

pub fn stat_card(
    ui: &mut Ui,
    palette: &MdmPalette,
    label: &str,
    value: &str,
    sub: Option<&str>,
    accent: Color32,
) {
    Frame::new()
        .fill(palette.bg_card)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width().max(155.0));
            ui.horizontal(|ui| {
                let (dot_rect, _) = ui.allocate_exact_size(vec2(7.0, 7.0), egui::Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 3.5, accent);
                ui.label(RichText::new(label).size(12.0).color(palette.text_muted));
            });
            ui.add_space(6.0);
            ui.label(
                RichText::new(value)
                    .size(22.0)
                    .strong()
                    .color(palette.text_primary),
            );
            if let Some(sub_text) = sub {
                ui.add_space(2.0);
                ui.label(
                    RichText::new(sub_text)
                        .size(11.5)
                        .color(palette.text_secondary),
                );
            }
        });
}

pub fn state_color(state: DownloadState, palette: &MdmPalette) -> Color32 {
    match state {
        DownloadState::Downloading
        | DownloadState::Extracting
        | DownloadState::Preparing
        | DownloadState::Resuming => palette.accent,
        DownloadState::Verifying | DownloadState::PostProcessing => palette.info,
        DownloadState::Completed => palette.success,
        DownloadState::Paused
        | DownloadState::Pausing
        | DownloadState::Queued
        | DownloadState::Pending => palette.warning,
        DownloadState::Failed => palette.danger,
        DownloadState::Cancelled => palette.text_muted,
    }
}

pub fn status_badge(ui: &mut Ui, text: &str, color: Color32) {
    let bg = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 26);
    Frame::new()
        .fill(bg)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(99))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).strong().color(color));
        });
}

pub fn animated_progress_bar(
    ui: &mut Ui,
    palette: &MdmPalette,
    fraction: f32,
    active: bool,
    color: Color32,
    height: f32,
) {
    let desired = vec2(ui.available_width(), height);
    let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
    let radius = height * 0.5;
    let track = if palette.dark {
        Color32::from_rgb(33, 40, 50)
    } else {
        Color32::from_rgb(230, 235, 243)
    };
    ui.painter().rect_filled(rect, radius, track);

    let clamped = fraction.clamp(0.0, 1.0);
    if clamped > 0.0 {
        let mut fill_rect = rect;
        fill_rect.set_width((rect.width() * clamped).max(height));
        ui.painter().rect_filled(fill_rect, radius, color);
        if active {
            let t = (ui.input(|i| i.time) * 1.3).fract() as f32;
            let shimmer_x = fill_rect.left() + fill_rect.width() * t;
            let shimmer_w = (fill_rect.width() * 0.16).min(34.0);
            let shimmer_rect = egui::Rect::from_min_max(
                egui::pos2(
                    (shimmer_x - shimmer_w * 0.5).max(fill_rect.left()),
                    fill_rect.top(),
                ),
                egui::pos2(
                    (shimmer_x + shimmer_w * 0.5).min(fill_rect.right()),
                    fill_rect.bottom(),
                ),
            );
            ui.painter().rect_filled(
                shimmer_rect,
                radius,
                Color32::from_rgba_unmultiplied(255, 255, 255, 65),
            );
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(66));
        }
    }
}

/// Compact semicircular speedometer gauge for the bottom status bar.
pub fn mini_speedometer(
    ui: &mut Ui,
    palette: &MdmPalette,
    current_bps: u64,
    peak_bps: u64,
) -> egui::Response {
    let desired = vec2(30.0, 18.0);
    let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::hover());

    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    const GB: u64 = 1024 * MB;
    let tiers = [
        512 * KB,
        MB,
        5 * MB,
        10 * MB,
        25 * MB,
        50 * MB,
        100 * MB,
        250 * MB,
        GB,
    ];
    let scale_max = tiers
        .iter()
        .copied()
        .find(|&cap| cap >= peak_bps.max(current_bps))
        .unwrap_or(GB)
        .max(1);

    let frac = (current_bps as f32 / scale_max as f32).clamp(0.0, 1.0);
    let center = egui::pos2(rect.center().x, rect.bottom() - 3.0);
    let radius = 10.0_f32;
    let track_col = if palette.dark {
        Color32::from_rgb(44, 52, 65)
    } else {
        Color32::from_rgb(218, 224, 234)
    };
    let active_col = if frac >= 0.85 {
        palette.warning
    } else {
        palette.accent
    };

    let steps = 20usize;
    let mut track_pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let a = std::f32::consts::PI + (i as f32 / steps as f32) * std::f32::consts::PI;
        track_pts.push(egui::pos2(
            center.x + radius * a.cos(),
            center.y + radius * a.sin(),
        ));
    }
    ui.painter()
        .add(egui::Shape::line(track_pts, Stroke::new(2.4, track_col)));

    if frac > 0.01 {
        let fill_steps = ((steps as f32 * frac).ceil() as usize).max(2);
        let mut fill_pts = Vec::with_capacity(fill_steps + 1);
        for i in 0..=fill_steps {
            let t = (i as f32 / fill_steps as f32) * frac;
            let a = std::f32::consts::PI + t * std::f32::consts::PI;
            fill_pts.push(egui::pos2(
                center.x + radius * a.cos(),
                center.y + radius * a.sin(),
            ));
        }
        ui.painter()
            .add(egui::Shape::line(fill_pts, Stroke::new(2.4, active_col)));
    }

    let needle_a = std::f32::consts::PI + frac * std::f32::consts::PI;
    let tip = egui::pos2(
        center.x + (radius - 2.5) * needle_a.cos(),
        center.y + (radius - 2.5) * needle_a.sin(),
    );
    let needle_col = if current_bps > 0 {
        palette.text_primary
    } else {
        palette.text_muted
    };
    ui.painter()
        .line_segment([center, tip], Stroke::new(1.5, needle_col));
    ui.painter().circle_filled(
        center,
        2.0,
        if current_bps > 0 {
            active_col
        } else {
            palette.text_muted
        },
    );

    resp.on_hover_ui(|ui| {
        ui.label(format!(
            "Download Speedometer\nCurrent: {}\nSession Peak: {}\nScale Max: {}",
            format_speed(current_bps),
            format_speed(peak_bps),
            format_speed(scale_max),
        ));
    })
}

pub fn category_icon(category: FileCategory, engine: DownloadEngineKind) -> IconName {
    match engine {
        DownloadEngineKind::Torrent => IconName::Magnet,
        DownloadEngineKind::Video => IconName::Video,
        DownloadEngineKind::Http => match category {
            FileCategory::Videos => IconName::FileVideo,
            FileCategory::Audio => IconName::FileAudio,
            FileCategory::Images => IconName::FileImage,
            FileCategory::Documents => IconName::FileText,
            FileCategory::Archives => IconName::FileArchive,
            FileCategory::Software => IconName::AppWindow,
            FileCategory::Torrents => IconName::Magnet,
            FileCategory::Others => IconName::ArrowDownToLine,
        },
    }
}

pub fn icon_action_button(
    ui: &mut Ui,
    palette: &MdmPalette,
    icon: IconName,
    tooltip: &str,
    tint: Color32,
) -> egui::Response {
    let enabled = ui.is_enabled();
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), sense);
    let pressed = enabled && resp.is_pointer_button_down_on();
    let hovered = enabled && resp.hovered();

    let bg = if pressed {
        Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), 44)
    } else if hovered {
        Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), 24)
    } else {
        Color32::TRANSPARENT
    };
    let border = if pressed || hovered {
        Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), 95),
        )
    } else {
        Stroke::NONE
    };
    let fg = if !enabled {
        Color32::from_rgba_unmultiplied(
            palette.text_muted.r(),
            palette.text_muted.g(),
            palette.text_muted.b(),
            110,
        )
    } else if hovered || pressed {
        tint
    } else {
        palette.text_secondary
    };

    ui.painter().rect(
        rect,
        CornerRadius::same(7),
        bg,
        border,
        egui::StrokeKind::Middle,
    );
    Icon::new(icon).size(18.0).color(fg).paint_in(ui, rect);
    let resp = if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    };
    resp.on_hover_text(tooltip)
}

pub fn icon_label_button(
    ui: &mut Ui,
    palette: &MdmPalette,
    icon: Option<IconName>,
    label: &str,
    primary: bool,
    height: f32,
) -> egui::Response {
    let enabled = ui.is_enabled();
    let font_id = egui::FontId::proportional(12.5);
    let icon_w = if icon.is_some() { 15.0 + 6.0 } else { 0.0 };
    // Estimate width via a single layout pass with the final fg color resolved after interaction.
    let pre_galley =
        ui.painter()
            .layout_no_wrap(label.to_string(), font_id.clone(), Color32::PLACEHOLDER);
    let text_size = pre_galley.size();
    let desired_w = (text_size.x + icon_w + 24.0).max(if primary { 88.0 } else { 64.0 });
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(desired_w, height), sense);
    let pressed = enabled && resp.is_pointer_button_down_on();
    let hovered = enabled && resp.hovered();

    let (fill, stroke, fg) = if !enabled {
        let dim = Color32::from_rgba_unmultiplied(
            palette.text_muted.r(),
            palette.text_muted.g(),
            palette.text_muted.b(),
            120,
        );
        (palette.bg_input, Stroke::new(1.0, palette.border), dim)
    } else if primary {
        let fill = if pressed {
            Color32::from_rgb(
                palette.accent.r().saturating_sub(24),
                palette.accent.g().saturating_sub(24),
                palette.accent.b().saturating_sub(24),
            )
        } else if hovered {
            Color32::from_rgb(
                palette.accent.r().saturating_add(14),
                palette.accent.g().saturating_add(14),
                palette.accent.b().saturating_add(14),
            )
        } else {
            palette.accent
        };
        (fill, Stroke::NONE, palette.accent_fg)
    } else {
        let fill = if pressed {
            palette.accent_soft
        } else if hovered {
            palette.bg_card_hover
        } else {
            palette.bg_card
        };
        let border = if hovered || pressed {
            palette.accent
        } else {
            palette.border
        };
        (fill, Stroke::new(1.0, border), palette.text_primary)
    };

    ui.painter().rect(
        rect,
        CornerRadius::same(8),
        fill,
        stroke,
        egui::StrokeKind::Middle,
    );

    let total_content_w = icon_w + text_size.x;
    let start_x = rect.center().x - total_content_w * 0.5;
    if let Some(ic) = icon {
        let icon_rect = egui::Rect::from_center_size(
            egui::pos2(start_x + 7.5, rect.center().y),
            vec2(15.0, 15.0),
        );
        Icon::new(ic).size(15.0).color(fg).paint_in(ui, icon_rect);
    }
    let text_pos = egui::pos2(start_x + icon_w, rect.center().y - text_size.y * 0.5);
    ui.painter()
        .text(text_pos, egui::Align2::LEFT_TOP, label, font_id, fg);
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

pub fn primary_button(ui: &mut Ui, palette: &MdmPalette, label: &str) -> egui::Response {
    let clean = label.strip_prefix("+ ").unwrap_or(label);
    let icon = label.starts_with("+ ").then_some(IconName::Plus);
    icon_label_button(ui, palette, icon, clean, true, 32.0)
}

pub fn primary_icon_button(
    ui: &mut Ui,
    palette: &MdmPalette,
    icon: IconName,
    label: &str,
) -> egui::Response {
    icon_label_button(ui, palette, Some(icon), label, true, 32.0)
}

pub fn secondary_button(ui: &mut Ui, palette: &MdmPalette, label: &str) -> egui::Response {
    icon_label_button(ui, palette, None, label, false, 32.0)
}

pub fn secondary_icon_button(
    ui: &mut Ui,
    palette: &MdmPalette,
    icon: IconName,
    label: &str,
) -> egui::Response {
    icon_label_button(ui, palette, Some(icon), label, false, 32.0)
}

pub fn danger_icon_button(
    ui: &mut Ui,
    palette: &MdmPalette,
    icon: IconName,
    label: &str,
) -> egui::Response {
    let enabled = ui.is_enabled();
    let font_id = egui::FontId::proportional(12.5);
    let icon_w = 15.0 + 6.0;
    let pre_galley =
        ui.painter()
            .layout_no_wrap(label.to_string(), font_id.clone(), Color32::PLACEHOLDER);
    let text_size = pre_galley.size();
    let desired_w = (text_size.x + icon_w + 24.0).max(64.0);
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(desired_w, 32.0), sense);
    let pressed = enabled && resp.is_pointer_button_down_on();
    let hovered = enabled && resp.hovered();

    let (fill, border, fg) = if !enabled {
        let dim = Color32::from_rgba_unmultiplied(
            palette.text_muted.r(),
            palette.text_muted.g(),
            palette.text_muted.b(),
            120,
        );
        (palette.bg_input, palette.border, dim)
    } else {
        let alpha = if pressed {
            58
        } else if hovered {
            42
        } else {
            24
        };
        let fill = Color32::from_rgba_unmultiplied(
            palette.danger.r(),
            palette.danger.g(),
            palette.danger.b(),
            alpha,
        );
        (fill, palette.danger, palette.danger)
    };

    ui.painter().rect(
        rect,
        CornerRadius::same(8),
        fill,
        Stroke::new(1.0, border),
        egui::StrokeKind::Middle,
    );

    let total_content_w = icon_w + text_size.x;
    let start_x = rect.center().x - total_content_w * 0.5;
    let icon_rect =
        egui::Rect::from_center_size(egui::pos2(start_x + 7.5, rect.center().y), vec2(15.0, 15.0));
    Icon::new(icon).size(15.0).color(fg).paint_in(ui, icon_rect);
    let text_pos = egui::pos2(start_x + icon_w, rect.center().y - text_size.y * 0.5);
    ui.painter()
        .text(text_pos, egui::Align2::LEFT_TOP, label, font_id, fg);
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

pub fn pill_filter_button(
    ui: &mut Ui,
    palette: &MdmPalette,
    label: &str,
    active: bool,
) -> egui::Response {
    let fill = if active {
        palette.accent_soft
    } else {
        Color32::TRANSPARENT
    };
    let text_color = if active {
        palette.accent
    } else {
        palette.text_secondary
    };
    let stroke = if active {
        Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(
                palette.accent.r(),
                palette.accent.g(),
                palette.accent.b(),
                80,
            ),
        )
    } else {
        Stroke::new(1.0, palette.border)
    };
    let btn = egui::Button::new(RichText::new(label).size(12.0).color(text_color))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(99))
        .min_size(vec2(0.0, 26.0));
    ui.add(btn).on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn empty_state_with_logo(
    ui: &mut Ui,
    palette: &MdmPalette,
    brand_tex: Option<&TextureHandle>,
    title: &str,
    subtitle: &str,
    cta_label: Option<&str>,
) -> bool {
    let mut cta_clicked = false;
    section_card(ui, palette, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(18.0);
            if let Some(tex) = brand_tex {
                ui.add(
                    egui::Image::new((tex.id(), vec2(52.0, 52.0)))
                        .corner_radius(CornerRadius::same(12)),
                );
                ui.add_space(10.0);
            }
            ui.label(
                RichText::new(title)
                    .size(15.0)
                    .strong()
                    .color(palette.text_primary),
            );
            ui.add_space(4.0);
            ui.label(RichText::new(subtitle).size(12.5).color(palette.text_muted));
            if let Some(label) = cta_label {
                ui.add_space(12.0);
                if primary_button(ui, palette, label).clicked() {
                    cta_clicked = true;
                }
            }
            ui.add_space(18.0);
        });
    });
    cta_clicked
}

pub fn task_row_card(
    ui: &mut Ui,
    palette: &MdmPalette,
    task: &DownloadTask,
    selected: bool,
    opts: TaskRowOpts,
    commands: &mut Vec<UiCommand>,
) {
    let compact = opts.compact;
    let status_tint = state_color(task.status, palette);
    let border_color = if selected {
        palette.accent
    } else {
        palette.border
    };
    let resp = Frame::new()
        .fill(if selected {
            palette.bg_card_hover
        } else {
            palette.bg_card
        })
        .stroke(Stroke::new(if selected { 1.3 } else { 1.0 }, border_color))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(14, if compact { 9 } else { 12 }))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                // Clean rounded Lucide category/engine icon tile
                let engine_icon = category_icon(task.category, task.engine);
                let tile_size = if compact { 30.0 } else { 36.0 };
                let (tile_rect, _) =
                    ui.allocate_exact_size(vec2(tile_size, tile_size), egui::Sense::hover());
                ui.painter().rect_filled(
                    tile_rect,
                    CornerRadius::same(9),
                    Color32::from_rgba_unmultiplied(
                        status_tint.r(),
                        status_tint.g(),
                        status_tint.b(),
                        24,
                    ),
                );
                let glyph_size = if compact { 16.0 } else { 19.0 };
                Icon::new(engine_icon)
                    .size(glyph_size)
                    .color(status_tint)
                    .paint_in(ui, tile_rect);

                ui.add_space(6.0);

                // Action buttons laid out first from right_to_left or measured cleanly inside horizontal
                ui.vertical(|ui| {
                    let text_area_width = (ui.available_width() - 156.0).max(160.0);
                    ui.horizontal(|ui| {
                        ui.allocate_ui_with_layout(
                            vec2(text_area_width, 22.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&task.name)
                                            .strong()
                                            .size(if compact { 13.0 } else { 13.5 })
                                            .color(palette.text_primary),
                                    )
                                    .truncate(),
                                );
                                status_badge(ui, task.status.label(), status_tint);
                                if task.file_missing {
                                    status_badge(ui, "File Missing", palette.danger);
                                }
                            },
                        );

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if icon_action_button(
                                ui,
                                palette,
                                IconName::Trash2,
                                "Clear from list",
                                palette.danger,
                            )
                            .clicked()
                            {
                                commands.push(UiCommand::RemoveTask {
                                    id: task.id.clone(),
                                    delete_file: false,
                                });
                            }
                            if icon_action_button(
                                ui,
                                palette,
                                IconName::Info,
                                "Details",
                                palette.info,
                            )
                            .clicked()
                            {
                                commands.push(UiCommand::SelectTaskDetails(task.id.clone()));
                            }
                            if task.status == DownloadState::Completed {
                                if icon_action_button(
                                    ui,
                                    palette,
                                    IconName::FolderOpen,
                                    "Open containing folder",
                                    palette.text_primary,
                                )
                                .clicked()
                                {
                                    commands.push(UiCommand::OpenFolder(task.id.clone()));
                                }
                                if icon_action_button(
                                    ui,
                                    palette,
                                    IconName::File,
                                    "Open file",
                                    palette.success,
                                )
                                .clicked()
                                {
                                    commands.push(UiCommand::OpenFile(task.id.clone()));
                                }
                            }
                            if task.status.can_cancel()
                                && icon_action_button(
                                    ui,
                                    palette,
                                    IconName::X,
                                    "Cancel download",
                                    palette.danger,
                                )
                                .clicked()
                            {
                                commands.push(UiCommand::CancelTask(task.id.clone()));
                            }
                            if task.status.can_pause()
                                && icon_action_button(
                                    ui,
                                    palette,
                                    IconName::Pause,
                                    "Pause",
                                    palette.warning,
                                )
                                .clicked()
                            {
                                commands.push(UiCommand::PauseTask(task.id.clone()));
                            } else if task.status.can_resume()
                                && icon_action_button(
                                    ui,
                                    palette,
                                    IconName::Play,
                                    "Resume / Start",
                                    palette.success,
                                )
                                .clicked()
                            {
                                if task.status == DownloadState::Paused {
                                    commands.push(UiCommand::ResumeTask(task.id.clone()));
                                } else {
                                    commands.push(UiCommand::StartTask(task.id.clone()));
                                }
                            } else if task.status.can_retry()
                                && icon_action_button(
                                    ui,
                                    palette,
                                    IconName::RefreshCw,
                                    "Retry",
                                    palette.accent,
                                )
                                .clicked()
                            {
                                commands.push(UiCommand::RetryTask(task.id.clone()));
                            }
                        });
                    });

                    ui.add_space(if compact { 4.0 } else { 6.0 });
                    let frac = task.progress_fraction();
                    animated_progress_bar(
                        ui,
                        palette,
                        frac,
                        opts.animations_enabled && task.status.is_active(),
                        status_tint,
                        if compact { 4.5 } else { 5.0 },
                    );
                    ui.add_space(if compact { 4.0 } else { 5.0 });

                    ui.horizontal_wrapped(|ui| {
                        let size_str = match task.total_size {
                            Some(tot) => format!(
                                "{} / {} ({:.0}%)",
                                format_bytes(task.downloaded_size),
                                format_bytes(tot),
                                frac * 100.0
                            ),
                            None => format_bytes(task.downloaded_size),
                        };
                        ui.label(
                            RichText::new(size_str)
                                .size(11.5)
                                .color(palette.text_secondary),
                        );
                        ui.label(RichText::new("·").size(11.5).color(palette.text_muted));
                        let dl_tint = if task.speed_bps > 0 {
                            palette.accent
                        } else {
                            palette.text_muted
                        };
                        Icon::new(IconName::ArrowDown)
                            .size(14.0)
                            .color(dl_tint)
                            .paint(ui);
                        ui.label(
                            RichText::new(format_speed(task.speed_bps))
                                .size(11.5)
                                .color(dl_tint),
                        );
                        if task.engine == DownloadEngineKind::Torrent || task.upload_speed_bps > 0 {
                            ui.label(RichText::new("·").size(11.5).color(palette.text_muted));
                            Icon::new(IconName::ArrowUp)
                                .size(14.0)
                                .color(palette.info)
                                .paint(ui);
                            ui.label(
                                RichText::new(format_speed(task.upload_speed_bps))
                                    .size(11.5)
                                    .color(palette.info),
                            );
                        }
                        if task.status.is_active() {
                            ui.label(RichText::new("·").size(11.5).color(palette.text_muted));
                            ui.label(
                                RichText::new(format!("ETA {}", format_eta(task.eta_seconds)))
                                    .size(11.5)
                                    .color(palette.text_secondary),
                            );
                            if task.connections > 1 {
                                ui.label(RichText::new("·").size(11.5).color(palette.text_muted));
                                ui.label(
                                    RichText::new(format!("{} conns", task.connections))
                                        .size(11.5)
                                        .color(palette.text_muted),
                                );
                            }
                        } else {
                            ui.label(RichText::new("·").size(11.5).color(palette.text_muted));
                            ui.label(
                                RichText::new(task.category.label())
                                    .size(11.5)
                                    .color(palette.text_muted),
                            );
                        }
                        if let Some(ref err) = task.error {
                            ui.label(RichText::new("·").size(11.5).color(palette.text_muted));
                            let err_lbl = ui.label(
                                RichText::new(&err.message).size(11.5).color(palette.danger),
                            );
                            if !err.suggested_action.is_empty() {
                                err_lbl.on_hover_text(format!(
                                    "[{}] {}\n\nFix: {}",
                                    err.category.label(),
                                    err.message,
                                    err.suggested_action
                                ));
                            }
                        }
                    });
                });
            });
        })
        .response;

    resp.context_menu(|ui| {
        if task.status.can_resume() && ui.button("Start / Resume").clicked() {
            if task.status == DownloadState::Paused {
                commands.push(UiCommand::ResumeTask(task.id.clone()));
            } else {
                commands.push(UiCommand::StartTask(task.id.clone()));
            }
            ui.close();
        }
        if task.status.can_pause() && ui.button("Pause").clicked() {
            commands.push(UiCommand::PauseTask(task.id.clone()));
            ui.close();
        }
        if task.status.can_retry() && ui.button("Retry").clicked() {
            commands.push(UiCommand::RetryTask(task.id.clone()));
            ui.close();
        }
        if matches!(task.status, DownloadState::Paused | DownloadState::Failed)
            && task.engine != DownloadEngineKind::Torrent
            && ui.button("Refresh URL / Auth...").clicked()
        {
            commands.push(UiCommand::OpenRefreshUrlModal(task.id.clone()));
            ui.close();
        }
        if task.status.can_cancel() && ui.button("Cancel").clicked() {
            commands.push(UiCommand::CancelTask(task.id.clone()));
            ui.close();
        }
        ui.separator();
        if task.status == DownloadState::Completed && ui.button("Open File").clicked() {
            commands.push(UiCommand::OpenFile(task.id.clone()));
            ui.close();
        }
        if ui.button("Open Containing Folder").clicked() {
            commands.push(UiCommand::OpenFolder(task.id.clone()));
            ui.close();
        }
        if ui.button("Copy Source URL").clicked() {
            commands.push(UiCommand::CopyUrl(task.url.clone()));
            ui.close();
        }
        if ui.button("View Details").clicked() {
            commands.push(UiCommand::SelectTaskDetails(task.id.clone()));
            ui.close();
        }
        ui.menu_button("Priority", |ui| {
            for p in [
                Priority::Critical,
                Priority::High,
                Priority::Normal,
                Priority::Low,
            ] {
                if ui.selectable_label(task.priority == p, p.label()).clicked() {
                    commands.push(UiCommand::SetPriority {
                        id: task.id.clone(),
                        priority: p,
                    });
                    ui.close();
                }
            }
        });
        ui.separator();
        if ui.button("Remove from List (Keep File)").clicked() {
            commands.push(UiCommand::RemoveTask {
                id: task.id.clone(),
                delete_file: false,
            });
            ui.close();
        }
        if ui.button("Delete Task and File").clicked() {
            commands.push(UiCommand::RemoveTask {
                id: task.id.clone(),
                delete_file: true,
            });
            ui.close();
        }
    });
}

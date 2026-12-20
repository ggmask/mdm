use egui::{RichText, Ui, vec2};
use mdm_models::{DownloadEngineKind, DownloadState, FileCategory};

use crate::components::{
    TaskRowOpts, UiCommand, danger_icon_button, empty_state_with_logo, pill_filter_button,
    primary_icon_button, secondary_icon_button, status_badge, task_row_card,
};
use crate::icons::{Icon, IconName};
use crate::pages::PageRenderCtx;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListScope {
    All,
    CompletedOnly,
    FailedOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QuickStatusFilter {
    #[default]
    All,
    Active,
    Paused,
    Completed,
    Failed,
}

impl QuickStatusFilter {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Active => "Active",
            Self::Paused => "Paused",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
        }
    }

    pub fn matches(self, state: DownloadState) -> bool {
        match self {
            Self::All => true,
            Self::Active => state.is_active(),
            Self::Paused => matches!(
                state,
                DownloadState::Paused
                    | DownloadState::Pausing
                    | DownloadState::Queued
                    | DownloadState::Pending
            ),
            Self::Completed => state == DownloadState::Completed,
            Self::Failed => matches!(state, DownloadState::Failed | DownloadState::Cancelled),
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct ListFilterState {
    pub search: String,
    pub engine_filter: Option<DownloadEngineKind>,
    pub category_filter: Option<FileCategory>,
    pub status_filter: QuickStatusFilter,
}

pub fn render_downloads_list(
    ui: &mut Ui,
    page: &PageRenderCtx<'_>,
    scope: ListScope,
    filter: &mut ListFilterState,
    commands: &mut Vec<UiCommand>,
) {
    let palette = page.palette;
    let snap = page.snap;
    let selected_task = page.selected_task;
    let brand_tex = page.brand_tex;
    let title = match scope {
        ListScope::All => "All Downloads",
        ListScope::CompletedOnly => "Completed Downloads",
        ListScope::FailedOnly => "Failed Downloads",
    };

    let q = filter.search.trim().to_ascii_lowercase();
    let filtered: Vec<_> = snap
        .tasks
        .iter()
        .filter(|t| match scope {
            ListScope::All => filter.status_filter.matches(t.status),
            ListScope::CompletedOnly => t.status == DownloadState::Completed,
            ListScope::FailedOnly => t.status == DownloadState::Failed,
        })
        .filter(|t| scope != ListScope::All || filter.engine_filter.is_none_or(|e| t.engine == e))
        .filter(|t| filter.category_filter.is_none_or(|c| t.category == c))
        .filter(|t| {
            q.is_empty()
                || t.name.to_ascii_lowercase().contains(&q)
                || t.url.to_ascii_lowercase().contains(&q)
        })
        .collect();

    // Header
    ui.horizontal_wrapped(|ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(title)
                    .size(18.5)
                    .strong()
                    .color(palette.text_primary),
            );
            status_badge(ui, &format!("{}", filtered.len()), palette.accent);
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if primary_icon_button(ui, palette, IconName::Plus, "New Download").clicked() {
                commands.push(UiCommand::OpenAddHttpModal(None));
            }
            if scope == ListScope::All
                && secondary_icon_button(ui, palette, IconName::Trash2, "Clear History")
                    .on_hover_text("Clear all completed, failed, cancelled downloads and history (keeps downloading & queued tasks)")
                    .clicked()
            {
                commands.push(UiCommand::ClearHistory);
            }
            if scope == ListScope::FailedOnly
                && secondary_icon_button(
                    ui,
                    palette,
                    IconName::Trash2,
                    "Clear Failed & Cancelled",
                )
                .on_hover_text("Remove all failed and cancelled downloads and clear their history")
                .clicked()
            {
                commands.push(UiCommand::ClearFailedAndCancelled);
            }
            if scope == ListScope::All {
                let has_active_or_queued = snap.tasks.iter().any(|t| {
                    t.status.is_active()
                        || matches!(t.status, DownloadState::Queued | DownloadState::Pending)
                });
                if has_active_or_queued
                    && danger_icon_button(ui, palette, IconName::X, "Cancel All")
                        .on_hover_text("Cancel all active and queued downloads (keeps paused items)")
                        .clicked()
                {
                    commands.push(UiCommand::CancelAllActive);
                }
                if secondary_icon_button(ui, palette, IconName::Pause, "Pause All").clicked() {
                    commands.push(UiCommand::PauseAll);
                }
                if secondary_icon_button(ui, palette, IconName::Play, "Resume All").clicked() {
                    commands.push(UiCommand::ResumeAll);
                }
            }
        });
    });

    ui.add_space(10.0);

    // Status pills on All Downloads
    if scope == ListScope::All {
        ui.horizontal_wrapped(|ui| {
            for tab in [
                QuickStatusFilter::All,
                QuickStatusFilter::Active,
                QuickStatusFilter::Paused,
                QuickStatusFilter::Completed,
                QuickStatusFilter::Failed,
            ] {
                if pill_filter_button(ui, palette, tab.label(), filter.status_filter == tab)
                    .clicked()
                {
                    filter.status_filter = tab;
                }
            }
        });
        ui.add_space(8.0);
    }

    // Search + Secondary Filters
    ui.horizontal_wrapped(|ui| {
        Icon::new(IconName::Search)
            .size(14.0)
            .color(palette.text_muted)
            .paint(ui);
        let search_w = (ui.available_width() * 0.34).clamp(160.0, 260.0);
        ui.add(
            egui::TextEdit::singleline(&mut filter.search)
                .desired_width(search_w)
                .min_size(vec2(search_w, 26.0))
                .margin(egui::Margin::symmetric(8, 4))
                .hint_text("Search by filename or URL..."),
        );

        Icon::new(IconName::ListFilter)
            .size(15.0)
            .color(palette.text_muted)
            .paint(ui);

        if scope == ListScope::All {
            egui::ComboBox::from_id_salt("list_engine_filter")
                .selected_text(
                    filter
                        .engine_filter
                        .map(|e| e.label())
                        .unwrap_or("All Engines"),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut filter.engine_filter, None, "All Engines");
                    ui.selectable_value(
                        &mut filter.engine_filter,
                        Some(DownloadEngineKind::Http),
                        "HTTP",
                    );
                    ui.selectable_value(
                        &mut filter.engine_filter,
                        Some(DownloadEngineKind::Video),
                        "Video (yt-dlp)",
                    );
                    ui.selectable_value(
                        &mut filter.engine_filter,
                        Some(DownloadEngineKind::Torrent),
                        "Torrent (aria2)",
                    );
                });
        }

        egui::ComboBox::from_id_salt("list_cat_filter")
            .selected_text(
                filter
                    .category_filter
                    .map(|c| c.label())
                    .unwrap_or("All Categories"),
            )
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut filter.category_filter, None, "All Categories");
                for &cat in FileCategory::all() {
                    ui.selectable_value(&mut filter.category_filter, Some(cat), cat.label());
                }
            });

        let has_filters = !q.is_empty()
            || filter.engine_filter.is_some()
            || filter.category_filter.is_some()
            || (scope == ListScope::All && filter.status_filter != QuickStatusFilter::All);
        if has_filters && secondary_icon_button(ui, palette, IconName::RefreshCw, "Reset").clicked()
        {
            filter.search.clear();
            filter.engine_filter = None;
            filter.category_filter = None;
            filter.status_filter = QuickStatusFilter::All;
        }
    });

    ui.add_space(10.0);

    if filtered.is_empty() {
        let (empty_title, empty_sub, cta) = match scope {
            ListScope::All if snap.tasks.is_empty() => (
                "No downloads yet",
                "Click + New Download or drag & drop .torrent / URL files",
                Some("+ New Download"),
            ),
            ListScope::CompletedOnly => (
                "No completed downloads",
                "Finished downloads will appear here with quick Open File and Open Folder actions",
                None,
            ),
            ListScope::FailedOnly => (
                "No failed downloads",
                "Everything is healthy — any failed tasks can be retried or cleared here",
                None,
            ),
            _ => (
                "No matching downloads",
                "Try adjusting your search query, status pill, or category filter",
                None,
            ),
        };
        if empty_state_with_logo(ui, palette, brand_tex, empty_title, empty_sub, cta) {
            commands.push(UiCommand::OpenAddHttpModal(None));
        }
    } else {
        let opts = TaskRowOpts {
            compact: snap.settings.appearance.compact_mode,
            animations_enabled: snap.settings.appearance.animations_enabled,
        };
        egui::ScrollArea::vertical().show(ui, |ui| {
            for task in filtered {
                let is_sel = selected_task == Some(task.id.as_str());
                task_row_card(ui, palette, task, is_sel, opts, commands);
                ui.add_space(8.0);
            }
        });
    }
}

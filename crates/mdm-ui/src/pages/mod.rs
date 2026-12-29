pub mod dashboard_page;
pub mod downloads_list;
pub mod queue_page;
pub mod scheduler_page;
pub mod settings_page;
pub mod tools_page;
pub mod torrents_page;

use egui::TextureHandle;
use mdm_core::ManagerSnapshot;

use crate::icons::IconName;
use crate::theme::MdmPalette;

pub struct PageRenderCtx<'a> {
    pub palette: &'a MdmPalette,
    pub snap: &'a ManagerSnapshot,
    pub selected_task: Option<&'a str>,
    pub brand_tex: Option<&'a TextureHandle>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NavPage {
    Dashboard,
    AllDownloads,
    Directs,
    Websites,
    Torrents,
    Queue,
    Scheduler,
    Completed,
    Failed,
    Tools,
    Settings,
}

impl NavPage {
    pub fn all() -> &'static [Self] {
        &[
            Self::Dashboard,
            Self::AllDownloads,
            Self::Directs,
            Self::Websites,
            Self::Torrents,
            Self::Queue,
            Self::Scheduler,
            Self::Completed,
            Self::Failed,
            Self::Tools,
            Self::Settings,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Dashboard => "Dashboard",
            Self::AllDownloads => "All Downloads",
            Self::Directs => "Directs",
            Self::Websites => "Websites",
            Self::Torrents => "Torrents",
            Self::Queue => "Queue",
            Self::Scheduler => "Scheduler",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
            Self::Tools => "Tools",
            Self::Settings => "Settings",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Dashboard => IconName::LayoutDashboard,
            Self::AllDownloads => IconName::Download,
            Self::Directs => IconName::ArrowDownToLine,
            Self::Websites => IconName::Video,
            Self::Torrents => IconName::Magnet,
            Self::Queue => IconName::ListOrdered,
            Self::Scheduler => IconName::CalendarClock,
            Self::Completed => IconName::CircleCheck,
            Self::Failed => IconName::CircleX,
            Self::Tools => IconName::ListFilter,
            Self::Settings => IconName::Settings,
        }
    }
}

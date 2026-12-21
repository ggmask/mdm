use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use egui::{Color32, Image, Rect, Response, Sense, TextureHandle, TextureOptions, Ui, Vec2};
use resvg::{tiny_skia, usvg};

/// All Lucide-based icon identifiers used across Mask Download Manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconName {
    // Navigation
    LayoutDashboard,
    Download,
    Video,
    ArrowDownToLine,
    Magnet,
    ListOrdered,
    CalendarClock,
    CircleCheck,
    CircleX,
    History,
    Settings,

    // Download actions
    Play,
    Pause,
    X,
    RefreshCw,
    Trash2,
    File,
    FolderOpen,
    Copy,
    Ellipsis,
    Info,
    Search,
    ListFilter,

    // File types
    FileVideo,
    FileAudio,
    FileImage,
    FileText,
    FileArchive,
    AppWindow,
    Folder,

    // Network and status
    ArrowDown,
    ArrowUp,
    Network,
    Wifi,
    WifiOff,
    TriangleAlert,
    LoaderCircle,

    // General controls
    Plus,
    ArrowLeft,
    ArrowRight,
    ChevronDown,
    ChevronUp,
    Menu,
    Pencil,
    Save,
    ExternalLink,
    Clipboard,
    Eye,
    EyeOff,
    Power,
}

impl IconName {
    pub fn all() -> &'static [Self] {
        &[
            Self::LayoutDashboard,
            Self::Download,
            Self::Video,
            Self::ArrowDownToLine,
            Self::Magnet,
            Self::ListOrdered,
            Self::CalendarClock,
            Self::CircleCheck,
            Self::CircleX,
            Self::History,
            Self::Settings,
            Self::Play,
            Self::Pause,
            Self::X,
            Self::RefreshCw,
            Self::Trash2,
            Self::File,
            Self::FolderOpen,
            Self::Copy,
            Self::Ellipsis,
            Self::Info,
            Self::Search,
            Self::ListFilter,
            Self::FileVideo,
            Self::FileAudio,
            Self::FileImage,
            Self::FileText,
            Self::FileArchive,
            Self::AppWindow,
            Self::Folder,
            Self::ArrowDown,
            Self::ArrowUp,
            Self::Network,
            Self::Wifi,
            Self::WifiOff,
            Self::TriangleAlert,
            Self::LoaderCircle,
            Self::Plus,
            Self::ArrowLeft,
            Self::ArrowRight,
            Self::ChevronDown,
            Self::ChevronUp,
            Self::Menu,
            Self::Pencil,
            Self::Save,
            Self::ExternalLink,
            Self::Clipboard,
            Self::Eye,
            Self::EyeOff,
            Self::Power,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::LayoutDashboard => "LayoutDashboard",
            Self::Download => "Download",
            Self::Video => "Video",
            Self::ArrowDownToLine => "ArrowDownToLine",
            Self::Magnet => "Magnet",
            Self::ListOrdered => "ListOrdered",
            Self::CalendarClock => "CalendarClock",
            Self::CircleCheck => "CircleCheck",
            Self::CircleX => "CircleX",
            Self::History => "History",
            Self::Settings => "Settings",
            Self::Play => "Play",
            Self::Pause => "Pause",
            Self::X => "X",
            Self::RefreshCw => "RefreshCw",
            Self::Trash2 => "Trash2",
            Self::File => "File",
            Self::FolderOpen => "FolderOpen",
            Self::Copy => "Copy",
            Self::Ellipsis => "Ellipsis",
            Self::Info => "Info",
            Self::Search => "Search",
            Self::ListFilter => "ListFilter",
            Self::FileVideo => "FileVideo",
            Self::FileAudio => "FileAudio",
            Self::FileImage => "FileImage",
            Self::FileText => "FileText",
            Self::FileArchive => "FileArchive",
            Self::AppWindow => "AppWindow",
            Self::Folder => "Folder",
            Self::ArrowDown => "ArrowDown",
            Self::ArrowUp => "ArrowUp",
            Self::Network => "Network",
            Self::Wifi => "Wifi",
            Self::WifiOff => "WifiOff",
            Self::TriangleAlert => "TriangleAlert",
            Self::LoaderCircle => "LoaderCircle",
            Self::Plus => "Plus",
            Self::ArrowLeft => "ArrowLeft",
            Self::ArrowRight => "ArrowRight",
            Self::ChevronDown => "ChevronDown",
            Self::ChevronUp => "ChevronUp",
            Self::Menu => "Menu",
            Self::Pencil => "Pencil",
            Self::Save => "Save",
            Self::ExternalLink => "ExternalLink",
            Self::Clipboard => "Clipboard",
            Self::Eye => "Eye",
            Self::EyeOff => "EyeOff",
            Self::Power => "Power",
        }
    }

    fn svg_source(self) -> &'static str {
        match self {
            Self::LayoutDashboard => {
                include_str!("../../../assets/icons/lucide/layout-dashboard.svg")
            }
            Self::Download => include_str!("../../../assets/icons/lucide/download.svg"),
            Self::Video => include_str!("../../../assets/icons/lucide/video.svg"),
            Self::ArrowDownToLine => {
                include_str!("../../../assets/icons/lucide/arrow-down-to-line.svg")
            }
            Self::Magnet => include_str!("../../../assets/icons/lucide/magnet.svg"),
            Self::ListOrdered => include_str!("../../../assets/icons/lucide/list-ordered.svg"),
            Self::CalendarClock => include_str!("../../../assets/icons/lucide/calendar-clock.svg"),
            Self::CircleCheck => include_str!("../../../assets/icons/lucide/circle-check.svg"),
            Self::CircleX => include_str!("../../../assets/icons/lucide/circle-x.svg"),
            Self::History => include_str!("../../../assets/icons/lucide/history.svg"),
            Self::Settings => include_str!("../../../assets/icons/lucide/settings.svg"),
            Self::Play => include_str!("../../../assets/icons/lucide/play.svg"),
            Self::Pause => include_str!("../../../assets/icons/lucide/pause.svg"),
            Self::X => include_str!("../../../assets/icons/lucide/x.svg"),
            Self::RefreshCw => include_str!("../../../assets/icons/lucide/refresh-cw.svg"),
            Self::Trash2 => include_str!("../../../assets/icons/lucide/trash-2.svg"),
            Self::File => include_str!("../../../assets/icons/lucide/file.svg"),
            Self::FolderOpen => include_str!("../../../assets/icons/lucide/folder-open.svg"),
            Self::Copy => include_str!("../../../assets/icons/lucide/copy.svg"),
            Self::Ellipsis => include_str!("../../../assets/icons/lucide/ellipsis.svg"),
            Self::Info => include_str!("../../../assets/icons/lucide/info.svg"),
            Self::Search => include_str!("../../../assets/icons/lucide/search.svg"),
            Self::ListFilter => include_str!("../../../assets/icons/lucide/list-filter.svg"),
            Self::FileVideo => include_str!("../../../assets/icons/lucide/file-video.svg"),
            Self::FileAudio => include_str!("../../../assets/icons/lucide/file-audio.svg"),
            Self::FileImage => include_str!("../../../assets/icons/lucide/file-image.svg"),
            Self::FileText => include_str!("../../../assets/icons/lucide/file-text.svg"),
            Self::FileArchive => include_str!("../../../assets/icons/lucide/file-archive.svg"),
            Self::AppWindow => include_str!("../../../assets/icons/lucide/app-window.svg"),
            Self::Folder => include_str!("../../../assets/icons/lucide/folder.svg"),
            Self::ArrowDown => include_str!("../../../assets/icons/lucide/arrow-down.svg"),
            Self::ArrowUp => include_str!("../../../assets/icons/lucide/arrow-up.svg"),
            Self::Network => include_str!("../../../assets/icons/lucide/network.svg"),
            Self::Wifi => include_str!("../../../assets/icons/lucide/wifi.svg"),
            Self::WifiOff => include_str!("../../../assets/icons/lucide/wifi-off.svg"),
            Self::TriangleAlert => include_str!("../../../assets/icons/lucide/triangle-alert.svg"),
            Self::LoaderCircle => include_str!("../../../assets/icons/lucide/loader-circle.svg"),
            Self::Plus => include_str!("../../../assets/icons/lucide/plus.svg"),
            Self::ArrowLeft => include_str!("../../../assets/icons/lucide/arrow-left.svg"),
            Self::ArrowRight => include_str!("../../../assets/icons/lucide/arrow-right.svg"),
            Self::ChevronDown => include_str!("../../../assets/icons/lucide/chevron-down.svg"),
            Self::ChevronUp => include_str!("../../../assets/icons/lucide/chevron-up.svg"),
            Self::Menu => include_str!("../../../assets/icons/lucide/menu.svg"),
            Self::Pencil => include_str!("../../../assets/icons/lucide/pencil.svg"),
            Self::Save => include_str!("../../../assets/icons/lucide/save.svg"),
            Self::ExternalLink => include_str!("../../../assets/icons/lucide/external-link.svg"),
            Self::Clipboard => include_str!("../../../assets/icons/lucide/clipboard.svg"),
            Self::Eye => include_str!("../../../assets/icons/lucide/eye.svg"),
            Self::EyeOff => include_str!("../../../assets/icons/lucide/eye-off.svg"),
            Self::Power => include_str!("../../../assets/icons/lucide/power.svg"),
        }
    }
}

/// Reusable, theme-adaptive, DPI-aware Lucide SVG icon component.
#[derive(Debug, Clone, Copy)]
pub struct Icon {
    pub name: IconName,
    pub size: f32,
    pub color: Color32,
    pub stroke_width: f32,
    pub angle: f32,
}

impl Icon {
    pub fn new(name: IconName) -> Self {
        Self {
            name,
            size: 18.0,
            color: Color32::WHITE,
            stroke_width: 2.0,
            angle: 0.0,
        }
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub fn color(mut self, color: Color32) -> Self {
        self.color = color;
        self
    }

    pub fn stroke_width(mut self, stroke_width: f32) -> Self {
        self.stroke_width = stroke_width;
        self
    }

    pub fn rotate(mut self, radians: f32) -> Self {
        self.angle = radians;
        self
    }

    /// Allocates an exact square slot and renders the Lucide icon centered inside it.
    pub fn paint(self, ui: &mut Ui) -> Response {
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(self.size), Sense::hover());
        self.paint_in(ui, rect);
        resp
    }

    /// Renders the Lucide icon centered within `rect`, preserving its 1:1 aspect ratio.
    pub fn paint_in(self, ui: &Ui, rect: Rect) {
        let side = rect.width().min(rect.height()).min(self.size).max(1.0);
        let draw_rect = Rect::from_center_size(rect.center(), Vec2::splat(side));
        let tex = cached_svg_texture(ui.ctx(), self.name, side, self.stroke_width);
        let mut img = Image::new((tex.id(), draw_rect.size())).tint(self.color);
        if self.angle != 0.0 {
            img = img.rotate(self.angle, Vec2::splat(0.5));
        }
        img.paint_at(ui, draw_rect);
    }

    /// Renders an animated spinning icon (for `IconName::LoaderCircle`), capped at ~20 Hz
    /// to avoid driving high-refresh displays at 144-240 FPS unnecessarily.
    pub fn paint_spinning(self, ui: &mut Ui) -> Response {
        let t = ui.input(|i| i.time) as f32;
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(50));
        self.rotate(t * std::f32::consts::TAU).paint(ui)
    }
}

type IconCacheMap = HashMap<(IconName, u32, u8), TextureHandle>;
static ICON_TEXTURE_CACHE: OnceLock<Mutex<IconCacheMap>> = OnceLock::new();

fn cached_svg_texture(
    ctx: &egui::Context,
    name: IconName,
    logical_size: f32,
    stroke_width: f32,
) -> TextureHandle {
    let ppp = ctx.pixels_per_point().max(1.0);
    // Snap physical pixel resolution into discrete buckets to maximize cache hits
    // across mixed logical sizes and fractional DPI scales.
    let raw_px = (logical_size * ppp).ceil().clamp(16.0, 256.0) as u32;
    let px_size = match raw_px {
        0..=16 => 16,
        17..=20 => 20,
        21..=24 => 24,
        25..=32 => 32,
        33..=48 => 48,
        49..=64 => 64,
        65..=96 => 96,
        97..=128 => 128,
        _ => 256,
    };
    let stroke_tenths = (stroke_width * 10.0).round().clamp(10.0, 40.0) as u8;
    let key = (name, px_size, stroke_tenths);

    let cache_lock = ICON_TEXTURE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    {
        let cache = cache_lock.lock().expect("icon cache lock");
        if let Some(tex) = cache.get(&key) {
            return tex.clone();
        }
    }

    let img = rasterize_white_lucide_svg(name, px_size, stroke_width);
    let tex = ctx.load_texture(
        format!("mdm_lucide_{}_{px_size}_{stroke_tenths}", name.label()),
        img,
        TextureOptions::LINEAR,
    );

    let mut cache = cache_lock.lock().expect("icon cache lock");
    if cache.len() > 128 {
        cache.clear();
    }
    cache.insert(key, tex.clone());
    tex
}

fn rasterize_white_lucide_svg(name: IconName, px_size: u32, stroke_width: f32) -> egui::ColorImage {
    let raw_svg = name
        .svg_source()
        .replace("stroke=\"currentColor\"", "stroke=\"#FFFFFF\"")
        .replace(
            "stroke-width=\"2\"",
            &format!("stroke-width=\"{:.2}\"", stroke_width),
        );

    let mut pixmap = tiny_skia::Pixmap::new(px_size, px_size).expect("valid icon pixmap");
    let opt = usvg::Options::default();
    let resolvers = usvg::Resolvers::default();
    if let Ok(tree) = usvg::Tree::from_str(&raw_svg, &opt, &resolvers) {
        let svg_size = tree.size();
        let sx = px_size as f32 / svg_size.width().max(1.0);
        let sy = px_size as f32 / svg_size.height().max(1.0);
        let scale = sx.min(sy);
        let tx = (px_size as f32 - svg_size.width() * scale) * 0.5;
        let ty = (px_size as f32 - svg_size.height() * scale) * 0.5;
        let transform = tiny_skia::Transform::from_scale(scale, scale).post_translate(tx, ty);
        resvg::render(&tree, transform, &mut pixmap.as_mut());
    }

    // Strokes were rendered in pure #FFFFFF, so every premultiplied pixel `(a, a, a, a)`
    // un-premultiplies cleanly to pure `(255, 255, 255, a)` for crisp color tinting.
    let mut rgba = pixmap.take();
    let (chunks, _) = rgba.as_chunks_mut::<4>();
    for px in chunks {
        if px[3] > 0 {
            px[0] = 255;
            px[1] = 255;
            px[2] = 255;
        }
    }
    egui::ColorImage::from_rgba_unmultiplied([px_size as usize, px_size as usize], &rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_lucide_svgs_parse_and_rasterize_cleanly() {
        assert_eq!(IconName::all().len(), 50);
        for &icon in IconName::all() {
            let svg = icon
                .svg_source()
                .replace("stroke=\"currentColor\"", "stroke=\"#FFFFFF\"");
            let opt = usvg::Options::default();
            let resolvers = usvg::Resolvers::default();
            let tree = usvg::Tree::from_str(&svg, &opt, &resolvers)
                .unwrap_or_else(|e| panic!("Failed to parse SVG for {:?}: {e}", icon));
            assert!(
                tree.size().width() > 0.0 && tree.size().height() > 0.0,
                "Invalid SVG viewBox for {:?}",
                icon
            );
            let img = rasterize_white_lucide_svg(icon, 24, 2.0);
            assert_eq!(img.resolution(), [24, 24]);
            assert!(
                img.pixels().iter().any(|p| p.a() > 0),
                "Icon {:?} rendered empty pixels",
                icon
            );
        }
    }
}

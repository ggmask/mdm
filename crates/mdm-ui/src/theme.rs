use egui::{Color32, CornerRadius, Margin, Stroke, Style, Visuals};
use mdm_models::{AccentColor, AppearanceSettings, ThemeMode};

#[derive(Debug, Clone, Copy)]
pub struct MdmPalette {
    pub dark: bool,
    pub bg_app: Color32,
    pub bg_sidebar: Color32,
    pub bg_card: Color32,
    pub bg_card_hover: Color32,
    pub bg_input: Color32,
    pub border: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub accent_fg: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub danger: Color32,
    pub info: Color32,
}

impl MdmPalette {
    pub fn from_settings(settings: &AppearanceSettings, os_dark: bool) -> Self {
        let dark = match settings.theme {
            ThemeMode::Dark => true,
            ThemeMode::Light => false,
            ThemeMode::System => os_dark,
        };
        let [r, g, b] = settings.accent.rgb();
        let accent = if settings.accent == AccentColor::Emerald && dark {
            // Harmonize with the soft mint-emerald cloud icon (#CFF09E / #507C5C).
            Color32::from_rgb(110, 224, 152)
        } else {
            Color32::from_rgb(r, g, b)
        };
        let accent_soft = Color32::from_rgba_unmultiplied(
            accent.r(),
            accent.g(),
            accent.b(),
            if dark { 32 } else { 24 },
        );
        // Pick black or white foreground based on relative luminance for WCAG contrast.
        let lum = 0.2126 * (accent.r() as f32 / 255.0).powf(2.2)
            + 0.7152 * (accent.g() as f32 / 255.0).powf(2.2)
            + 0.0722 * (accent.b() as f32 / 255.0).powf(2.2);
        let accent_fg = if lum > 0.35 {
            Color32::from_rgb(12, 18, 16)
        } else {
            Color32::WHITE
        };

        if dark {
            Self {
                dark: true,
                bg_app: Color32::from_rgb(11, 13, 16),
                bg_sidebar: Color32::from_rgb(15, 17, 21),
                bg_card: Color32::from_rgb(20, 23, 28),
                bg_card_hover: Color32::from_rgb(26, 30, 37),
                bg_input: Color32::from_rgb(14, 16, 20),
                border: Color32::from_rgb(34, 39, 48),
                text_primary: Color32::from_rgb(237, 240, 245),
                text_secondary: Color32::from_rgb(166, 175, 189),
                text_muted: Color32::from_rgb(112, 121, 136),
                accent,
                accent_soft,
                accent_fg,
                success: Color32::from_rgb(52, 211, 153),
                warning: Color32::from_rgb(251, 191, 36),
                danger: Color32::from_rgb(248, 113, 113),
                info: Color32::from_rgb(96, 165, 250),
            }
        } else {
            Self {
                dark: false,
                bg_app: Color32::from_rgb(248, 249, 251),
                bg_sidebar: Color32::from_rgb(255, 255, 255),
                bg_card: Color32::from_rgb(255, 255, 255),
                bg_card_hover: Color32::from_rgb(243, 245, 248),
                bg_input: Color32::from_rgb(246, 248, 250),
                border: Color32::from_rgb(226, 230, 236),
                text_primary: Color32::from_rgb(15, 23, 42),
                text_secondary: Color32::from_rgb(71, 85, 105),
                text_muted: Color32::from_rgb(118, 128, 142),
                accent,
                accent_soft,
                accent_fg,
                success: Color32::from_rgb(16, 148, 102),
                warning: Color32::from_rgb(217, 119, 6),
                danger: Color32::from_rgb(220, 38, 38),
                info: Color32::from_rgb(37, 99, 235),
            }
        }
    }

    pub fn apply_to_ctx(&self, ctx: &egui::Context, compact: bool) {
        let mut visuals = if self.dark {
            Visuals::dark()
        } else {
            Visuals::light()
        };

        visuals.panel_fill = self.bg_app;
        visuals.window_fill = self.bg_card;
        visuals.extreme_bg_color = self.bg_input;
        visuals.faint_bg_color = self.bg_card;
        visuals.selection.bg_fill = self.accent_soft;
        visuals.selection.stroke = Stroke::new(1.2, self.accent);
        visuals.window_corner_radius = CornerRadius::same(10);
        visuals.menu_corner_radius = CornerRadius::same(7);
        visuals.window_stroke = Stroke::new(1.0, self.border);

        visuals.widgets.noninteractive.bg_fill = self.bg_card;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, self.border);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, self.text_primary);
        visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);

        visuals.widgets.inactive.bg_fill = self.bg_input;
        visuals.widgets.inactive.weak_bg_fill = self.bg_card;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, self.border);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, self.text_primary);
        visuals.widgets.inactive.corner_radius = CornerRadius::same(6);

        visuals.widgets.hovered.bg_fill = self.bg_card_hover;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, self.accent);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.1, self.text_primary);
        visuals.widgets.hovered.corner_radius = CornerRadius::same(6);

        visuals.widgets.active.bg_fill = self.accent_soft;
        visuals.widgets.active.bg_stroke = Stroke::new(1.2, self.accent);
        visuals.widgets.active.fg_stroke = Stroke::new(1.2, self.text_primary);
        visuals.widgets.active.corner_radius = CornerRadius::same(6);

        let mut style = Style {
            visuals,
            ..Default::default()
        };
        style.interaction.selectable_labels = false;
        style
            .text_styles
            .insert(egui::TextStyle::Heading, egui::FontId::proportional(18.0));
        style
            .text_styles
            .insert(egui::TextStyle::Body, egui::FontId::proportional(12.5));
        style
            .text_styles
            .insert(egui::TextStyle::Button, egui::FontId::proportional(12.0));
        style
            .text_styles
            .insert(egui::TextStyle::Small, egui::FontId::proportional(10.5));
        style
            .text_styles
            .insert(egui::TextStyle::Monospace, egui::FontId::monospace(11.0));
        style.spacing.interact_size = egui::vec2(36.0, 24.0);
        style.spacing.scroll.bar_width = 7.0;
        if compact {
            style.spacing.item_spacing = egui::vec2(5.0, 4.0);
            style.spacing.button_padding = egui::vec2(8.0, 4.0);
            style.spacing.window_margin = Margin::same(10);
        } else {
            style.spacing.item_spacing = egui::vec2(6.0, 5.0);
            style.spacing.button_padding = egui::vec2(10.0, 5.0);
            style.spacing.window_margin = Margin::same(12);
        }
        let theme = if self.dark {
            egui::Theme::Dark
        } else {
            egui::Theme::Light
        };
        ctx.set_theme(theme);
        ctx.set_style_of(theme, style);
    }
}

pub fn accent_options() -> &'static [AccentColor] {
    &[
        AccentColor::Cyan,
        AccentColor::Indigo,
        AccentColor::Emerald,
        AccentColor::Amber,
        AccentColor::Rose,
    ]
}

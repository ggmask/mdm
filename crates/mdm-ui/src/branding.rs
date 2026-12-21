use std::borrow::Cow;

use resvg::{tiny_skia, usvg};

const BRAND_SVG_BYTES: &[u8] = include_bytes!("../../../assets/icons/icon.svg");
const BRAND_SVG_DARK_FILL: &str = "#14181F";
const BRAND_SVG_ACCENT_FILL: &str = "#00E5FF";

/// Returns the brand SVG source bytes for the active theme.
/// In dark mode, swaps the dark body (`#14181F`) and cyan visor (`#00E5FF`) fills.
fn brand_svg_bytes(dark: bool) -> Cow<'static, [u8]> {
    if !dark {
        return Cow::Borrowed(BRAND_SVG_BYTES);
    }

    let svg = String::from_utf8_lossy(BRAND_SVG_BYTES);
    const SENTINEL: &str = "__MDM_SWAP_FILL__";
    let swapped = replace_ascii_case_insensitive(&svg, BRAND_SVG_DARK_FILL, SENTINEL);
    let swapped =
        replace_ascii_case_insensitive(&swapped, BRAND_SVG_ACCENT_FILL, BRAND_SVG_DARK_FILL);
    let swapped = swapped.replace(SENTINEL, BRAND_SVG_ACCENT_FILL);
    Cow::Owned(swapped.into_bytes())
}

fn replace_ascii_case_insensitive(input: &str, needle: &str, replacement: &str) -> String {
    let input_lower = input.to_ascii_lowercase();
    let needle_lower = needle.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    while let Some(rel) = input_lower[cursor..].find(&needle_lower) {
        let start = cursor + rel;
        out.push_str(&input[cursor..start]);
        out.push_str(replacement);
        cursor = start + needle.len();
    }
    out.push_str(&input[cursor..]);
    out
}

/// Renders the brand icon SVG to premultiplied RGBA pixels (`size x size`).
fn render_brand_premultiplied_rgba(size: u32, dark: bool) -> Vec<u8> {
    let mut pixmap = tiny_skia::Pixmap::new(size, size).expect("valid icon size");
    let opt = usvg::Options::default();
    let resolvers = usvg::Resolvers::default();
    let svg_bytes = brand_svg_bytes(dark);
    if let Ok(tree) = usvg::Tree::from_data(&svg_bytes, &opt, &resolvers) {
        let svg_size = tree.size();
        let sx = size as f32 / svg_size.width().max(1.0);
        let sy = size as f32 / svg_size.height().max(1.0);
        let scale = sx.min(sy);
        let tx = (size as f32 - svg_size.width() * scale) * 0.5;
        let ty = (size as f32 - svg_size.height() * scale) * 0.5;
        let transform = tiny_skia::Transform::from_scale(scale, scale).post_translate(tx, ty);
        resvg::render(&tree, transform, &mut pixmap.as_mut());
    }
    pixmap.take()
}

/// Renders `assets/icons/icon.svg` (light variant) to un-premultiplied RGBA pixels.
pub fn render_brand_icon_rgba(size: u32) -> Vec<u8> {
    render_brand_icon_rgba_for_theme(size, false)
}

/// Renders `assets/icons/icon.svg` to un-premultiplied RGBA pixels for Win32 window & tray icons.
/// When `dark` is `true`, swaps `#14181F` and `#00E5FF` for dark-mode contrast.
pub fn render_brand_icon_rgba_for_theme(size: u32, dark: bool) -> Vec<u8> {
    let mut rgba = render_brand_premultiplied_rgba(size, dark);
    let (chunks, _) = rgba.as_chunks_mut::<4>();
    for px in chunks {
        let a = px[3] as f32 / 255.0;
        if a > 0.0 && px[3] < 255 {
            px[0] = ((px[0] as f32 / a).round()).clamp(0.0, 255.0) as u8;
            px[1] = ((px[1] as f32 / a).round()).clamp(0.0, 255.0) as u8;
            px[2] = ((px[2] as f32 / a).round()).clamp(0.0, 255.0) as u8;
        }
    }
    rgba
}

/// Builds an `egui::ColorImage` directly from `assets/icons/icon.svg` (light variant).
pub fn brand_color_image(size: u32) -> egui::ColorImage {
    brand_color_image_for_theme(size, false)
}

/// Builds an `egui::ColorImage` from `assets/icons/icon.svg` for the given theme polarity.
pub fn brand_color_image_for_theme(size: u32, dark: bool) -> egui::ColorImage {
    let rgba = render_brand_icon_rgba_for_theme(size, dark);
    egui::ColorImage::from_rgba_unmultiplied([size as usize, size as usize], &rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel_at(rgba: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let idx = ((y * size + x) * 4) as usize;
        [rgba[idx], rgba[idx + 1], rgba[idx + 2], rgba[idx + 3]]
    }

    #[test]
    fn dark_variant_swaps_dark_and_cyan_fills() {
        let light_svg = String::from_utf8(brand_svg_bytes(false).into_owned()).unwrap();
        let dark_svg = String::from_utf8(brand_svg_bytes(true).into_owned()).unwrap();

        assert!(light_svg.contains("id=\"visor\" fill=\"#00E5FF\""));
        assert!(light_svg.contains("id=\"brow\" fill=\"#14181F\""));

        assert!(dark_svg.contains("id=\"visor\" fill=\"#14181F\""));
        assert!(dark_svg.contains("id=\"brow\" fill=\"#00E5FF\""));
        assert!(dark_svg.contains("id=\"left-wing\" fill=\"#00E5FF\""));
        assert!(dark_svg.contains("id=\"right-wing\" fill=\"#00E5FF\""));
        assert!(dark_svg.contains("id=\"download-arrow\" fill=\"#00E5FF\""));

        let size = 64_u32;
        let light_px = render_brand_icon_rgba_for_theme(size, false);
        let dark_px = render_brand_icon_rgba_for_theme(size, true);

        // Visor center (~256, 200 in 512x512 -> ~32, 25 in 64x64)
        let light_visor = pixel_at(&light_px, size, 32, 25);
        let dark_visor = pixel_at(&dark_px, size, 32, 25);
        assert_eq!(light_visor, [0x00, 0xE5, 0xFF, 0xFF]);
        assert_eq!(dark_visor, [0x14, 0x18, 0x1F, 0xFF]);

        // Download arrow shaft (~256, 330 in 512x512 -> ~32, 41 in 64x64)
        let light_arrow = pixel_at(&light_px, size, 32, 41);
        let dark_arrow = pixel_at(&dark_px, size, 32, 41);
        assert_eq!(light_arrow, [0x14, 0x18, 0x1F, 0xFF]);
        assert_eq!(dark_arrow, [0x00, 0xE5, 0xFF, 0xFF]);
    }
}

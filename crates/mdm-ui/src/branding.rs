use resvg::{tiny_skia, usvg};

const BRAND_SVG_BYTES: &[u8] = include_bytes!("../../../assets/icons/icon.svg");

/// Renders `assets/icons/icon.svg` to premultiplied RGBA pixels (`size x size`).
pub fn render_brand_premultiplied_rgba(size: u32) -> Vec<u8> {
    let mut pixmap = tiny_skia::Pixmap::new(size, size).expect("valid icon size");
    let opt = usvg::Options::default();
    let resolvers = usvg::Resolvers::default();
    if let Ok(tree) = usvg::Tree::from_data(BRAND_SVG_BYTES, &opt, &resolvers) {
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

/// Renders `assets/icons/icon.svg` to un-premultiplied RGBA pixels for Win32 window & tray icons.
pub fn render_brand_icon_rgba(size: u32) -> Vec<u8> {
    let mut rgba = render_brand_premultiplied_rgba(size);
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

/// Builds an `egui::ColorImage` directly from `assets/icons/icon.svg`.
pub fn brand_color_image(size: u32) -> egui::ColorImage {
    let rgba = render_brand_icon_rgba(size);
    egui::ColorImage::from_rgba_unmultiplied([size as usize, size as usize], &rgba)
}

use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use gpui::{RenderImage, Window};
use zeroize::Zeroizing;

#[derive(Default)]
pub(super) struct PreviewImageCache {
    key: Zeroizing<String>,
    image: Option<(u32, u32, Arc<RenderImage>)>,
}

impl PreviewImageCache {
    pub(super) fn purge(&mut self, window: &mut Window) {
        self.key.zeroize();
        self.key.clear();
        if let Some((_, _, render)) = self.image.take() {
            let _ = window.drop_image(render);
        }
    }

    fn get_or_decode(
        &mut self,
        thumb_line: &str,
        window: &mut Window,
    ) -> Option<(u32, u32, Arc<RenderImage>)> {
        if self.key.as_str() == thumb_line {
            return self.image.clone();
        }
        self.purge(window);
        let decoded = decode_jpeg_thumb(thumb_line)?;
        self.key = Zeroizing::new(thumb_line.to_owned());
        self.image = Some(decoded.clone());
        Some(decoded)
    }
}

fn decode_jpeg_thumb(thumb_line: &str) -> Option<(u32, u32, Arc<RenderImage>)> {
    let rest = thumb_line.strip_prefix("J:")?;
    let mut parts = rest.splitn(3, ':');
    let w = parts.next()?.parse::<u32>().ok()?;
    let h = parts.next()?.parse::<u32>().ok()?;
    if !(1..=512).contains(&w) || !(1..=512).contains(&h) {
        return None;
    }
    let jpeg_bytes = Zeroizing::new(STANDARD.decode(parts.next()?).ok()?);
    let mut reader = image::ImageReader::with_format(
        std::io::Cursor::new(&*jpeg_bytes),
        image::ImageFormat::Jpeg,
    );
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(512);
    limits.max_image_height = Some(512);
    limits.max_alloc = Some(4 * 1024 * 1024);
    reader.limits(limits);
    let rgba = reader.decode().ok()?.into_rgba8();
    let (rw, rh) = rgba.dimensions();
    let mut bgra = Vec::with_capacity((rw * rh * 4) as usize);
    for px in rgba.as_raw().chunks_exact(4) {
        bgra.push(px[2]); // B
        bgra.push(px[1]); // G
        bgra.push(px[0]); // R
        bgra.push(px[3]); // A
    }
    let buf = image::RgbaImage::from_raw(rw, rh, bgra)?;
    let render = Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(
        buf
    )]));
    Some((w, h, render))
}

/// Legacy fallback for 24x24 raw RGB thumbnails stored before JPEG preview encoding.
fn legacy_thumbnail(data: &str) -> Option<impl IntoElement> {
    let mut parts = data.split(':');
    let w = parts.next()?.parse::<usize>().ok()?;
    let h = parts.next()?.parse::<usize>().ok()?;
    if !(1..=24).contains(&w) || !(1..=24).contains(&h) {
        return None;
    }
    let rgb_data = Zeroizing::new(STANDARD.decode(parts.next()?).ok()?);
    if rgb_data.len() != 3 * w * h {
        return None;
    }
    Some(
        gpui::canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                for (i, p) in rgb_data.chunks_exact(3).enumerate() {
                    let color = u32::from_be_bytes([0, p[0], p[1], p[2]]);
                    let pos = gpui::point(
                        bounds.origin.x + px((i % w * 10) as f32),
                        bounds.origin.y + px((i / w * 10) as f32),
                    );
                    window.paint_quad(gpui::fill(
                        Bounds::new(pos, size(px(10.), px(10.))),
                        rgb(color),
                    ));
                }
            },
        )
        .flex_shrink_0()
        .w(px(240.))
        .h(px(240.)),
    )
}

fn ocr_snippet(value: &str) -> Option<&str> {
    if !value.starts_with("\0PNG ") {
        return None;
    }
    value
        .split('\n')
        .nth(2)
        .and_then(|line| line.strip_prefix("OCR:"))
        .filter(|s| !s.is_empty())
}

pub(super) fn pane(
    pane: &cast_protocol::DetailPane,
    cache: &mut PreviewImageCache,
    window: &mut Window,
) -> gpui::Div {
    let value = &pane.markdown;
    let mut col = div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(286.))
        .p(px(16.))
        .gap(px(10.))
        .overflow_hidden()
        .text_sm();
    for m in &pane.metadata {
        col = col.child(m.value.clone());
    }
    if value.starts_with("\0PNG ") {
        col = col.child(
            value
                .lines()
                .next()
                .unwrap_or("")
                .trim_start_matches('\0')
                .to_owned(),
        );
        if let Some(thumb_line) = value.split('\n').nth(1) {
            if let Some((w, h, render)) = cache.get_or_decode(thumb_line, window) {
                let max_w = 254.0f32;
                let max_h = 200.0f32;
                let scale = (max_w / w as f32).min(max_h / h as f32).min(1.0);
                let disp_w = (w as f32 * scale).max(16.0);
                let disp_h = (h as f32 * scale).max(16.0);
                col = col.child(
                    img(render)
                        .w(px(disp_w))
                        .h(px(disp_h))
                        .rounded(px(6.0))
                        .flex_shrink_0(),
                );
            } else if let Some(thumb) = legacy_thumbnail(thumb_line) {
                col = col.child(thumb);
            }
        }
        if let Some(ocr) = ocr_snippet(value) {
            col = col.child(
                div()
                    .id("clipboard-ocr-text")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .text_xs()
                    .text_color(rgb(0x94a3b8))
                    .child(ocr.to_owned()),
            );
        }
    } else {
        cache.purge(window);
        col = col.child(div().font_family("monospace").child(value.clone()));
    }
    col
}

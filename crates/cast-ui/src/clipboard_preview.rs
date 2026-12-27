use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

/// Paint directly from the bounded pixel buffer, bypassing GPUI's shared image cache.
fn thumbnail(value: &str) -> Option<impl IntoElement> {
    let (_, data) = value.strip_prefix("\0PNG ")?.split_once('\n')?;
    let mut parts = data.split(':');
    let w = parts.next()?.parse::<usize>().ok()?;
    let h = parts.next()?.parse::<usize>().ok()?;
    if !(1..=24).contains(&w) || !(1..=24).contains(&h) {
        return None;
    }
    let rgb_data = zeroize::Zeroizing::new(STANDARD.decode(parts.next()?).ok()?);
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
        .w(px(240.))
        .h(px(240.)),
    )
}

pub(super) fn pane(pane: &cast_protocol::DetailPane) -> gpui::Div {
    let value = &pane.markdown;
    let mut col = div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(286.))
        .p(px(16.))
        .gap(px(12.))
        .overflow_hidden()
        .text_sm();
    for m in &pane.metadata {
        col = col.child(m.value.clone());
    }
    if let Some(thumb) = thumbnail(value) {
        col = col
            .child(
                value
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim_start_matches('\0')
                    .to_owned(),
            )
            .child(thumb);
    } else if value.starts_with("\0PNG ") {
        col = col.child(
            value
                .lines()
                .next()
                .unwrap_or("")
                .trim_start_matches('\0')
                .to_owned(),
        );
    } else {
        col = col.child(div().font_family("monospace").child(value.clone()));
    }
    col
}

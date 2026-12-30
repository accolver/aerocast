//! Multi-layer official brand marks rendered via GPUI's monochrome SVG mask painter.
//!
//! GPUI paints each SVG with a single `Hsla` color, so multi-color marks are split
//! into aligned `24×24` SVG layers stacked in exact painter's order.

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px, rgb, svg};

macro_rules! brand_svg {
    ($body:literal) => {
        concat!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">"##,
            $body,
            "</svg>"
        )
        .as_bytes()
    };
}

/// All embedded brand SVG layers `(asset_path, svg_bytes)` served by `IconAssets`.
pub(crate) const ASSETS: &[(&str, &[u8])] = &[
    // Google "G"
    (
        "brands/google-blue.svg",
        brand_svg!(r##"<path fill="#4285F4" d="M22.56 12.25c0-.78-.07-1.53-.2-2.25H12v4.26h5.92a5.06 5.06 0 0 1-2.2 3.32v2.77h3.57c2.08-1.92 3.28-4.74 3.28-8.1z"/>"##),
    ),
    (
        "brands/google-green.svg",
        brand_svg!(r##"<path fill="#34A853" d="M12 23c2.97 0 5.46-.98 7.28-2.66l-3.57-2.77c-.98.66-2.23 1.06-3.71 1.06-2.86 0-5.29-1.93-6.16-4.53H2.18v2.84C3.99 20.53 7.7 23 12 23z"/>"##),
    ),
    (
        "brands/google-yellow.svg",
        brand_svg!(r##"<path fill="#FBBC05" d="M5.84 14.09c-.22-.66-.35-1.36-.35-2.09s.13-1.43.35-2.09V7.07H2.18C1.43 8.55 1 10.22 1 12s.43 3.45 1.18 4.93l3.66-2.84z"/>"##),
    ),
    (
        "brands/google-red.svg",
        brand_svg!(r##"<path fill="#EA4335" d="M12 5.38c1.62 0 3.06.56 4.21 1.64l3.15-3.15C17.45 2.09 14.97 1 12 1 7.7 1 3.99 3.47 2.18 7.07l3.66 2.84c.87-2.6 3.3-4.53 6.16-4.53z"/>"##),
    ),
    // Google Calendar (31)
    (
        "brands/gcal-white.svg",
        brand_svg!(r##"<rect x="6" y="6" width="12" height="12" fill="#FFFFFF"/>"##),
    ),
    (
        "brands/gcal-blue.svg",
        brand_svg!(r##"<path fill="#4285F4" d="M18 6V3.5A1.5 1.5 0 0 0 16.5 2h-13A1.5 1.5 0 0 0 2 3.5v13A1.5 1.5 0 0 0 3.5 18H6V6z"/>"##),
    ),
    (
        "brands/gcal-blue-dark.svg",
        brand_svg!(r##"<path fill="#1967D2" d="M18 2h-1.5v4H18zM6 18v-1.5H2V18z"/>"##),
    ),
    (
        "brands/gcal-yellow.svg",
        brand_svg!(r##"<rect x="18" y="6" width="4" height="12" fill="#FBBC04"/>"##),
    ),
    (
        "brands/gcal-green.svg",
        brand_svg!(r##"<rect x="6" y="18" width="12" height="4" fill="#34A853"/>"##),
    ),
    (
        "brands/gcal-red.svg",
        brand_svg!(r##"<path fill="#EA4335" d="M22 18h-4v4l4-4z"/>"##),
    ),
    (
        "brands/gcal-31.svg",
        brand_svg!(r##"<path fill="#1A73E8" d="M8.5 10.6c0-.8.6-1.4 1.6-1.4 1 0 1.6.5 1.6 1.3 0 .6-.3 1-.9 1.2v.1c.7.2 1.1.7 1.1 1.4 0 .9-.7 1.6-1.8 1.6-1.1 0-1.8-.6-1.8-1.5h1c0 .4.3.7.8.7.5 0 .8-.3.8-.8 0-.5-.4-.8-1-.8h-.3v-.8h.3c.5 0 .9-.3.9-.7 0-.4-.3-.6-.7-.6-.4 0-.7.2-.7.6h-.9zm5.9 4.1v-4.2l-1 .7V10.2l1.2-.8h.9v5.3h-1.1z"/>"##),
    ),
    // Gmail
    (
        "brands/gmail-blue.svg",
        brand_svg!(r##"<path fill="#4285F4" d="M2 8.2V18a1.5 1.5 0 0 0 1.5 1.5H6v-7.8L2 8.2z"/>"##),
    ),
    (
        "brands/gmail-green.svg",
        brand_svg!(r##"<path fill="#34A853" d="M22 8.2V18a1.5 1.5 0 0 1-1.5 1.5H18v-7.8l4-3.5z"/>"##),
    ),
    (
        "brands/gmail-red.svg",
        brand_svg!(r##"<path fill="#EA4335" d="M6 11.7l6 4.5 6-4.5V6.6l-6 4.5-6-4.5v5.1z"/>"##),
    ),
    (
        "brands/gmail-darkred.svg",
        brand_svg!(r##"<path fill="#C5221F" d="M2 6.5v1.7l4 3.5V6.6L4.6 5.5A1.6 1.6 0 0 0 2 6.5z"/>"##),
    ),
    (
        "brands/gmail-yellow.svg",
        brand_svg!(r##"<path fill="#FBBC04" d="M22 6.5v1.7l-4 3.5V6.6l1.4-1.1A1.6 1.6 0 0 1 22 6.5z"/>"##),
    ),
    // Google Drive
    (
        "brands/drive-green.svg",
        brand_svg!(r##"<path fill="#00AC47" d="M8.6 3L2 14.5l3.3 5.5 6.6-11.5L8.6 3z"/>"##),
    ),
    (
        "brands/drive-yellow.svg",
        brand_svg!(r##"<path fill="#FFBA00" d="M15.4 3H8.6l6.6 11.5H22L15.4 3z"/>"##),
    ),
    (
        "brands/drive-blue.svg",
        brand_svg!(r##"<path fill="#2684FC" d="M8.7 14.5L5.3 20h13.4l3.3-5.5H8.7z"/>"##),
    ),
    // Google Tasks
    (
        "brands/gtasks-bg.svg",
        brand_svg!(r##"<circle cx="12" cy="12" r="10.5" fill="#4285F4"/>"##),
    ),
    (
        "brands/gtasks-check.svg",
        brand_svg!(r##"<path fill="none" stroke="#FFFFFF" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round" d="M7.5 12.2l3.1 3.1 6.4-6.4"/>"##),
    ),
    // Google Meet
    (
        "brands/gmeet-green.svg",
        brand_svg!(r##"<path fill="#00AC47" d="M13 12v5.5H5.5V12H13z"/>"##),
    ),
    (
        "brands/gmeet-yellow.svg",
        brand_svg!(r##"<path fill="#FFBA00" d="M13 6.5V12H5.5V9.5L8.5 6.5H13z"/>"##),
    ),
    (
        "brands/gmeet-red.svg",
        brand_svg!(r##"<path fill="#EA4335" d="M8.5 6.5v3h-3L8.5 6.5z"/>"##),
    ),
    (
        "brands/gmeet-blue.svg",
        brand_svg!(r##"<path fill="#2684FC" d="M13 12v5.5H5.5A1.5 1.5 0 0 1 4 16v-4h9z"/>"##),
    ),
    (
        "brands/gmeet-cam.svg",
        brand_svg!(r##"<path fill="#00832D" d="M13 6.5h2a1.5 1.5 0 0 1 1.5 1.5v8a1.5 1.5 0 0 1-1.5 1.5h-2v-11zM17 10l4.2-3.2c.5-.4 1.3 0 1.3.7v9c0 .7-.8 1.1-1.3.7L17 14v-4z"/>"##),
    ),
    // YouTube
    (
        "brands/youtube-red.svg",
        brand_svg!(r##"<rect x="1.5" y="4.5" width="21" height="15" rx="4.2" fill="#FF0000"/>"##),
    ),
    (
        "brands/youtube-play.svg",
        brand_svg!(r##"<path fill="#FFFFFF" d="M10 9.1l5.2 2.9L10 14.9V9.1z"/>"##),
    ),
    // Microsoft 4-square
    (
        "brands/ms-red.svg",
        brand_svg!(r##"<rect x="2" y="2" width="9.2" height="9.2" fill="#F25022"/>"##),
    ),
    (
        "brands/ms-green.svg",
        brand_svg!(r##"<rect x="12.8" y="2" width="9.2" height="9.2" fill="#7FBA00"/>"##),
    ),
    (
        "brands/ms-blue.svg",
        brand_svg!(r##"<rect x="2" y="12.8" width="9.2" height="9.2" fill="#00A4EF"/>"##),
    ),
    (
        "brands/ms-yellow.svg",
        brand_svg!(r##"<rect x="12.8" y="12.8" width="9.2" height="9.2" fill="#FFB900"/>"##),
    ),
    // Outlook
    (
        "brands/outlook-env.svg",
        brand_svg!(r##"<rect x="9" y="5" width="13" height="14" rx="2" fill="#0364B8"/>"##),
    ),
    (
        "brands/outlook-flap.svg",
        brand_svg!(r##"<path fill="#28A8EA" d="M9 11.5l6.5 4.2 6.5-4.2V7a2 2 0 0 0-2-2H11a2 2 0 0 0-2 2v4.5z"/>"##),
    ),
    (
        "brands/outlook-tile.svg",
        brand_svg!(r##"<rect x="2" y="7" width="10.5" height="10.5" rx="1.8" fill="#0078D4"/>"##),
    ),
    (
        "brands/outlook-o.svg",
        brand_svg!(r##"<circle cx="7.25" cy="12.25" r="2.7" fill="none" stroke="#FFFFFF" stroke-width="1.6"/>"##),
    ),
    // Microsoft Teams
    (
        "brands/teams-back.svg",
        brand_svg!(r##"<rect x="9" y="6" width="13" height="12" rx="2" fill="#5059C9"/><circle cx="17.5" cy="4.2" r="2" fill="#5059C9"/>"##),
    ),
    (
        "brands/teams-tile.svg",
        brand_svg!(r##"<rect x="2" y="7" width="10.5" height="10.5" rx="1.8" fill="#7B83EB"/>"##),
    ),
    (
        "brands/teams-t.svg",
        brand_svg!(r##"<path fill="#FFFFFF" d="M4.8 10h4.9v1.3H8v3.9H6.5v-3.9H4.8V10z"/>"##),
    ),
    // OneDrive
    (
        "brands/onedrive-dark.svg",
        brand_svg!(r##"<path fill="#0364B8" d="M6.8 18h10.8a3.8 3.8 0 0 0 .9-7.5A5.5 5.5 0 0 0 7.7 9.1 4.5 4.5 0 0 0 6.8 18z"/>"##),
    ),
    (
        "brands/onedrive-light.svg",
        brand_svg!(r##"<path fill="#28A8EA" d="M6.8 18h10.8a3.8 3.8 0 0 0 3.2-1.8L12.5 11.4 4.1 17a4.5 4.5 0 0 0 2.7 1z"/>"##),
    ),
    // OneNote
    (
        "brands/onenote-back.svg",
        brand_svg!(r##"<rect x="9" y="4" width="13" height="16" rx="2" fill="#B7472A"/>"##),
    ),
    (
        "brands/onenote-tile.svg",
        brand_svg!(r##"<rect x="2" y="7" width="10.5" height="10.5" rx="1.8" fill="#7719AA"/>"##),
    ),
    (
        "brands/onenote-n.svg",
        brand_svg!(r##"<path fill="#FFFFFF" d="M5 15v-5.6h1.3l2.1 3.3V9.4h1.3V15H8.5l-2.2-3.4V15H5z"/>"##),
    ),
    // SharePoint
    (
        "brands/sp-back.svg",
        brand_svg!(r##"<circle cx="15" cy="9" r="6" fill="#038387"/><circle cx="16.5" cy="16" r="4.5" fill="#1A9BA1"/>"##),
    ),
    (
        "brands/sp-tile.svg",
        brand_svg!(r##"<rect x="2" y="7" width="10.5" height="10.5" rx="1.8" fill="#036C70"/>"##),
    ),
    (
        "brands/sp-s.svg",
        brand_svg!(r##"<path fill="#FFFFFF" d="M5.2 13.7c.4.4 1.1.7 1.9.7.9 0 1.4-.4 1.4-.9 0-.5-.4-.8-1.4-1.1-1.3-.3-2.2-.8-2.2-1.9 0-1.1 1-1.9 2.5-1.9.9 0 1.6.2 2.1.6l-.6 1.1c-.4-.3-.9-.5-1.5-.5-.7 0-1.2.3-1.2.8 0 .5.4.7 1.4 1 1.4.3 2.2.9 2.2 2 0 1.2-1 2.1-2.7 2.1-1 0-1.9-.3-2.4-.8l.5-1.2z"/>"##),
    ),
    // Microsoft To Do
    (
        "brands/todo-dark.svg",
        brand_svg!(r##"<path fill="#1E5EA8" d="M4.3 11.4l4.5 4.5-2.6 2.6-4.5-4.5a1.8 1.8 0 0 1 0-2.6l2.6 0z"/>"##),
    ),
    (
        "brands/todo-light.svg",
        brand_svg!(r##"<path fill="#3F9DF3" d="M19.7 5.9a1.8 1.8 0 0 1 2.6 2.6l-11 11a1.8 1.8 0 0 1-2.6 0L6.2 17l13.5-11.1z"/>"##),
    ),
    // Spotify
    (
        "brands/spotify-green.svg",
        brand_svg!(r##"<circle cx="12" cy="12" r="10.5" fill="#1DB954"/>"##),
    ),
    (
        "brands/spotify-waves.svg",
        brand_svg!(r##"<path fill="none" stroke="#191414" stroke-width="1.8" stroke-linecap="round" d="M6.8 9.2c3.5-1 7.2-.8 10.6.8M7.5 12.6c2.9-.8 6-.6 8.8.7M8.3 15.8c2.3-.6 4.7-.5 6.9.5"/>"##),
    ),
];

/// Returns the stacked `(asset_path, color_hex)` layers for a `brand-*` symbol name.
pub(crate) fn layers(name: &str) -> Option<&'static [(&'static str, u32)]> {
    Some(match name {
        "brand-google" => &[
            ("brands/google-blue.svg", 0x4285F4),
            ("brands/google-green.svg", 0x34A853),
            ("brands/google-yellow.svg", 0xFBBC05),
            ("brands/google-red.svg", 0xEA4335),
        ],
        "brand-google-calendar" => &[
            ("brands/gcal-white.svg", 0xFFFFFF),
            ("brands/gcal-blue.svg", 0x4285F4),
            ("brands/gcal-blue-dark.svg", 0x1967D2),
            ("brands/gcal-yellow.svg", 0xFBBC04),
            ("brands/gcal-green.svg", 0x34A853),
            ("brands/gcal-red.svg", 0xEA4335),
            ("brands/gcal-31.svg", 0x1A73E8),
        ],
        "brand-gmail" => &[
            ("brands/gmail-blue.svg", 0x4285F4),
            ("brands/gmail-green.svg", 0x34A853),
            ("brands/gmail-red.svg", 0xEA4335),
            ("brands/gmail-darkred.svg", 0xC5221F),
            ("brands/gmail-yellow.svg", 0xFBBC04),
        ],
        "brand-google-drive" => &[
            ("brands/drive-green.svg", 0x00AC47),
            ("brands/drive-yellow.svg", 0xFFBA00),
            ("brands/drive-blue.svg", 0x2684FC),
        ],
        "brand-google-tasks" => &[
            ("brands/gtasks-bg.svg", 0x4285F4),
            ("brands/gtasks-check.svg", 0xFFFFFF),
        ],
        "brand-google-meet" => &[
            ("brands/gmeet-green.svg", 0x00AC47),
            ("brands/gmeet-yellow.svg", 0xFFBA00),
            ("brands/gmeet-red.svg", 0xEA4335),
            ("brands/gmeet-blue.svg", 0x2684FC),
            ("brands/gmeet-cam.svg", 0x00832D),
        ],
        "brand-youtube" => &[
            ("brands/youtube-red.svg", 0xFF0000),
            ("brands/youtube-play.svg", 0xFFFFFF),
        ],
        "brand-microsoft" => &[
            ("brands/ms-red.svg", 0xF25022),
            ("brands/ms-green.svg", 0x7FBA00),
            ("brands/ms-blue.svg", 0x00A4EF),
            ("brands/ms-yellow.svg", 0xFFB900),
        ],
        "brand-outlook" => &[
            ("brands/outlook-env.svg", 0x0364B8),
            ("brands/outlook-flap.svg", 0x28A8EA),
            ("brands/outlook-tile.svg", 0x0078D4),
            ("brands/outlook-o.svg", 0xFFFFFF),
        ],
        "brand-teams" => &[
            ("brands/teams-back.svg", 0x5059C9),
            ("brands/teams-tile.svg", 0x7B83EB),
            ("brands/teams-t.svg", 0xFFFFFF),
        ],
        "brand-onedrive" => &[
            ("brands/onedrive-dark.svg", 0x0364B8),
            ("brands/onedrive-light.svg", 0x28A8EA),
        ],
        "brand-onenote" => &[
            ("brands/onenote-back.svg", 0xB7472A),
            ("brands/onenote-tile.svg", 0x7719AA),
            ("brands/onenote-n.svg", 0xFFFFFF),
        ],
        "brand-sharepoint" => &[
            ("brands/sp-back.svg", 0x038387),
            ("brands/sp-tile.svg", 0x036C70),
            ("brands/sp-s.svg", 0xFFFFFF),
        ],
        "brand-todo" => &[
            ("brands/todo-dark.svg", 0x1E5EA8),
            ("brands/todo-light.svg", 0x3F9DF3),
        ],
        "brand-spotify" => &[
            ("brands/spotify-green.svg", 0x1DB954),
            ("brands/spotify-waves.svg", 0x191414),
        ],
        _ => return None,
    })
}

/// Renders a stacked multi-color brand icon at `size_px`.
pub(crate) fn render(name: &str, size_px: f32) -> Option<AnyElement> {
    let stack = layers(name)?;
    let mut el = div()
        .relative()
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0();
    for &(path, color) in stack {
        el = el.child(
            svg()
                .path(path)
                .absolute()
                .inset_0()
                .w(px(size_px))
                .h(px(size_px))
                .text_color(rgb(color)),
        );
    }
    Some(el.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn all_brand_layers_exist_and_are_unique() {
        let paths: HashSet<&str> = ASSETS.iter().map(|(p, _)| *p).collect();
        assert_eq!(paths.len(), ASSETS.len(), "duplicate brand asset path");
        for name in [
            "brand-google",
            "brand-google-calendar",
            "brand-gmail",
            "brand-google-drive",
            "brand-google-tasks",
            "brand-google-meet",
            "brand-youtube",
            "brand-microsoft",
            "brand-outlook",
            "brand-teams",
            "brand-onedrive",
            "brand-onenote",
            "brand-sharepoint",
            "brand-todo",
            "brand-spotify",
        ] {
            let stack = layers(name).unwrap_or_else(|| panic!("missing brand {name}"));
            for (path, _) in stack {
                assert!(paths.contains(path), "missing asset {path} for {name}");
            }
        }
    }
}

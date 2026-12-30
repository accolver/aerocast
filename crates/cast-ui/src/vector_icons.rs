//! Embedded Lucide vector icon pack and unified, theme-aware icon rendering.
//!
//! Every non-app icon across list rows, grid tiles, settings sidebar, and menus
//! renders from this single monochrome SVG pack (24×24 viewBox, 2px rounded strokes)
//! inside uniform fixed-dimension backdrops that respect the user's active theme.

use super::theme::{self, Theme};
use cast_protocol::{IconSpec, ListItem};
use gpui::{
    AnyElement, AssetSource, IntoElement, ParentElement, RenderImage, Result, SharedString,
    Styled, div, img, px, rgb, svg,
};
use std::borrow::Cow;
use std::sync::Arc;

/// Fixed icon geometry for a given presentation surface (list row vs. grid tile).
#[derive(Clone, Copy)]
pub(super) struct IconMetrics {
    pub(super) box_size: f32,
    glyph_size: f32,
    radius: f32,
    emoji_size: f32,
    badge_text_size: f32,
}

pub(super) const LIST_METRICS: IconMetrics = IconMetrics {
    box_size: 22.0,
    glyph_size: 14.0,
    radius: 6.0,
    emoji_size: 16.0,
    badge_text_size: 10.0,
};

pub(super) const GRID_METRICS: IconMetrics = IconMetrics {
    box_size: 36.,
    glyph_size: 20.0,
    radius: 8.0,
    emoji_size: 26.0,
    badge_text_size: 12.0,
};

macro_rules! lucide_svg {
    ($body:literal) => {
        concat!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">"##,
            $body,
            "</svg>"
        )
        .as_bytes()
    };
}

/// Canonical `(asset_path, svg_bytes)` table for the embedded Lucide icon pack.
const ICONS: &[(&str, &[u8])] = &[
    (
        "icons/activity.svg",
        lucide_svg!(r#"<path d="M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2"/>"#),
    ),
    (
        "icons/app-window.svg",
        lucide_svg!(r#"<rect x="2" y="4" width="20" height="16" rx="2"/><path d="M10 4v4"/><path d="M2 8h20"/><path d="M6 4v4"/>"#),
    ),
    (
        "icons/battery.svg",
        lucide_svg!(r#"<rect width="16" height="10" x="2" y="7" rx="2" ry="2"/><line x1="22" x2="22" y1="11" y2="13"/>"#),
    ),
    (
        "icons/bell-off.svg",
        lucide_svg!(r#"<path d="M8.7 3A6 6 0 0 1 18 8a21.3 21.3 0 0 0 .6 5"/><path d="M17 17H3s3-2 3-9a4.67 4.67 0 0 1 .3-1.7"/><path d="M10.3 21a1.94 1.94 0 0 0 3.4 0"/><path d="m2 2 20 20"/>"#),
    ),
    (
        "icons/bluetooth.svg",
        lucide_svg!(r#"<path d="m7 7 10 10-5 5V2l5 5L7 17"/>"#),
    ),
    (
        "icons/book-open.svg",
        lucide_svg!(r#"<path d="M12 7v14"/><path d="M3 18a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h5a4 4 0 0 1 4 4 4 4 0 0 1 4-4h5a1 1 0 0 1 1 1v13a1 1 0 0 1-1 1h-6a3 3 0 0 0-3 3 3 3 0 0 0-3-3z"/>"#),
    ),
    (
        "icons/braces.svg",
        lucide_svg!(r#"<path d="M8 3H7a2 2 0 0 0-2 2v5a2 2 0 0 1-2 2 2 2 0 0 1 2 2v5c0 1.1.9 2 2 2h1"/><path d="M16 21h1a2 2 0 0 0 2-2v-5c0-1.1.9-2 2-2a2 2 0 0 1-2-2V5a2 2 0 0 0-2-2h-1"/>"#),
    ),
    (
        "icons/calculator.svg",
        lucide_svg!(r#"<rect width="16" height="20" x="4" y="2" rx="2"/><line x1="8" x2="16" y1="6" y2="6"/><line x1="16" x2="16" y1="14" y2="18"/><path d="M16 10h.01"/><path d="M12 10h.01"/><path d="M8 10h.01"/><path d="M12 14h.01"/><path d="M8 14h.01"/><path d="M12 18h.01"/><path d="M8 18h.01"/>"#),
    ),
    (
        "icons/calendar.svg",
        lucide_svg!(r#"<path d="M8 2v4"/><path d="M16 2v4"/><rect width="18" height="18" x="3" y="4" rx="2"/><path d="M3 10h18"/>"#),
    ),
    (
        "icons/calendar-plus.svg",
        lucide_svg!(r#"<path d="M8 2v4"/><path d="M16 2v4"/><path d="M21 13V6a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h8"/><path d="M3 10h18"/><path d="M16 19h6"/><path d="M19 16v6"/>"#),
    ),
    (
        "icons/camera.svg",
        lucide_svg!(r#"<path d="M14.5 4h-5L7 7H4a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V9a2 2 0 0 0-2-2h-3l-2.5-3z"/><circle cx="12" cy="13" r="3"/>"#),
    ),
    (
        "icons/check.svg",
        lucide_svg!(r#"<path d="M20 6 9 17l-5-5"/>"#),
    ),
    (
        "icons/check-square.svg",
        lucide_svg!(r#"<path d="m9 11 3 3L22 4"/><path d="M21 12v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11"/>"#),
    ),
    (
        "icons/clipboard.svg",
        lucide_svg!(r#"<rect width="8" height="4" x="8" y="2" rx="1" ry="1"/><path d="M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2"/>"#),
    ),
    (
        "icons/code.svg",
        lucide_svg!(r#"<polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/>"#),
    ),
    (
        "icons/coins.svg",
        lucide_svg!(r#"<circle cx="8" cy="8" r="6"/><path d="M18.09 10.37A6 6 0 1 1 10.34 18"/><path d="M7 6h1v4"/><path d="m16.71 13.88.7.71-2.82 2.82"/>"#),
    ),
    (
        "icons/command.svg",
        lucide_svg!(r#"<path d="M15 6v12a3 3 0 1 0 3-3H6a3 3 0 1 0 3 3V6a3 3 0 1 0-3 3h12a3 3 0 1 0-3-3"/>"#),
    ),
    (
        "icons/download.svg",
        lucide_svg!(r#"<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" x2="12" y1="15" y2="3"/>"#),
    ),
    (
        "icons/eye.svg",
        lucide_svg!(r#"<path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0"/><circle cx="12" cy="12" r="3"/>"#),
    ),
    (
        "icons/eye-off.svg",
        lucide_svg!(r#"<path d="M10.733 5.076a10.744 10.744 0 0 1 11.205 6.575 1 1 0 0 1 0 .696 10.747 10.747 0 0 1-1.444 2.49"/><path d="M14.084 14.158a3 3 0 0 1-4.242-4.242"/><path d="M17.479 17.499a10.75 10.75 0 0 1-15.417-5.151 1 1 0 0 1 0-.696 10.75 10.75 0 0 1 4.446-5.143"/><path d="m2 2 20 20"/>"#),
    ),
    (
        "icons/file.svg",
        lucide_svg!(r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/>"#),
    ),
    (
        "icons/file-text.svg",
        lucide_svg!(r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M10 9H8"/><path d="M16 13H8"/><path d="M16 17H8"/>"#),
    ),
    (
        "icons/folder.svg",
        lucide_svg!(r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#),
    ),
    (
        "icons/git-branch.svg",
        lucide_svg!(r#"<line x1="6" x2="6" y1="3" y2="15"/><circle cx="18" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M18 9a9 9 0 0 1-9 9"/>"#),
    ),
    (
        "icons/globe.svg",
        lucide_svg!(r#"<circle cx="12" cy="12" r="10"/><path d="M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20"/><path d="M2 12h20"/>"#),
    ),
    (
        "icons/hard-drive.svg",
        lucide_svg!(r#"<line x1="22" x2="2" y1="12" y2="12"/><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/><line x1="6" x2="6.01" y1="16" y2="16"/><line x1="10" x2="10.01" y1="16" y2="16"/>"#),
    ),
    (
        "icons/hash.svg",
        lucide_svg!(r#"<line x1="4" x2="20" y1="9" y2="9"/><line x1="4" x2="20" y1="15" y2="15"/><line x1="10" x2="8" y1="3" y2="21"/><line x1="16" x2="14" y1="3" y2="21"/>"#),
    ),
    (
        "icons/help-circle.svg",
        lucide_svg!(r#"<circle cx="12" cy="12" r="10"/><path d="M9.09 9a3 3 0 0 1 5.83 1c0 2-3 3-3 3"/><path d="M12 17h.01"/>"#),
    ),
    (
        "icons/image.svg",
        lucide_svg!(r#"<rect width="18" height="18" x="3" y="3" rx="2" ry="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21"/>"#),
    ),
    (
        "icons/info.svg",
        lucide_svg!(r#"<circle cx="12" cy="12" r="10"/><path d="M12 16v-4"/><path d="M12 8h.01"/>"#),
    ),
    (
        "icons/keyboard.svg",
        lucide_svg!(r#"<path d="M10 8h.01"/><path d="M12 12h.01"/><path d="M14 8h.01"/><path d="M16 12h.01"/><path d="M18 8h.01"/><path d="M6 8h.01"/><path d="M7 16h10"/><path d="M8 12h.01"/><rect width="20" height="16" x="2" y="4" rx="2"/>"#),
    ),
    (
        "icons/languages.svg",
        lucide_svg!(r#"<path d="m5 8 6 6"/><path d="m4 14 6-6 2-3"/><path d="M2 5h12"/><path d="M7 2h1"/><path d="m22 22-5-10-5 10"/><path d="M14 18h6"/>"#),
    ),
    (
        "icons/layout-grid.svg",
        lucide_svg!(r#"<rect width="7" height="7" x="3" y="3" rx="1"/><rect width="7" height="7" x="14" y="3" rx="1"/><rect width="7" height="7" x="14" y="14" rx="1"/><rect width="7" height="7" x="3" y="14" rx="1"/>"#),
    ),
    (
        "icons/link.svg",
        lucide_svg!(r#"<path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/>"#),
    ),
    (
        "icons/list.svg",
        lucide_svg!(r#"<path d="M3 12h.01"/><path d="M3 18h.01"/><path d="M3 6h.01"/><path d="M8 12h13"/><path d="M8 18h13"/><path d="M8 6h13"/>"#),
    ),
    (
        "icons/lock.svg",
        lucide_svg!(r#"<rect width="18" height="11" x="3" y="11" rx="2" ry="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/>"#),
    ),
    (
        "icons/log-out.svg",
        lucide_svg!(r#"<path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4"/><polyline points="16 17 21 12 16 7"/><line x1="21" x2="9" y1="12" y2="12"/>"#),
    ),
    (
        "icons/menu.svg",
        lucide_svg!(r#"<line x1="4" x2="20" y1="12" y2="12"/><line x1="4" x2="20" y1="6" y2="6"/><line x1="4" x2="20" y1="18" y2="18"/>"#),
    ),
    (
        "icons/message-square.svg",
        lucide_svg!(r#"<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>"#),
    ),
    (
        "icons/mic.svg",
        lucide_svg!(r#"<path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><line x1="12" x2="12" y1="19" y2="22"/>"#),
    ),
    (
        "icons/monitor.svg",
        lucide_svg!(r#"<rect width="20" height="14" x="2" y="3" rx="2"/><line x1="8" x2="16" y1="21" y2="21"/><line x1="12" x2="12" y1="17" y2="21"/>"#),
    ),
    (
        "icons/moon.svg",
        lucide_svg!(r#"<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"/>"#),
    ),
    (
        "icons/music.svg",
        lucide_svg!(r#"<path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/>"#),
    ),
    (
        "icons/palette.svg",
        lucide_svg!(r##"<circle cx="13.5" cy="6.5" r=".5" fill="#000000"/><circle cx="17.5" cy="10.5" r=".5" fill="#000000"/><circle cx="8.5" cy="7.5" r=".5" fill="#000000"/><circle cx="6.5" cy="12.5" r=".5" fill="#000000"/><path d="M12 2C6.5 2 2 6.5 2 12s4.5 10 10 10c.926 0 1.648-.746 1.648-1.688 0-.437-.18-.835-.437-1.125-.29-.289-.438-.652-.438-1.125a1.64 1.64 0 0 1 1.668-1.668h1.996c3.051 0 5.555-2.503 5.555-5.554C21.965 6.012 17.461 2 12 2z"/>"##),
    ),
    (
        "icons/panel-bottom.svg",
        lucide_svg!(r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M3 15h18"/>"#),
    ),
    (
        "icons/pause.svg",
        lucide_svg!(r#"<rect x="14" y="4" width="4" height="16" rx="1"/><rect x="6" y="4" width="4" height="16" rx="1"/>"#),
    ),
    (
        "icons/pin.svg",
        lucide_svg!(r#"<path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>"#),
    ),
    (
        "icons/pipette.svg",
        lucide_svg!(r#"<path d="m2 22 1-1h3l9-9"/><path d="M3 21v-3l9-9"/><path d="m15 6 3.4-3.4a2.1 2.1 0 1 1 3 3L18 9l.4.4a2.1 2.1 0 1 1-3 3l-3.8-3.8a2.1 2.1 0 1 1 3-3l.4.4Z"/>"#),
    ),
    (
        "icons/play.svg",
        lucide_svg!(r#"<polygon points="6 3 20 12 6 21 6 3"/>"#),
    ),
    (
        "icons/power.svg",
        lucide_svg!(r#"<path d="M12 2v10"/><path d="M18.4 6.6a9 9 0 1 1-12.77.04"/>"#),
    ),
    (
        "icons/puzzle.svg",
        lucide_svg!(r#"<path d="M19.439 7.85c-.049.322.059.648.289.878l1.568 1.568c.47.47.706 1.087.706 1.704s-.235 1.233-.706 1.704l-1.611 1.611a.98.98 0 0 1-.837.276c-.47-.07-.802-.48-.968-.925a2.501 2.501 0 1 0-3.214 3.214c.446.166.855.497.925.968a.979.979 0 0 1-.276.837l-1.61 1.61a2.404 2.404 0 0 1-1.705.707 2.402 2.402 0 0 1-1.704-.706l-1.568-1.568a1.026 1.026 0 0 0-.877-.29c-.493.074-.84.504-1.02.968a2.5 2.5 0 1 1-3.237-3.237c.464-.18.894-.527.967-1.02a1.026 1.026 0 0 0-.289-.877l-1.568-1.568A2.402 2.402 0 0 1 1.998 12c0-.617.236-1.234.706-1.704L4.23 8.77c.24-.24.581-.353.917-.303.515.077.877.528 1.073 1.01a2.5 2.5 0 1 0 3.259-3.259c-.482-.196-.933-.558-1.01-1.073-.05-.336.062-.676.303-.917l1.525-1.525A2.402 2.402 0 0 1 12 1.998c.617 0 1.234.236 1.704.706l1.568 1.568c.23.23.556.338.877.29.493-.074.84-.504 1.02-.968a2.5 2.5 0 1 1 3.237 3.237c-.464.18-.894.527-.967 1.02Z"/>"#),
    ),
    (
        "icons/refresh-cw.svg",
        lucide_svg!(r#"<path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/>"#),
    ),
    (
        "icons/scan.svg",
        lucide_svg!(r#"<path d="M3 7V5a2 2 0 0 1 2-2h2"/><path d="M17 3h2a2 2 0 0 1 2 2v2"/><path d="M21 17v2a2 2 0 0 1-2 2h-2"/><path d="M7 21H5a2 2 0 0 1-2-2v-2"/>"#),
    ),
    (
        "icons/scissors.svg",
        lucide_svg!(r#"<circle cx="6" cy="6" r="3"/><path d="M8.12 8.12 12 12"/><path d="M20 4 8.12 15.88"/><circle cx="6" cy="18" r="3"/><path d="M14.8 14.8 20 20"/>"#),
    ),
    (
        "icons/search.svg",
        lucide_svg!(r#"<circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/>"#),
    ),
    (
        "icons/settings.svg",
        lucide_svg!(r#"<path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z"/><circle cx="12" cy="12" r="3"/>"#),
    ),
    (
        "icons/shield-check.svg",
        lucide_svg!(r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><path d="m9 12 2 2 4-4"/>"#),
    ),
    (
        "icons/skip-back.svg",
        lucide_svg!(r#"<polygon points="19 20 9 12 19 4 19 20"/><line x1="5" x2="5" y1="19" y2="5"/>"#),
    ),
    (
        "icons/skip-forward.svg",
        lucide_svg!(r#"<polygon points="5 4 15 12 5 20 5 4"/><line x1="19" x2="19" y1="5" y2="19"/>"#),
    ),
    (
        "icons/sliders.svg",
        lucide_svg!(r#"<line x1="21" x2="14" y1="4" y2="4"/><line x1="10" x2="3" y1="4" y2="4"/><line x1="21" x2="12" y1="12" y2="12"/><line x1="8" x2="3" y1="12" y2="12"/><line x1="21" x2="16" y1="20" y2="20"/><line x1="12" x2="3" y1="20" y2="20"/><line x1="14" x2="14" y1="2" y2="6"/><line x1="8" x2="8" y1="10" y2="14"/><line x1="16" x2="16" y1="18" y2="22"/>"#),
    ),
    (
        "icons/smile.svg",
        lucide_svg!(r#"<circle cx="12" cy="12" r="10"/><path d="M8 14s1.5 2 4 2 4-2 4-2"/><line x1="9" x2="9.01" y1="9" y2="9"/><line x1="15" x2="15.01" y1="9" y2="9"/>"#),
    ),
    (
        "icons/sparkles.svg",
        lucide_svg!(r#"<path d="M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z"/><path d="M20 3v4"/><path d="M22 5h-4"/>"#),
    ),
    (
        "icons/sun-moon.svg",
        lucide_svg!(r#"<path d="M12 8a2.83 2.83 0 0 0 4 4 4 4 0 1 1-4-4"/><path d="M12 2v2"/><path d="M12 20v2"/><path d="m4.9 4.9 1.4 1.4"/><path d="m17.7 17.7 1.4 1.4"/><path d="M2 12h2"/><path d="M20 12h2"/><path d="m6.3 17.7-1.4 1.4"/><path d="m19.1 4.9-1.4 1.4"/>"#),
    ),
    (
        "icons/terminal.svg",
        lucide_svg!(r#"<polyline points="4 17 10 11 4 5"/><line x1="12" x2="20" y1="19" y2="19"/>"#),
    ),
    (
        "icons/timer.svg",
        lucide_svg!(r#"<line x1="10" x2="14" y1="2" y2="2"/><line x1="12" x2="15" y1="14" y2="11"/><circle cx="12" cy="14" r="8"/>"#),
    ),
    (
        "icons/trash-2.svg",
        lucide_svg!(r#"<path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/><line x1="10" x2="10" y1="11" y2="17"/><line x1="14" x2="14" y1="11" y2="17"/>"#),
    ),
    (
        "icons/trending-up.svg",
        lucide_svg!(r#"<polyline points="22 7 13.5 15.5 8.5 10.5 2 17"/><polyline points="16 7 22 7 22 13"/>"#),
    ),
    (
        "icons/user.svg",
        lucide_svg!(r#"<path d="M19 21v-2a4 4 0 0 0-4-4H9a4 4 0 0 0-4 4v2"/><circle cx="12" cy="7" r="4"/>"#),
    ),
    (
        "icons/volume-2.svg",
        lucide_svg!(r#"<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><path d="M16 9a5 5 0 0 1 0 6"/><path d="M19.364 18.364a9 9 0 0 0 0-12.728"/>"#),
    ),
    (
        "icons/volume-x.svg",
        lucide_svg!(r#"<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><line x1="22" x2="16" y1="9" y2="15"/><line x1="16" x2="22" y1="9" y2="15"/>"#),
    ),
    (
        "icons/wifi.svg",
        lucide_svg!(r#"<path d="M12 20h.01"/><path d="M2 8.82a15 15 0 0 1 20 0"/><path d="M5 12.859a10 10 0 0 1 14 0"/><path d="M8.5 16.429a5 5 0 0 1 7 0"/>"#),
    ),
    (
        "icons/workflow.svg",
        lucide_svg!(r#"<rect width="8" height="8" x="3" y="3" rx="2"/><path d="M7 11v4a2 2 0 0 0 2 2h4"/><rect width="8" height="8" x="13" y="13" rx="2"/>"#),
    ),
    (
        "icons/wrench.svg",
        lucide_svg!(r#"<path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z"/>"#),
    ),
    (
        "icons/x-circle.svg",
        lucide_svg!(r#"<circle cx="12" cy="12" r="10"/><path d="m15 9-6 6"/><path d="m9 9 6 6"/>"#),
    ),
    (
        "icons/zap.svg",
        lucide_svg!(r#"<path d="M4 14a1 1 0 0 1-.78-1.63l9.9-10.2a.5.5 0 0 1 .86.46l-1.92 6.02A1 1 0 0 0 13 10h7a1 1 0 0 1 .78 1.63l-9.9 10.2a.5.5 0 0 1-.86-.46l1.92-6.02A1 1 0 0 0 11 14z"/>"#),
    ),
];

/// GPUI `AssetSource` serving embedded Lucide SVG icons by path (`icons/<name>.svg`).
pub(crate) struct IconAssets;

impl AssetSource for IconAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .chain(super::brand_icons::ASSETS.iter())
            .find(|(p, _)| *p == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .chain(super::brand_icons::ASSETS.iter())
            .filter(|(p, _)| p.starts_with(path))
            .map(|(p, _)| SharedString::from(*p))
            .collect())
    }
}

/// Resolves a symbolic icon name (Lucide name, SF Symbol name, or legacy alias)
/// to an embedded SVG asset path.
pub(crate) fn resolve_symbol(name: &str) -> Option<&'static str> {
    match name.trim().to_ascii_lowercase().as_str() {
        "activity" | "cpu" | "process" => Some("icons/activity.svg"),
        "app" | "app-window" | "window" => Some("icons/app-window.svg"),
        "battery" => Some("icons/battery.svg"),
        "bell-off" | "dnd" | "notifications" => Some("icons/bell-off.svg"),
        "bluetooth" => Some("icons/bluetooth.svg"),
        "book-open" | "book" | "dictionary" => Some("icons/book-open.svg"),
        "braces" | "json" => Some("icons/braces.svg"),
        "calculator" | "=" => Some("icons/calculator.svg"),
        "calendar" => Some("icons/calendar.svg"),
        "calendar-plus" => Some("icons/calendar-plus.svg"),
        "camera" => Some("icons/camera.svg"),
        "check" | "checkmark" => Some("icons/check.svg"),
        "check-square" | "todo" | "todoist" => Some("icons/check-square.svg"),
        "clipboard" => Some("icons/clipboard.svg"),
        "code" => Some("icons/code.svg"),
        "coins" | "currency" => Some("icons/coins.svg"),
        "command" | "cmd" => Some("icons/command.svg"),
        "download" | "export" => Some("icons/download.svg"),
        "eye" => Some("icons/eye.svg"),
        "eye-off" => Some("icons/eye-off.svg"),
        "file" => Some("icons/file.svg"),
        "file-text" | "note" | "notes" | "markdown" => Some("icons/file-text.svg"),
        "folder" | "dir" => Some("icons/folder.svg"),
        "git-branch" | "repo" | "git" => Some("icons/git-branch.svg"),
        "globe" | "browser" | "web" => Some("icons/globe.svg"),
        "hard-drive" | "disk" | "eject" => Some("icons/hard-drive.svg"),
        "hash" | "number" | "uuid" => Some("icons/hash.svg"),
        "help-circle" | "help" | "manual" => Some("icons/help-circle.svg"),
        "image" | "photo" => Some("icons/image.svg"),
        "info" | "about" => Some("icons/info.svg"),
        "keyboard" | "shortcuts" => Some("icons/keyboard.svg"),
        "languages" | "translate" => Some("icons/languages.svg"),
        "layout-grid" | "workspace" | "workspaces" | "widgets" => Some("icons/layout-grid.svg"),
        "link" | "quicklink" => Some("icons/link.svg"),
        "list" | "changelog" => Some("icons/list.svg"),
        "lock" => Some("icons/lock.svg"),
        "log-out" | "logout" => Some("icons/log-out.svg"),
        "menu" | "menu-items" => Some("icons/menu.svg"),
        "message-square" | "feedback" => Some("icons/message-square.svg"),
        "mic" | "microphone" => Some("icons/mic.svg"),
        "monitor" | "display" | "desktop" => Some("icons/monitor.svg"),
        "moon" | "sleep" => Some("icons/moon.svg"),
        "music" | "♫" => Some("icons/music.svg"),
        "palette" | "color" | "appearance" => Some("icons/palette.svg"),
        "panel-bottom" | "dock" => Some("icons/panel-bottom.svg"),
        "pause" => Some("icons/pause.svg"),
        "pin" => Some("icons/pin.svg"),
        "pipette" | "eyedropper" => Some("icons/pipette.svg"),
        "play" => Some("icons/play.svg"),
        "power" | "shutdown" => Some("icons/power.svg"),
        "puzzle" | "plugin" | "plugins" | "extension" => Some("icons/puzzle.svg"),
        "refresh-cw" | "refresh" | "sync" | "reload" | "arrow.triangle.2.circlepath" => {
            Some("icons/refresh-cw.svg")
        }
        "scan" | "screenshot" | "screenshots" => Some("icons/scan.svg"),
        "scissors" | "snippet" | "snippets" => Some("icons/scissors.svg"),
        "search" => Some("icons/search.svg"),
        "settings" | "gear" | "cog" => Some("icons/settings.svg"),
        "shield-check" | "lock.shield" | "backup" => Some("icons/shield-check.svg"),
        "skip-back" => Some("icons/skip-back.svg"),
        "skip-forward" => Some("icons/skip-forward.svg"),
        "sliders" | "advanced" => Some("icons/sliders.svg"),
        "smile" | "emoji" => Some("icons/smile.svg"),
        "sparkles" | "ai" | "confetti" => Some("icons/sparkles.svg"),
        "sun-moon" | "dark-mode" => Some("icons/sun-moon.svg"),
        "terminal" | "script" | "scripts" => Some("icons/terminal.svg"),
        "timer" | "clock" | "focus" => Some("icons/timer.svg"),
        "trash" | "trash-2" | "uninstall" => Some("icons/trash-2.svg"),
        "trending-up" | "stocks" => Some("icons/trending-up.svg"),
        "user" | "person" | "contacts" => Some("icons/user.svg"),
        "volume-2" | "volume" | "audio" => Some("icons/volume-2.svg"),
        "volume-x" | "mute" => Some("icons/volume-x.svg"),
        "wifi" => Some("icons/wifi.svg"),
        "workflow" | "pipeline" | "pipelines" => Some("icons/workflow.svg"),
        "wrench" | "doctor" => Some("icons/wrench.svg"),
        "x-circle" | "quit" => Some("icons/x-circle.svg"),
        "zap" | "raycast" => Some("icons/zap.svg"),
        _ => None,
    }
}

/// Renders a monochrome Lucide SVG icon without a backdrop (for sidebars and menus).
pub(crate) fn render_sidebar_icon(name: &str, size_px: f32, color: u32) -> AnyElement {
    let path = resolve_symbol(name).unwrap_or("icons/command.svg");
    svg()
        .path(path)
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .text_color(rgb(color))
        .into_any_element()
}

/// Computes the backdrop fill color for a list/grid item icon.
///
/// Built-in commands respect `theme.accent` so every non-app icon stays visually
/// cohesive under the user's chosen theme. Only true color/theme swatches (`"■"` or
/// `builtin.themes`), calculator syntax accents, and external extensions override it.
pub(crate) fn backdrop_color(item: &ListItem, theme: &Theme, syntax: Option<u32>) -> u32 {
    if let Some(c) = syntax {
        return c;
    }
    match &item.icon {
        IconSpec::Badge { text, accent }
            if text == "■"
                || item.stable_key.plugin_id().is_some_and(|id| {
                    id == "builtin.themes" || !id.starts_with("builtin.")
                }) =>
        {
            theme::color(accent).unwrap_or(theme.accent)
        }
        _ => theme.accent,
    }
}

/// Renders a uniform `22×22` icon for a list row.
pub(crate) fn render_list_icon(
    item: &ListItem,
    native_icon: Option<Arc<RenderImage>>,
    theme: &Theme,
    badge_bg: u32,
) -> AnyElement {
    render_framed_icon(&item.icon, native_icon, theme, badge_bg, LIST_METRICS)
}

/// Renders a uniform `36×36` icon for a grid tile.
pub(crate) fn render_grid_icon(
    item: &ListItem,
    native_icon: Option<Arc<RenderImage>>,
    theme: &Theme,
    badge_bg: u32,
    metrics: IconMetrics,
) -> AnyElement {
    render_framed_icon(&item.icon, native_icon, theme, badge_bg, metrics)
}

fn render_framed_icon(
    spec: &IconSpec,
    native_icon: Option<Arc<RenderImage>>,
    theme: &Theme,
    badge_bg: u32,
    m: IconMetrics,
) -> AnyElement {
    if let Some(icon_img) = native_icon {
        return img(icon_img)
            .w(px(m.box_size))
            .h(px(m.box_size))
            .flex_shrink_0()
            .into_any_element();
    }

    match spec {
        IconSpec::Emoji(e) => {
            let trimmed = e.trim();
            if trimmed.is_empty() {
                return svg_badge("icons/command.svg", badge_bg, m);
            }
            if trimmed.is_ascii() {
                // Plain ASCII text inside `Emoji` (e.g. untrusted script `@raycast.icon`)
                // renders as a bounded 2-char badge so it cannot spill outside the icon box.
                let label: String = trimmed.chars().take(2).collect();
                return text_badge(label, badge_bg, m);
            }
            // Cap multi-codepoint emoji sequences (ZWJ / skin-tone modifiers) to avoid
            // untrusted multi-emoji strings overflowing the fixed square container.
            let bounded: String = trimmed.chars().take(8).collect();
            div()
                .w(px(m.box_size))
                .h(px(m.box_size))
                .flex_shrink_0()
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(m.emoji_size))
                .child(SharedString::from(bounded))
                .into_any_element()
        }
        IconSpec::Badge { text, .. } if text == "■" => div()
            .w(px(m.box_size))
            .h(px(m.box_size))
            .flex_shrink_0()
            .rounded(px(m.radius))
            .bg(rgb(badge_bg))
            .border_1()
            .border_color(rgb(theme.border))
            .into_any_element(),
        IconSpec::Badge { text, .. } if text == "=" => {
            svg_badge("icons/calculator.svg", badge_bg, m)
        }
        IconSpec::Badge { text, .. } => {
            let label: String = text.trim().chars().take(2).collect();
            if label.is_empty() {
                return svg_badge("icons/puzzle.svg", badge_bg, m);
            }
            text_badge(label, badge_bg, m)
        }
        IconSpec::Symbol(s) => {
            if let Some(brand) = super::brand_icons::render(s.trim(), m.box_size) {
                return brand;
            }
            let path = resolve_symbol(s).unwrap_or("icons/command.svg");
            svg_badge(path, badge_bg, m)
        }
        IconSpec::AppPath(_) => svg_badge("icons/app-window.svg", badge_bg, m),
        IconSpec::FilePath { is_dir: true, .. } => svg_badge("icons/folder.svg", badge_bg, m),
        IconSpec::FilePath { is_dir: false, .. } => svg_badge("icons/file.svg", badge_bg, m),
    }
}

fn text_badge(label: String, bg: u32, m: IconMetrics) -> AnyElement {
    let fg = theme::icon_fg(bg);
    div()
        .w(px(m.box_size))
        .h(px(m.box_size))
        .flex_shrink_0()
        .rounded(px(m.radius))
        .bg(rgb(bg))
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .text_size(px(m.badge_text_size))
        .text_color(rgb(fg))
        .child(SharedString::from(label))
        .into_any_element()
}

fn svg_badge(path: &'static str, bg: u32, m: IconMetrics) -> AnyElement {
    let fg = theme::icon_fg(bg);
    div()
        .w(px(m.box_size))
        .h(px(m.box_size))
        .flex_shrink_0()
        .rounded(px(m.radius))
        .bg(rgb(bg))
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .child(
            svg()
                .path(path)
                .w(px(m.glyph_size))
                .h(px(m.glyph_size))
                .text_color(rgb(fg)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn all_embedded_svgs_are_unique_and_parse_with_gpui_svg_renderer() {
        assert!(!ICONS.is_empty());
        let assets = IconAssets;
        let renderer = gpui::SvgRenderer::new(Arc::new(IconAssets));
        let mut seen = HashSet::new();
        for (path, bytes) in ICONS {
            assert!(seen.insert(*path), "duplicate icon asset path: {path}");
            let text = std::str::from_utf8(bytes).expect("utf-8 svg");
            assert!(
                text.contains(r#"viewBox="0 0 24 24""#),
                "{path} must use uniform 24x24 viewBox"
            );
            assert!(
                assets.load(path).unwrap().is_some(),
                "{path} must load through IconAssets"
            );
            renderer
                .parse_svg(bytes)
                .unwrap_or_else(|err| panic!("{path} failed usvg parse: {err}"));
        }
    }

    #[test]
    fn all_builtin_plugin_root_symbols_resolve_to_embedded_svgs() {
        let backend = Arc::new(cast_platform::MockPlatformBackend::default());
        let cfg = cast_config::AeroCastConfig::default_for_profile(cast_platform::OsProfile::Macos);
        let plugins = cast_plugins_builtin::default_builtin_plugins(backend, cfg);
        let assets = IconAssets;
        let mut symbol_count = 0usize;
        for plugin in plugins {
            for item in plugin.root_items() {
                if let IconSpec::Symbol(sym) = &item.icon {
                    symbol_count += 1;
                    let path = resolve_symbol(sym).unwrap_or_else(|| {
                        panic!(
                            "plugin `{}` item `{}` emitted unknown symbol `{sym}`",
                            item.plugin_id.as_str(),
                            item.title
                        )
                    });
                    assert!(
                        assets.load(path).unwrap().is_some(),
                        "resolved path `{path}` for `{sym}` missing from ICONS"
                    );
                }
            }
        }
        assert!(
            symbol_count >= 25,
            "expected built-in plugins to emit Lucide symbols, saw {symbol_count}"
        );
    }

    #[test]
    fn resolve_symbol_handles_aliases_case_whitespace_and_unknowns() {
        assert_eq!(resolve_symbol("  Calendar  "), Some("icons/calendar.svg"));
        assert_eq!(
            resolve_symbol("arrow.triangle.2.circlepath"),
            Some("icons/refresh-cw.svg")
        );
        assert_eq!(resolve_symbol("lock.shield"), Some("icons/shield-check.svg"));
        assert_eq!(resolve_symbol("♫"), Some("icons/music.svg"));
        assert_eq!(resolve_symbol(""), None);
        assert_eq!(resolve_symbol("   "), None);
        assert_eq!(resolve_symbol("nonexistent-symbol-xyz"), None);
    }

    #[test]
    fn backdrop_color_respects_theme_accent_for_builtin_icons_and_preserves_swatches() {
        let theme = Theme::resolve("graphite", None);
        let mk = |plugin: &str, icon: IconSpec| ListItem {
            id: cast_protocol::ItemId("id".into()),
            stable_key: cast_protocol::StableCommandKey::new(plugin, "cmd"),
            title: "t".into(),
            subtitle: None,
            icon,
            accessories: vec![],
            actions: vec![],
        };

        // Built-in symbol always uses user's theme accent.
        let cal = mk("builtin.calendar", IconSpec::Symbol("calendar".into()));
        assert_eq!(backdrop_color(&cal, &theme, None), theme.accent);

        // Built-in dev non-swatch badge uses user's theme accent (no hardcoded blue).
        let dev = mk(
            "builtin.dev",
            IconSpec::Badge {
                text: "{}".into(),
                accent: "#2563EB".into(),
            },
        );
        assert_eq!(backdrop_color(&dev, &theme, None), theme.accent);

        // Color swatch ("■") keeps its exact hex color.
        let swatch = mk(
            "builtin.dev",
            IconSpec::Badge {
                text: "■".into(),
                accent: "#EC4899".into(),
            },
        );
        assert_eq!(backdrop_color(&swatch, &theme, None), 0xEC4899);

        // Invalid hex on swatch falls back cleanly to theme accent.
        let bad_swatch = mk(
            "builtin.dev",
            IconSpec::Badge {
                text: "■".into(),
                accent: "not-a-color".into(),
            },
        );
        assert_eq!(backdrop_color(&bad_swatch, &theme, None), theme.accent);

        // Theme preview keeps its theme accent color.
        let theme_row = mk(
            "builtin.themes",
            IconSpec::Badge {
                text: "Aa".into(),
                accent: "#80BBAA".into(),
            },
        );
        assert_eq!(backdrop_color(&theme_row, &theme, None), 0x80BBAA);

        // External non-builtin extension badge keeps its custom accent.
        let ext_row = mk(
            "ext.my-plugin",
            IconSpec::Badge {
                text: "MP".into(),
                accent: "#10B981".into(),
            },
        );
        assert_eq!(backdrop_color(&ext_row, &theme, None), 0x10B981);

        // Calculator syntax accent is preserved when provided.
        let calc = mk(
            "builtin.calc",
            IconSpec::Badge {
                text: "=".into(),
                accent: "#F59E0B".into(),
            },
        );
        assert_eq!(backdrop_color(&calc, &theme, Some(0xF59E0B)), 0xF59E0B);
    }
}

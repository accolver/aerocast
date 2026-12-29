//! Embedded AeroCast application and tray icon assets derived from `docs/assets/aerocast.svg`
//! and `docs/assets/aerocast-tray-template.svg`.
//!
//! To regenerate PNG assets after editing the SVGs:
//! ```sh
//! rsvg-convert -w 36 -h 36 docs/assets/aerocast-tray-template.svg -o crates/cast-platform/assets/aerocast-tray-template-36.png
//! rsvg-convert -w 32 -h 32 docs/assets/aerocast.svg -o crates/cast-platform/assets/aerocast-icon-32.png
//! rsvg-convert -w 64 -h 64 docs/assets/aerocast.svg -o crates/cast-platform/assets/aerocast-icon-64.png
//! rsvg-convert -w 128 -h 128 docs/assets/aerocast.svg -o crates/cast-platform/assets/aerocast-icon-128.png
//! ```

use image::ImageFormat;
use std::sync::OnceLock;

/// Monochrome 36x36 (@2x for 18x18 pt) alpha-mask template PNG for the macOS menu bar.
pub const MACOS_TRAY_TEMPLATE_PNG: &[u8] =
    include_bytes!("../assets/aerocast-tray-template-36.png");

/// Full-color 128x128 PNG for the application icon (e.g. macOS `NSApplication` icon).
pub const APP_ICON_128_PNG: &[u8] = include_bytes!("../assets/aerocast-icon-128.png");

/// Full-color 32x32 PNG for 1x Linux StatusNotifierItem tray pixmaps.
pub const TRAY_ICON_32_PNG: &[u8] = include_bytes!("../assets/aerocast-icon-32.png");

/// Full-color 64x64 PNG for 2x HiDPI Linux StatusNotifierItem tray pixmaps.
pub const TRAY_ICON_64_PNG: &[u8] = include_bytes!("../assets/aerocast-icon-64.png");

/// Decodes a PNG byte slice into `(width, height, argb32)` in network byte order (`[A, R, G, B]`)
/// as required by the freedesktop / KDE `org.kde.StatusNotifierItem.IconPixmap` specification.
pub fn decode_png_argb32(png: &[u8]) -> Result<(i32, i32, Vec<u8>), String> {
    let img = image::load_from_memory_with_format(png, ImageFormat::Png)
        .map_err(|e| format!("failed to decode PNG icon: {e}"))?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return Err("PNG icon has zero dimension".into());
    }
    if w > 1024 || h > 1024 {
        return Err("PNG icon dimensions exceed 1024x1024 limit".into());
    }
    let width = i32::try_from(w).map_err(|_| "PNG icon width overflows i32".to_owned())?;
    let height = i32::try_from(h).map_err(|_| "PNG icon height overflows i32".to_owned())?;
    let raw = rgba.into_raw();
    let expected = (w as usize)
        .checked_mul(h as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "PNG icon byte length overflow".to_owned())?;
    if raw.len() != expected {
        return Err("PNG icon RGBA buffer length mismatch".into());
    }
    let mut argb = Vec::with_capacity(expected);
    for px in raw.as_chunks::<4>().0 {
        argb.push(px[3]);
        argb.push(px[0]);
        argb.push(px[1]);
        argb.push(px[2]);
    }
    Ok((width, height, argb))
}

/// Returns the cached ARGB32 `(width, height, bytes)` pixmaps (32x32 and 64x64) for Linux
/// `org.kde.StatusNotifierItem.IconPixmap`. Never panics; returns an empty vec if decoding fails.
pub fn linux_tray_pixmaps() -> &'static [(i32, i32, Vec<u8>)] {
    static PIXMAPS: OnceLock<Vec<(i32, i32, Vec<u8>)>> = OnceLock::new();
    PIXMAPS.get_or_init(|| {
        [TRAY_ICON_32_PNG, TRAY_ICON_64_PNG]
            .into_iter()
            .filter_map(|png| decode_png_argb32(png).ok())
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgba};
    use std::io::Cursor;

    #[test]
    fn embedded_macos_template_icon_is_36x36_with_transparent_corners() {
        let img = image::load_from_memory_with_format(MACOS_TRAY_TEMPLATE_PNG, ImageFormat::Png)
            .expect("valid template PNG")
            .to_rgba8();
        assert_eq!(img.dimensions(), (36, 36));
        // Template icon must have transparent corners so macOS renders only the folded-A silhouette.
        for (x, y) in [(0, 0), (35, 0), (0, 35), (35, 35)] {
            assert_eq!(img.get_pixel(x, y)[3], 0, "corner ({x},{y}) must be transparent");
        }
        assert!(
            img.pixels().any(|p| p[3] > 200),
            "template icon must have opaque silhouette pixels"
        );
    }

    #[test]
    fn embedded_app_icon_is_128x128() {
        let img = image::load_from_memory_with_format(APP_ICON_128_PNG, ImageFormat::Png)
            .expect("valid app icon PNG")
            .to_rgba8();
        assert_eq!(img.dimensions(), (128, 128));
        assert!(img.pixels().any(|p| p[3] == 255));
    }

    #[test]
    fn linux_tray_pixmaps_decode_to_32_and_64_argb32() {
        let pixmaps = linux_tray_pixmaps();
        assert_eq!(pixmaps.len(), 2);
        assert_eq!((pixmaps[0].0, pixmaps[0].1), (32, 32));
        assert_eq!(pixmaps[0].2.len(), 32 * 32 * 4);
        assert_eq!((pixmaps[1].0, pixmaps[1].1), (64, 64));
        assert_eq!(pixmaps[1].2.len(), 64 * 64 * 4);
        for (_, _, bytes) in pixmaps {
            assert!(
                bytes.as_chunks::<4>().0.iter().any(|px| px[0] > 0),
                "pixmap must contain visible alpha pixels"
            );
        }
    }

    #[test]
    fn decode_png_argb32_swizzles_rgba_to_network_argb_and_rejects_corrupt_input() {
        let mut buf: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::new(1, 1);
        buf.put_pixel(0, 0, Rgba([0xFB, 0x92, 0x3C, 0xCC]));
        let mut encoded = Cursor::new(Vec::new());
        buf.write_to(&mut encoded, ImageFormat::Png).unwrap();

        let (w, h, argb) = decode_png_argb32(encoded.get_ref()).unwrap();
        assert_eq!((w, h), (1, 1));
        assert_eq!(argb, vec![0xCC, 0xFB, 0x92, 0x3C]);

        assert!(decode_png_argb32(b"not a png").is_err());
        assert!(decode_png_argb32(&[]).is_err());
    }
}

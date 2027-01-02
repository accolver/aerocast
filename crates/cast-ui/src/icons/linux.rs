use gpui::RenderImage;
use image::{ImageReader, RgbaImage};
use resvg::{tiny_skia, usvg};
use std::env;
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

const SIZE: u32 = 48;

pub(super) fn load_native_icon(path: &str) -> Option<Arc<RenderImage>> {
    static DIRS: LazyLock<Vec<PathBuf>> = LazyLock::new(icon_dirs);
    let path = Path::new(path);
    if path.extension()? != "desktop" {
        return None;
    }
    let entry = String::from_utf8(read_file(path, 256 * 1024)?).ok()?;
    let name = value(&entry, "[Desktop Entry]", "Icon")?.replace("\\s", " ");
    let mut pixels = lookup(&name, &DIRS)?;
    // GPUI expects BGRA bytes.
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(smallvec::smallvec![
        image::Frame::new(pixels)
    ])))
}

fn value<'a>(text: &'a str, section: &str, key: &str) -> Option<&'a str> {
    let mut lines = text.lines().map(str::trim);
    lines.find(|line| *line == section)?;
    lines
        .take_while(|line| !line.starts_with('['))
        .find_map(|line| {
            let (k, v) = line.split_once('=')?;
            (k.trim() == key && !v.trim().is_empty()).then(|| v.trim())
        })
}

fn icon_dirs() -> Vec<PathBuf> {
    let home = env::var_os("HOME").map(PathBuf::from);
    let mut roots = Vec::new();
    if let Some(data) = env::var_os("XDG_DATA_HOME") {
        roots.push(PathBuf::from(data));
    }
    if let Some(home) = &home {
        roots.push(home.join(".local/share"));
        roots.push(home.join(".local/share/flatpak/exports/share"));
    }
    roots.push("/var/lib/flatpak/exports/share".into());
    if let Some(data) = env::var_os("XDG_DATA_DIRS") {
        roots.extend(env::split_paths(&data));
    }
    roots.extend([PathBuf::from("/usr/local/share"), "/usr/share".into()]);
    roots.retain(|p| p.is_absolute());
    let mut bases: Vec<_> = roots.iter().map(|p| p.join("icons")).collect();
    if let Some(home) = &home {
        bases.insert(0, home.join(".icons"));
    }
    let config = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| home.map(|h| h.join(".config")));
    let kde = config
        .and_then(|dir| read_file(&dir.join("kdeglobals"), 256 * 1024))
        .and_then(|bytes| String::from_utf8(bytes).ok());
    let theme = kde
        .as_deref()
        .and_then(|s| value(s, "[Icons]", "Theme"))
        .filter(|s| !s.contains('/') && !s.starts_with('.'))
        .unwrap_or("breeze");

    let mut dirs = theme_dirs(&bases, theme);
    dirs.extend(bases);
    dirs.extend(roots.iter().map(|p| p.join("pixmaps")));
    dirs
}

// Probe directories once, so misses don't search every possible size on each paint.
fn theme_dirs(bases: &[PathBuf], theme: &str) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for theme in [theme, "hicolor", "Adwaita", "breeze"] {
        for base in bases {
            let root = base.join(theme);
            if !root.is_dir() {
                continue;
            }
            for size in [
                "48", "64", "scalable", "96", "128", "256", "512", "32", "24", "22", "16",
            ] {
                let dimension = if size == "scalable" {
                    size.to_owned()
                } else {
                    format!("{size}x{size}")
                };
                for dir in [
                    root.join(dimension).join("apps"),
                    root.join("apps").join(size),
                ] {
                    if dir.is_dir() && !dirs.contains(&dir) {
                        dirs.push(dir);
                    }
                }
            }
        }
    }
    dirs
}

fn lookup(name: &str, dirs: &[PathBuf]) -> Option<RgbaImage> {
    if Path::new(name).is_absolute() {
        return decode(Path::new(name));
    }
    if name.contains('/') || name.is_empty() {
        return None;
    }
    let stem = name
        .strip_suffix(".png")
        .or_else(|| name.strip_suffix(".svg"))
        .unwrap_or(name);
    let files = [format!("{stem}.png"), format!("{stem}.svg")];
    dirs.iter()
        .find_map(|dir| files.iter().find_map(|file| decode(&dir.join(file))))
}

fn read_file(path: &Path, max: u64) -> Option<Vec<u8>> {
    let meta = path.metadata().ok()?;
    if !meta.is_file() || meta.len() > max {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(max + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= max).then_some(bytes)
}

fn decode(path: &Path) -> Option<RgbaImage> {
    let bytes = read_file(path, 4 * 1024 * 1024)?;
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
    {
        let mut options = usvg::Options::default();
        options.image_href_resolver.resolve_string = Box::new(|_, _| None);
        let tree = usvg::Tree::from_str(std::str::from_utf8(&bytes).ok()?, &options).ok()?;
        let mut pixmap = tiny_skia::Pixmap::new(SIZE, SIZE)?;
        let size = tree.size();
        let scale = SIZE as f32 / size.width().max(size.height());
        let transform = tiny_skia::Transform::from_scale(scale, scale).post_translate(
            (SIZE as f32 - size.width() * scale) / 2.,
            (SIZE as f32 - size.height() * scale) / 2.,
        );
        resvg::render(&tree, transform, &mut pixmap.as_mut());
        return RgbaImage::from_raw(SIZE, SIZE, pixmap.take());
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    reader.limits(limits);
    Some(reader.decode().ok()?.thumbnail(SIZE, SIZE).into_rgba8())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn flatpak_icon_uses_desktop_entry_and_exported_png() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("flatpak/exports/share/icons");
        let apps = base.join("hicolor/128x128/apps");
        fs::create_dir_all(&apps).unwrap();
        let image = RgbaImage::from_pixel(128, 128, image::Rgba([150, 12, 38, 255]));
        image.save(apps.join("net.lutris.Lutris.png")).unwrap();
        let entry = "[Desktop Entry]\nIcon=net.lutris.Lutris\n[Desktop Action Run]\nIcon=run";
        let dirs = theme_dirs(&[base], "breeze");
        let icon = lookup(value(entry, "[Desktop Entry]", "Icon").unwrap(), &dirs).unwrap();
        assert_eq!(icon.dimensions(), (SIZE, SIZE));
        assert_eq!(icon[(0, 0)], image[(0, 0)]);
        assert_eq!(
            value(
                "[Desktop Entry]\n[Desktop Action Run]\nIcon=run",
                "[Desktop Entry]",
                "Icon"
            ),
            None
        );
    }

    #[test]
    fn kde_and_absolute_svg_icons_render() {
        let temp = tempfile::tempdir().unwrap();
        let apps = temp.path().join("breeze/apps/48");
        fs::create_dir_all(&apps).unwrap();
        let svg = apps.join("test icon.svg");
        fs::write(&svg, r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#).unwrap();
        let dirs = theme_dirs(&[temp.path().into()], "breeze");
        let icon = lookup("test icon", &dirs).unwrap();
        assert_eq!(icon[(24, 24)], image::Rgba([255, 0, 0, 255]));
        let desktop = temp.path().join("test.desktop");
        fs::write(&desktop, format!("[Desktop Entry]\nIcon={}", svg.display())).unwrap();
        assert!(load_native_icon(desktop.to_str().unwrap()).is_some());
    }

    #[test]
    fn missing_or_invalid_icons_keep_the_generic_badge() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("broken.png"), b"invalid").unwrap();
        let dirs = [temp.path().to_owned()];
        for name in ["broken", "missing", "../outside"] {
            assert!(lookup(name, &dirs).is_none());
        }
    }
}

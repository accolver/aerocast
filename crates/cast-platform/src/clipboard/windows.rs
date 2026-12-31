//! Windows clipboard wire formats. Keep parsing untrusted offers independent of Win32 handles.
use super::{Policy, decode_image, private_format};
use std::io::Cursor;
use zeroize::Zeroizing;

/// A foreground sample can veto a copy or label an unattributed one, but cannot
/// stand in for a verified owner when unknown sources are disabled.
pub fn allows_source(policy: &Policy, owner: Option<&str>, foreground: Option<&str>) -> bool {
    policy.allows(owner) && foreground.is_none_or(|app| policy.allows(Some(app)))
}

pub fn allows_format(
    name: &str,
    plain_only: bool,
    history_flag: impl FnOnce() -> Option<u32>,
) -> bool {
    if name.eq_ignore_ascii_case("CanIncludeInClipboardHistory") {
        return history_flag() == Some(1);
    }
    if private_format(name) {
        return false;
    }
    !plain_only
        || !matches!(
            name.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "text/uri-list"
                | "public.file-url"
                | "filename"
                | "filenamew"
                | "filegroupdescriptor"
                | "filegroupdescriptorw"
                | "filecontents"
                | "shell idlist array"
                | "uniformresourcelocator"
                | "uniformresourcelocatorw"
        )
}

/// CF_UNICODETEXT and wide DROPFILES both use NUL-terminated little-endian UTF-16.
/// The end of a GlobalAlloc block can include allocator padding.
fn next_string(data: &mut &[u8], out: &mut String, cap: usize) -> Option<()> {
    let units = data
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]));
    let len = units.clone().position(|u| u == 0)?;
    for ch in char::decode_utf16(units.take(len)) {
        let ch = ch.ok()?;
        if out.len() + ch.len_utf8() > cap {
            return None;
        }
        out.push(ch);
    }
    *data = &data[(len + 1) * 2..];
    Some(())
}

pub fn text(mut data: &[u8], cap: usize) -> Option<Zeroizing<String>> {
    let mut out = Zeroizing::new(String::with_capacity(cap.min(data.len())));
    next_string(&mut data, &mut out, cap)?;
    (!out.is_empty()).then_some(out)
}

/// As for text/uri-list, history stores local paths as text, never as file operations.
pub fn files(data: &[u8], cap: usize) -> Option<Zeroizing<String>> {
    let header = data.get(..20)?;
    let offset = u32::from_le_bytes(header[..4].try_into().ok()?) as usize;
    if offset < 20 || !offset.is_multiple_of(2) || header[16..] == [0; 4] {
        return None;
    }
    let mut paths = data.get(offset..)?;
    let mut out = Zeroizing::new(String::new());
    while !paths.starts_with(&[0, 0]) {
        if !out.is_empty() {
            out.push('\n');
        }
        let start = out.len();
        next_string(&mut paths, &mut out, cap)?;
        let path = &out[start..];
        if !matches!(path.as_bytes(), [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic())
            || path.contains(['\r', '\n'])
        {
            return None;
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Reconstruct the file header with the actual pixel offset. V4/V5 store their
/// bitmasks *inside* the header, unlike a 40-byte BITMAPINFOHEADER.
pub fn decode_dib(data: &[u8], cap: usize) -> Option<String> {
    if data.len() > cap || data.len() < 40 {
        return None;
    }
    let field = |i| u32::from_le_bytes(data[i..i + 4].try_into().unwrap());
    let header = field(0);
    if !matches!(header, 40 | 52 | 56 | 108 | 124) {
        return None;
    }
    let depth = u16::from_le_bytes([data[14], data[15]]);
    let palette = match field(32) {
        0 if depth <= 8 => 1 << depth,
        n => n,
    };
    let masks = if header == 40 && field(16) == 3 {
        12
    } else {
        0
    };
    let offset = (14 + header + masks).checked_add(palette.checked_mul(4)?)?;
    let size = 14u32.checked_add(data.len().try_into().ok()?)?;
    if offset >= size {
        return None;
    }
    let mut bmp = Zeroizing::new(Vec::with_capacity(size as usize));
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&size.to_le_bytes());
    bmp.extend_from_slice(&[0; 4]);
    bmp.extend_from_slice(&offset.to_le_bytes());
    bmp.extend_from_slice(data);
    let item = super::decode("image/bmp", &bmp, cap.checked_add(14)?)?;
    (super::png_byte_len(&item)? <= cap).then_some(item)
}

/// Supply a packed DIB alongside PNG for applications using classic Win32 formats.
pub fn dib_from_png(png: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let image = decode_image(png)?.into_rgba8();
    let mut bmp = Zeroizing::new(Vec::new());
    image
        .write_to(&mut Cursor::new(&mut *bmp), image::ImageFormat::Bmp)
        .ok()?;
    // A packed DIB omits the 14-byte BITMAPFILEHEADER.
    bmp.drain(..14);
    Some(bmp)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(value: &str) -> Vec<u8> {
        value.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn owner_and_foreground_both_veto_but_only_owner_attests() {
        let mut policy = Policy {
            unknown: false,
            excluded: vec!["bitwarden.exe".into()],
            auto_ocr: false,
            epoch: 0,
            revision: 0,
            cap: 32,
        };
        let safe = Some("notepad.exe");
        let vault = Some("Bitwarden.EXE");
        assert!(allows_source(&policy, safe, None));
        assert!(!allows_source(&policy, None, safe));
        policy.unknown = true;
        assert!(allows_source(&policy, None, safe));
        assert!(!allows_source(&policy, vault, safe));
        assert!(!allows_source(&policy, safe, vault));
        assert!(!allows_source(&policy, None, vault));
    }

    #[test]
    fn only_explicit_opt_in_dword_permits_windows_history_flag() {
        for flag in [None, Some(0), Some(2), Some(1)] {
            assert_eq!(
                allows_format("CanIncludeInClipboardHistory", false, || flag),
                flag == Some(1)
            );
        }
        for name in [
            "ExcludeClipboardContentFromMonitorProcessing",
            "io.aerocast.self-echo",
            "x-kde-passwordManagerHint=secret",
            "org.nspasteboard.ConcealedType",
        ] {
            assert!(!allows_format(name, false, || unreachable!()));
        }
        for name in [
            "UniformResourceLocatorW",
            "Shell IDList Array",
            "text/uri-list;charset=utf-8",
        ] {
            assert!(!allows_format(name, true, || unreachable!()));
        }
    }

    #[test]
    fn unicode_text_is_bounded_and_cannot_forge_image_envelopes() {
        assert_eq!(&*text(&wide("🚀\0padding"), 4).unwrap(), "🚀");
        assert!(text(&wide("🚀\0"), 3).is_none());
        assert!(text(&wide("\0PNG forged\0"), 64).is_none());
        assert!(text(&wide("unterminated"), 64).is_none());
        assert!(text(&[0, 0xd8, 0, 0], 8).is_none());
    }

    #[test]
    fn dropfiles_requires_bounded_local_paths_and_double_terminator() {
        let mut data = vec![0; 20];
        data[0] = 20;
        data[16] = 1;
        data.extend(wide("C:\\a b\0D:\\b\0\0"));
        assert_eq!(&*files(&data, 16).unwrap(), "C:\\a b\nD:\\b");
        assert!(files(&data, 9).is_none());
        assert!(files(&data[..data.len() - 2], 64).is_none());
        data.truncate(20);
        data.extend(wide("\\\\server\\share\0\0"));
        assert!(files(&data, 64).is_none());
        data[0] = 255;
        assert!(files(&data, 64).is_none());
    }

    #[test]
    fn dib_roundtrip_uses_full_image_and_rejects_invalid_input() {
        let mut png = Cursor::new(Vec::new());
        let img = image::RgbaImage::from_pixel(3, 2, image::Rgba([16, 32, 128, 99]));
        img.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let dib = dib_from_png(png.get_ref()).unwrap();
        let item = decode_dib(&dib, 4096).unwrap();
        let result = super::super::png_bytes(&item).unwrap();
        assert_eq!(decode_image(&result).unwrap().into_rgba8(), img);
        assert!(decode_dib(&dib[..12], 4096).is_none());
        assert!(dib_from_png(b"not an image").is_none());
    }
}

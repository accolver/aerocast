//! Bounded native icon cache for Linux applications and macOS apps and file types.
//! Evicts deterministically via `window.drop_image` and purges/zeroizes keys on session lock.

use cast_protocol::IconSpec;
use gpui::{RenderImage, Window};
use std::collections::{HashMap, VecDeque};
#[cfg(target_os = "macos")]
use std::path::Path;
use std::sync::Arc;
use zeroize::Zeroize;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux::load_native_icon;

#[cfg(any(target_os = "macos", target_os = "linux"))]
const MAX_CACHED_ICONS: usize = 256;

#[derive(Default)]
pub(crate) struct IconCache {
    entries: HashMap<String, Option<Arc<RenderImage>>>,
    order: VecDeque<String>,
}

impl Drop for IconCache {
    fn drop(&mut self) {
        for (mut key, _) in self.entries.drain() {
            key.zeroize();
        }
        for key in &mut self.order {
            key.zeroize();
        }
        self.order.clear();
    }
}

impl IconCache {
    pub(crate) fn purge(&mut self, window: &mut Window) {
        for (mut key, img) in self.entries.drain() {
            key.zeroize();
            if let Some(render) = img {
                let _ = window.drop_image(render);
            }
        }
        for key in &mut self.order {
            key.zeroize();
        }
        self.order.clear();
    }

    pub(crate) fn get_or_load(
        &mut self,
        icon: &IconSpec,
        window: &mut Window,
    ) -> Option<Arc<RenderImage>> {
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let _ = (icon, window);
            return None;
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            let (cache_key, lookup_path) = cache_key_for(icon)?;
            if let Some(existing) = self.entries.get(&cache_key).cloned() {
                // LRU refresh: keep recently painted visible rows at the back so they cannot be evicted mid-frame.
                if let Some(pos) = self.order.iter().position(|k| k == &cache_key) {
                    if let Some(k) = self.order.remove(pos) {
                        self.order.push_back(k);
                    }
                }
                return existing;
            }
            let loaded = load_native_icon(lookup_path);
            while self.entries.len() >= MAX_CACHED_ICONS {
                let Some(mut oldest) = self.order.pop_front() else {
                    break;
                };
                if let Some((mut map_key, img)) = self.entries.remove_entry(&oldest) {
                    map_key.zeroize();
                    if let Some(render) = img {
                        let _ = window.drop_image(render);
                    }
                }
                oldest.zeroize();
            }
            self.order.push_back(cache_key.clone());
            self.entries.insert(cache_key, loaded.clone());
            loaded
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn cache_key_for(icon: &IconSpec) -> Option<(String, &str)> {
    match icon {
        IconSpec::AppPath(path) if !path.is_empty() => Some((format!("app:{path}"), path.as_str())),
        #[cfg(target_os = "macos")]
        IconSpec::FilePath { path, is_dir } if !path.is_empty() => {
            let p = Path::new(path);
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase());
            if matches!(
                ext.as_deref(),
                Some("app" | "bundle" | "framework" | "pkg" | "prefpane")
            ) {
                return Some((format!("app:{path}"), path.as_str()));
            }
            if *is_dir {
                let special = p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                    matches!(
                        n,
                        "Downloads"
                            | "Desktop"
                            | "Documents"
                            | "Applications"
                            | "Pictures"
                            | "Music"
                            | "Movies"
                            | "Public"
                    )
                });
                let key = if special {
                    format!("dir:{path}")
                } else {
                    "dir:_generic".to_string()
                };
                return Some((key, path.as_str()));
            }
            let key = ext
                .map(|e| format!("ext:{e}"))
                .unwrap_or_else(|| "ext:_none".to_string());
            Some((key, path.as_str()))
        }
        _ => None,
    }
}

#[cfg(target_os = "macos")]
fn load_native_icon(path: &str) -> Option<Arc<RenderImage>> {
    use objc2::AnyThread;
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::{
        NSBitmapImageRep, NSCalibratedRGBColorSpace, NSGraphicsContext, NSWorkspace,
    };
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

    const SIZE: usize = 48;
    objc2::exception::catch(|| autoreleasepool(|_| {
        let ns_path = NSString::from_str(path);
        let ns_image = NSWorkspace::sharedWorkspace().iconForFile(&ns_path);

        // SAFETY: Passing null planes tells AppKit to allocate and own the 48x48 RGBA buffer.
        let rep = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(),
                std::ptr::null_mut(),
                SIZE as isize,
                SIZE as isize,
                8,
                4,
                true,
                false,
                NSCalibratedRGBColorSpace,
                (SIZE * 4) as isize,
                32,
            )
        }?;

        let ctx = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
        NSGraphicsContext::saveGraphicsState_class();
        let drawn = objc2::exception::catch(std::panic::AssertUnwindSafe(|| {
            NSGraphicsContext::setCurrentContext(Some(&ctx));
            ns_image.drawInRect(NSRect::new(
                NSPoint::new(0.0, 0.0),
                NSSize::new(SIZE as f64, SIZE as f64),
            ));
        }));
        NSGraphicsContext::restoreGraphicsState_class();
        drawn.ok()?;

        let data_ptr = rep.bitmapData();
        if data_ptr.is_null()
            || rep.pixelsWide() != SIZE as isize
            || rep.pixelsHigh() != SIZE as isize
            || rep.samplesPerPixel() != 4
        {
            return None;
        }
        let bpr = usize::try_from(rep.bytesPerRow())
            .ok()
            .filter(|&b| b >= SIZE * 4)?;
        let total = bpr.checked_mul(SIZE)?;
        // SAFETY: `rep` owns `bpr * SIZE` bytes (verified against its live geometry) and outlives this slice.
        let raw = unsafe { std::slice::from_raw_parts(data_ptr, total) };
        let mut bgra = Vec::with_capacity(SIZE * SIZE * 4);
        for row in raw.chunks_exact(bpr).take(SIZE) {
            for px in row[..SIZE * 4].chunks_exact(4) {
                bgra.push(px[2]); // B
                bgra.push(px[1]); // G
                bgra.push(px[0]); // R
                bgra.push(px[3]); // A
            }
        }
        let img = image::RgbaImage::from_raw(SIZE as u32, SIZE as u32, bgra)?;
        Some(Arc::new(RenderImage::new(smallvec::smallvec![
            image::Frame::new(img)
        ])))
    })).ok().flatten()
}

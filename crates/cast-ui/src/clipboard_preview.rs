use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use gpui::{RenderImage, Window};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Weak, mpsc};
use zeroize::Zeroizing;

#[derive(Default)]
pub(super) struct RowImages(std::collections::BTreeMap<String, Option<Arc<RenderImage>>>);

impl RowImages {
    pub(super) fn retain(&mut self, snapshot: &UiSnapshot, window: &mut Window) {
        self.0.retain(|id, image| {
            let keep = snapshot.visible && matches!(&snapshot.active_view,
                Some(ViewNode::List { detail_pane: Some(pane), .. }) if pane.thumbnails.contains_key(id));
            if !keep && let Some(image) = image.take() {
                let _ = window.drop_image(image);
            }
            keep
        });
    }

    pub(super) fn get(
        &mut self,
        pane: &cast_protocol::DetailPane,
        id: &str,
    ) -> Option<Arc<RenderImage>> {
        let jpeg = pane.thumbnails.get(id)?;
        self.0
            .entry(id.to_owned())
            .or_insert_with(|| decode_row_thumb(jpeg))
            .clone()
    }
}

#[cfg(test)]
mod loading_tests;

const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_CACHED_PREVIEWS: usize = 16;
type Thumbnail = (u32, u32, Arc<RenderImage>);
type PreviewKey = (usize, u64, u64);

fn preview_key(value: &str) -> PreviewKey {
    use std::hash::{Hash, Hasher};
    let mut h1 = std::collections::hash_map::DefaultHasher::new();
    0x9e37_79b9_7f4a_7c15u64.hash(&mut h1);
    value.hash(&mut h1);
    let mut h2 = std::collections::hash_map::DefaultHasher::new();
    0xbf58_476d_1ce4_e5b9u64.hash(&mut h2);
    value.hash(&mut h2);
    (value.len(), h1.finish(), h2.finish())
}

pub(super) fn same_selection(a: &UiSnapshot, b: &UiSnapshot) -> bool {
    fn selection(snapshot: &UiSnapshot) -> Option<(FrameId, Option<usize>, Option<&str>, &str)> {
        let ViewNode::List {
            frame_id,
            selected_index,
            sections,
            detail_pane: Some(pane),
            ..
        } = snapshot.active_view.as_ref()?
        else {
            return None;
        };
        if !snapshot.visible || pane.plain_text {
            return None;
        }
        let id = selected_index
            .and_then(|index| results::item_at(sections, index))
            .map(|item| item.id.0.as_str());
        Some((*frame_id, *selected_index, id, &pane.markdown))
    }
    a.session_id == b.session_id
        && a.lock_epoch == b.lock_epoch
        && selection(a).is_some_and(|key| Some(key) == selection(b))
}

#[derive(Default)]
struct PreviewJob {
    generation: u64,
    cache_key: Option<PreviewKey>,
    value: Zeroizing<String>,
    current: Weak<()>,
}

struct PreviewResult {
    generation: u64,
    cache_key: Option<PreviewKey>,
    file: Option<ClipboardPreviewKind>,
    image: Option<Thumbnail>,
}

impl PreviewJob {
    fn load(self, classified: impl FnOnce(PreviewResult)) -> PreviewResult {
        let mut file = None;
        let image = if self.current.strong_count() == 0 {
            None
        } else if self.value.starts_with("\0PNG ") {
            let thumb = self.value.split('\n').nth(1).unwrap_or("");
            decode_jpeg_thumb(thumb)
                .or_else(|| decode_prefixed_png_thumb(thumb))
                .or_else(|| decode_envelope_png(&self.value))
        } else {
            file = classify_local_file(&self.value);
            match &file {
                Some(ClipboardPreviewKind::File {
                    path,
                    is_image_file: true,
                    ..
                }) if self.current.strong_count() != 0 => {
                    classified(PreviewResult {
                        generation: self.generation,
                        cache_key: None,
                        file: file.clone(),
                        image: None,
                    });
                    decode_file(path, &self.current)
                }
                _ => None,
            }
        };
        PreviewResult {
            generation: self.generation,
            cache_key: self.cache_key,
            file,
            image,
        }
    }
}

// File syscalls can block indefinitely. Keep them off GPUI's shared executor,
// with room for another selection even if a previous mount stops responding.
static FILE_LOADERS: AtomicUsize = AtomicUsize::new(0);
struct FileSlot;

impl FileSlot {
    fn reserve() -> Option<Self> {
        FILE_LOADERS
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                (count < 2).then_some(count + 1)
            })
            .ok()
            .map(|_| Self)
    }

    fn start(self, job: PreviewJob) -> mpsc::Receiver<PreviewResult> {
        let (send, receive) = mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("clipboard-preview".into())
            .spawn(move || {
                let result = job.load(|metadata| {
                    let _ = send.send(metadata);
                });
                drop(self);
                let _ = send.send(result);
            });
        receive
    }
}

impl Drop for FileSlot {
    fn drop(&mut self) {
        FILE_LOADERS.fetch_sub(1, Ordering::Relaxed);
    }
}

enum FileLoad {
    Waiting(PreviewJob),
    Reading(mpsc::Receiver<PreviewResult>),
}

enum FileStep {
    Wait,
    Publish(PreviewResult),
    Fallback,
    Done,
}

impl FileLoad {
    fn deadline(&self) -> Duration {
        match self {
            Self::Waiting(_) => Duration::from_millis(250),
            Self::Reading(_) => Duration::from_secs(2),
        }
    }

    fn poll(&mut self, elapsed: Duration, received: bool) -> FileStep {
        let expired = elapsed >= self.deadline();
        if let Self::Waiting(job) = self {
            if expired {
                return FileStep::Fallback;
            }
            let Some(slot) = FileSlot::reserve() else {
                return FileStep::Wait;
            };
            *self = Self::Reading(slot.start(std::mem::take(job)));
        }
        let Self::Reading(receiver) = self else {
            unreachable!()
        };
        match receiver.try_recv() {
            Ok(result) => FileStep::Publish(result),
            Err(mpsc::TryRecvError::Empty) if expired => FileStep::Fallback,
            Err(mpsc::TryRecvError::Empty) => FileStep::Wait,
            Err(mpsc::TryRecvError::Disconnected) if received => FileStep::Done,
            Err(mpsc::TryRecvError::Disconnected) => FileStep::Fallback,
        }
    }
}

#[derive(Default)]
pub(super) struct PreviewImageCache {
    generation: u64,
    current: Option<Arc<()>>,
    scheduled: bool,
    pending: Option<PreviewJob>,
    file: Option<ClipboardPreviewKind>,
    image: Option<Thumbnail>,
    decoded: Vec<(PreviewKey, Thumbnail)>,
    evicted: Vec<Arc<RenderImage>>,
}

impl PreviewImageCache {
    pub(super) fn purge(&mut self, window: &mut Window) {
        self.clear(|render| {
            let _ = window.drop_image(render);
        });
    }

    pub(super) fn reset_selection(&mut self, window: &mut Window) {
        self.release_evicted(window);
        self.clear_active(|render| {
            let _ = window.drop_image(render);
        });
    }

    fn release_evicted(&mut self, window: &mut Window) {
        for render in self.evicted.drain(..) {
            let _ = window.drop_image(render);
        }
    }

    fn clear_active(&mut self, mut release: impl FnMut(Arc<RenderImage>)) {
        self.generation = self.generation.wrapping_add(1);
        self.current = None;
        self.pending = None;
        self.file = None;
        if let Some((_, _, render)) = self.image.take()
            && !self.decoded.iter().any(|(_, (_, _, r))| Arc::ptr_eq(r, &render))
        {
            release(render);
        }
    }

    fn clear(&mut self, mut release: impl FnMut(Arc<RenderImage>)) {
        self.clear_active(&mut release);
        for render in self.evicted.drain(..) {
            release(render);
        }
        for (_, (_, _, render)) in self.decoded.drain(..) {
            release(render);
        }
    }

    fn request(&mut self, value: &str) -> bool {
        if self.current.is_some() {
            return false;
        }
        let is_clipboard_image = value.starts_with("\0PNG ");
        let cache_key = is_clipboard_image.then(|| preview_key(value));
        if let Some(key) = cache_key
            && let Some(pos) = self.decoded.iter().position(|(k, _)| *k == key)
        {
            let entry = self.decoded.remove(pos);
            self.image = Some(entry.1.clone());
            self.decoded.push(entry);
            self.current = Some(Arc::new(()));
            return false;
        }
        let current = self.current.insert(Arc::new(()));
        if !is_clipboard_image {
            self.file = Some(ClipboardPreviewKind::PendingFile);
        }
        self.pending = Some(PreviewJob {
            generation: self.generation,
            cache_key,
            value: Zeroizing::new(value.to_owned()),
            current: Arc::downgrade(current),
        });
        !std::mem::replace(&mut self.scheduled, true)
    }

    fn take_job(&mut self) -> Option<PreviewJob> {
        self.scheduled = false;
        self.pending.take()
    }

    fn finish(&mut self, result: PreviewResult) -> bool {
        if result.generation != self.generation {
            return false;
        }
        self.file = result.file;
        if let (Some(key), Some(thumb)) = (result.cache_key, result.image.as_ref()) {
            self.decoded.retain(|(k, _)| *k != key);
            self.decoded.push((key, thumb.clone()));
            while self.decoded.len() > MAX_CACHED_PREVIEWS {
                let (_, (_, _, old)) = self.decoded.remove(0);
                self.evicted.push(old);
            }
        }
        self.image = result.image;
        true
    }

    fn fallback(&mut self) {
        // Invalidate any late output and cancel the worker between syscalls.
        // Keep this selection cached so repaints don't restart timed-out I/O.
        self.generation = self.generation.wrapping_add(1);
        self.current = Some(Arc::new(()));
        if matches!(self.file, Some(ClipboardPreviewKind::PendingFile)) {
            self.file = Some(ClipboardPreviewKind::PlainText);
        }
    }

    fn schedule(&mut self, value: &str, cx: &mut Context<LauncherView>) {
        if !self.request(value) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(45))
                .await;
            let Ok(Some(job)) = this.update(cx, |view, _| {
                let cache = &mut view.preview_image;
                let job = cache.take_job()?;
                let latest = view.mailbox.latest.lock().expect("mailbox lock");
                if !same_selection(&view.snapshot, &latest.snapshot) {
                    cache.current = None;
                    return None;
                }
                Some(job)
            }) else {
                return;
            };
            let generation = job.generation;
            let publish = |result: Option<PreviewResult>, cx: &mut AsyncApp| {
                let _ = this.update(cx, |view, cx| {
                    let cache = &mut view.preview_image;
                    if cache.generation != generation {
                        return;
                    }
                    let latest = view.mailbox.latest.lock().expect("mailbox lock");
                    if !same_selection(&view.snapshot, &latest.snapshot) {
                        cache.current = None;
                    } else if let Some(result) = result {
                        if cache.finish(result) {
                            cx.notify();
                        }
                    } else {
                        cache.fallback();
                        cx.notify();
                    }
                });
            };
            if job.value.starts_with("\0PNG ") {
                let result = cx.background_spawn(async move { job.load(|_| {}) }).await;
                publish(Some(result), cx);
                return;
            }
            let current = job.current.clone();
            let mut load = FileLoad::Waiting(job);
            let started = Instant::now();
            let mut delay = 8;
            let mut received = false;
            while current.strong_count() != 0 {
                match load.poll(started.elapsed(), received) {
                    FileStep::Publish(result) => {
                        publish(Some(result), cx);
                        received = true;
                        delay = 8;
                    }
                    FileStep::Done => break,
                    FileStep::Fallback => {
                        publish(None, cx);
                        break;
                    }
                    FileStep::Wait => {
                        let remaining = load.deadline().saturating_sub(started.elapsed());
                        cx.background_executor()
                            .timer(Duration::from_millis(delay).min(remaining))
                            .await;
                        delay = (delay * 2).min(250);
                    }
                }
            }
        })
        .detach();
    }
}

fn decode_file(path: &Path, current: &Weak<()>) -> Option<Thumbnail> {
    use std::io::Read;
    let format = match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => image::ImageFormat::Png,
        "jpg" | "jpeg" => image::ImageFormat::Jpeg,
        _ => return None,
    };
    current.upgrade()?;
    let file = std::fs::File::open(path).ok()?;
    current.upgrade()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || !(1..=MAX_FILE_BYTES).contains(&meta.len()) {
        return None;
    }
    // Also cap the read if the file grows after the metadata check.
    current.upgrade()?;
    let mut bytes = Zeroizing::new(Vec::with_capacity(meta.len() as usize));
    let mut reader = file.take(MAX_FILE_BYTES + 1);
    let mut chunk = Zeroizing::new([0; 32 * 1024]);
    loop {
        current.upgrade()?;
        let n = reader.read(&mut *chunk).ok()?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..n]);
    }
    current.upgrade()?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return None;
    }
    decode_image_bytes(&bytes, format, 4096, 16 * 1024 * 1024)
}

fn decode_image_bytes(
    bytes: &[u8],
    format: image::ImageFormat,
    max_dim: u32,
    max_alloc: u64,
) -> Option<(u32, u32, Arc<RenderImage>)> {
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(max_dim);
    limits.max_image_height = Some(max_dim);
    limits.max_alloc = Some(max_alloc);
    reader.limits(limits);
    let decoded = reader.decode().ok()?;
    let (orig_w, orig_h) = (decoded.width(), decoded.height());
    let thumb = if orig_w > 896 || orig_h > 896 {
        decoded.thumbnail(896, 896)
    } else {
        decoded
    };
    let rgba = thumb.into_rgba8();
    let (rw, rh) = rgba.dimensions();
    if rw == 0 || rh == 0 {
        return None;
    }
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
    Some((rw, rh, render))
}

fn decode_row_thumb(line: &str) -> Option<Arc<RenderImage>> {
    // Match cast-platform's 1800-byte row JPEG budget. Check the actual
    // decoded dimensions as well as the untrusted envelope header.
    if line.len() > 2410 {
        return None;
    }
    let mut parts = line.strip_prefix("J:")?.splitn(3, ':');
    let w = parts.next()?.parse::<u32>().ok()?;
    let h = parts.next()?.parse::<u32>().ok()?;
    if !(1..=360).contains(&w) || !(1..=240).contains(&h) {
        return None;
    }
    let encoded = parts.next()?;
    if encoded.len() > 2400 {
        return None;
    }
    let bytes = Zeroizing::new(STANDARD.decode(encoded).ok()?);
    let (actual_w, actual_h, render) =
        decode_image_bytes(&bytes, image::ImageFormat::Jpeg, 360, 1024 * 1024)?;
    (actual_w == w && actual_h == h).then_some(render)
}

fn decode_jpeg_thumb(thumb_line: &str) -> Option<(u32, u32, Arc<RenderImage>)> {
    let rest = thumb_line.strip_prefix("J:")?;
    let mut parts = rest.splitn(3, ':');
    let w = parts.next()?.parse::<u32>().ok()?;
    let h = parts.next()?.parse::<u32>().ok()?;
    if !(1..=896).contains(&w) || !(1..=896).contains(&h) {
        return None;
    }
    let jpeg_bytes = Zeroizing::new(STANDARD.decode(parts.next()?).ok()?);
    let (_, _, render) =
        decode_image_bytes(&jpeg_bytes, image::ImageFormat::Jpeg, 896, 4 * 1024 * 1024)?;
    Some((w, h, render))
}

fn decode_prefixed_png_thumb(thumb_line: &str) -> Option<(u32, u32, Arc<RenderImage>)> {
    let rest = thumb_line.strip_prefix("P:")?;
    let png_bytes = Zeroizing::new(STANDARD.decode(rest.trim()).ok()?);
    decode_image_bytes(&png_bytes, image::ImageFormat::Png, 4096, 16 * 1024 * 1024)
}

fn decode_envelope_png(value: &str) -> Option<(u32, u32, Arc<RenderImage>)> {
    if !value.starts_with("\0PNG ") {
        return None;
    }
    let lines: Vec<&str> = value.split('\n').collect();
    let png_b64 = match lines.as_slice() {
        [_, thumb, b64]
            if thumb.contains(':')
                && !b64.is_empty()
                && !b64.starts_with("OCR:")
                && !b64.contains(':') =>
        {
            *b64
        }
        [_, thumb, ocr, b64]
            if thumb.contains(':')
                && ocr.starts_with("OCR:")
                && !b64.is_empty()
                && !b64.starts_with("OCR:")
                && !b64.contains(':') =>
        {
            *b64
        }
        _ => return None,
    };
    let png_bytes = Zeroizing::new(STANDARD.decode(png_b64).ok()?);
    decode_image_bytes(&png_bytes, image::ImageFormat::Png, 4096, 16 * 1024 * 1024)
}

/// Legacy fallback for 24x24 raw RGB thumbnails stored before JPEG preview encoding.
fn legacy_thumbnail(data: &str) -> Option<impl IntoElement> {
    let mut parts = data.split(':');
    let w = parts.next()?.parse::<usize>().ok()?;
    let h = parts.next()?.parse::<usize>().ok()?;
    if !(1..=24).contains(&w) || !(1..=24).contains(&h) {
        return None;
    }
    let encoded = parts.next()?;
    if encoded.len() != 4 * w * h {
        return None;
    }
    let rgb_data = Zeroizing::new(STANDARD.decode(encoded).ok()?);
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub alpha: Option<u8>,
}

impl ParsedColor {
    pub(crate) fn rgb_u32(&self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }

    pub(crate) fn hex_string(&self) -> String {
        match self.alpha {
            Some(a) => format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, a),
            None => format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b),
        }
    }

    pub(crate) fn rgb_string(&self) -> String {
        match self.alpha {
            Some(a) => {
                let af = (a as f32 / 255.0 * 100.0).round() / 100.0;
                format!("rgba({}, {}, {}, {af:.2})", self.r, self.g, self.b)
            }
            None => format!("rgb({}, {}, {})", self.r, self.g, self.b),
        }
    }

    pub(crate) fn hsl_string(&self) -> String {
        let (h, s, l) = rgb_to_hsl(self.r, self.g, self.b);
        format!("hsl({h}°, {s}%, {l}%)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ClipboardPreviewKind {
    PendingFile,
    Image {
        dimensions: String,
        has_ocr: bool,
    },
    Color(ParsedColor),
    Url {
        scheme: String,
        host: String,
    },
    File {
        name: String,
        size_bytes: u64,
        is_dir: bool,
        is_image_file: bool,
        path: PathBuf,
    },
    PlainText,
}

pub(crate) fn classify_preview(value: &str) -> ClipboardPreviewKind {
    if value.starts_with("\0PNG ") {
        let header = value
            .lines()
            .next()
            .unwrap_or("")
            .trim_start_matches('\0');
        let dimensions = header
            .strip_prefix("PNG")
            .unwrap_or(header)
            .trim()
            .to_owned();
        return ClipboardPreviewKind::Image {
            dimensions,
            has_ocr: ocr_snippet(value).is_some(),
        };
    }
    if let Some(color) = parse_color(value) {
        return ClipboardPreviewKind::Color(color);
    }
    if let Some((scheme, host)) = parse_http_url(value) {
        return ClipboardPreviewKind::Url { scheme, host };
    }
    ClipboardPreviewKind::PlainText
}

pub(crate) fn parse_color(input: &str) -> Option<ParsedColor> {
    let s = input.trim();
    if let Some(hex) = s.strip_prefix('#') {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        return match hex.len() {
            3 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                Some(ParsedColor { r, g, b, alpha: None })
            }
            4 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                let a = u8::from_str_radix(&hex[3..4], 16).ok()? * 17;
                Some(ParsedColor { r, g, b, alpha: Some(a) })
            }
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                Some(ParsedColor { r, g, b, alpha: None })
            }
            8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
                Some(ParsedColor { r, g, b, alpha: Some(a) })
            }
            _ => None,
        };
    }

    let lower = s.to_ascii_lowercase();
    if let Some(inner) = lower
        .strip_prefix("rgb(")
        .or_else(|| lower.strip_prefix("rgba("))
        .and_then(|r| r.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner
            .split([',', '/'])
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() != 3 && parts.len() != 4 {
            return None;
        }
        let r = parts[0].parse::<u8>().ok()?;
        let g = parts[1].parse::<u8>().ok()?;
        let b = parts[2].parse::<u8>().ok()?;
        let alpha = if parts.len() == 4 {
            Some(parse_alpha_component(parts[3])?)
        } else {
            None
        };
        return Some(ParsedColor { r, g, b, alpha });
    }

    if let Some(inner) = lower
        .strip_prefix("hsl(")
        .or_else(|| lower.strip_prefix("hsla("))
        .and_then(|r| r.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner
            .split([',', '/'])
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() != 3 && parts.len() != 4 {
            return None;
        }
        let h_str = parts[0].trim_end_matches("deg").trim_end_matches('°');
        let h = h_str.parse::<f32>().ok()?;
        let sat = parts[1].strip_suffix('%')?.trim().parse::<f32>().ok()?;
        let lig = parts[2].strip_suffix('%')?.trim().parse::<f32>().ok()?;
        if !(0.0..=360.0).contains(&h) || !(0.0..=100.0).contains(&sat) || !(0.0..=100.0).contains(&lig)
        {
            return None;
        }
        let (r, g, b) = hsl_to_rgb(h, sat / 100.0, lig / 100.0);
        let alpha = if parts.len() == 4 {
            Some(parse_alpha_component(parts[3])?)
        } else {
            None
        };
        return Some(ParsedColor { r, g, b, alpha });
    }

    None
}

fn parse_alpha_component(raw: &str) -> Option<u8> {
    if let Some(pct) = raw.strip_suffix('%') {
        let v = pct.trim().parse::<f32>().ok()?;
        if !(0.0..=100.0).contains(&v) {
            return None;
        }
        Some(((v / 100.0) * 255.0).round().clamp(0.0, 255.0) as u8)
    } else {
        let v = raw.parse::<f32>().ok()?;
        if !(0.0..=1.0).contains(&v) {
            return None;
        }
        Some((v * 255.0).round().clamp(0.0, 255.0) as u8)
    }
}

fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (u16, u8, u8) {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let l = (max + min) * 0.5;
    let delta = max - min;
    if delta < f32::EPSILON {
        return (0, 0, (l * 100.0).round() as u8);
    }
    let s = if l > 0.5 {
        delta / (2.0 - max - min)
    } else {
        delta / (max + min)
    };
    let mut h = if (max - rf).abs() < f32::EPSILON {
        ((gf - bf) / delta) + if gf < bf { 6.0 } else { 0.0 }
    } else if (max - gf).abs() < f32::EPSILON {
        ((bf - rf) / delta) + 2.0
    } else {
        ((rf - gf) / delta) + 4.0
    };
    h *= 60.0;
    (
        (h.round() as u16) % 360,
        (s * 100.0).round().clamp(0.0, 100.0) as u8,
        (l * 100.0).round().clamp(0.0, 100.0) as u8,
    )
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (u8, u8, u8) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let h_prime = (h % 360.0) / 60.0;
    let x = c * (1.0 - (h_prime % 2.0 - 1.0).abs());
    let (r1, g1, b1) = match h_prime as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c * 0.5;
    (
        ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

pub(crate) fn parse_http_url(input: &str) -> Option<(String, String)> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let (scheme, rest) = if let Some(r) = lower.strip_prefix("https://") {
        ("HTTPS", r)
    } else if let Some(r) = lower.strip_prefix("http://") {
        ("HTTP", r)
    } else {
        return None;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    let host = if host_port.starts_with('[') {
        host_port.split(']').next().unwrap_or("").trim_start_matches('[')
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    if host.is_empty() {
        return None;
    }
    let valid_host = host == "localhost"
        || (host.contains('.') && host.split('.').all(|label| !label.is_empty()));
    valid_host.then(|| (scheme.to_owned(), host.to_owned()))
}

fn classify_local_file(input: &str) -> Option<ClipboardPreviewKind> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.contains('\n') || trimmed.contains('\0') {
        return None;
    }
    let expanded = if let Some(rest) = trimmed.strip_prefix("~/") {
        std::env::home_dir()?.join(rest)
    } else if cast_platform::valid_file_search_path(trimmed) {
        PathBuf::from(trimmed)
    } else {
        return None;
    };
    // Clipboard text can be untrusted. Do not probe a network share or a
    // device when interpreting it as a local file name on Windows.
    #[cfg(windows)]
    if !matches!(
        expanded.components().next(),
        Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(), std::path::Prefix::Disk(_))
    ) || !expanded.is_absolute() {
        return None;
    }
    let meta = std::fs::metadata(&expanded).ok()?;
    let is_dir = meta.is_dir();
    let size_bytes = if is_dir { 0 } else { meta.len() };
    let name = expanded
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_owned)
        .unwrap_or_else(|| expanded.display().to_string());
    let is_image_file = meta.is_file()
        && size_bytes > 0
        && size_bytes <= MAX_FILE_BYTES
        && expanded
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg"));
    Some(ClipboardPreviewKind::File {
        name,
        size_bytes,
        is_dir,
        is_image_file,
        path: expanded,
    })
}

pub(crate) fn format_file_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn pane_column() -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(gpui::relative(0.58))
        .h_full()
        .min_h_0()
        .p(px(16.))
        .gap(px(6.))
        .overflow_hidden()
        .text_sm()
}

fn preview_region() -> gpui::Div {
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .gap(px(6.))
        .overflow_hidden()
}

fn information_section(
    info: Vec<cast_protocol::MetadataEntry>,
    muted: gpui::Rgba,
    panel_bg: gpui::Rgba,
    panel_muted: gpui::Rgba,
    panel_fg: gpui::Rgba,
) -> gpui::Div {
    let mut information = div().flex().flex_col().flex_none().text_xs().child(
        div()
            .px(px(8.))
            .py(px(4.))
            .text_color(muted)
            .child("Information"),
    );
    for (index, entry) in info.into_iter().enumerate() {
        information = information.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(8.))
                .py(px(4.))
                .gap(px(10.))
                .rounded(px(5.))
                .when(index % 2 == 0, |d| d.bg(panel_bg))
                .child(div().text_color(panel_muted).child(entry.label))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(panel_fg)
                        .child(entry.value),
                ),
        );
    }
    information
}

pub(super) fn pane(
    pane: &cast_protocol::DetailPane,
    cache: &mut PreviewImageCache,
    window: &mut Window,
    cx: &mut Context<LauncherView>,
    muted: gpui::Rgba,
    theme: &theme::Theme,
) -> gpui::Div {
    let value = &pane.markdown;
    let border = rgb(theme.border);
    let panel_bg = rgb(theme.panel);
    let accent_bg = rgb(theme.accent);
    let accent_fg = rgb(theme::readable(0xffffff, theme.accent));
    let panel_fg = rgb(theme::readable(theme.text, theme.panel));
    let panel_muted = rgb(theme::readable(theme.muted, theme.panel));

    cache.release_evicted(window);
    let col = pane_column();
    let mut preview = preview_region();
    let kind = if pane.plain_text {
        ClipboardPreviewKind::PlainText
    } else {
        let trimmed = value.trim_start();
        if value.starts_with("\0PNG ") || trimmed.starts_with('/') || trimmed.starts_with("~/") {
            cache.schedule(value, cx);
        }
        cache
            .file
            .clone()
            .unwrap_or_else(|| classify_preview(value))
    };
    let mut info = pane.metadata.clone();
    // Clipboard rows lead with Source; other detail panes may have no metadata.
    let after_source = usize::from(info.first().is_some_and(|entry| entry.label == "Source"));
    let kind_name = match &kind {
        ClipboardPreviewKind::Image {
            dimensions,
            has_ocr,
        } => {
            info.insert(
                after_source,
                cast_protocol::MetadataEntry {
                    label: "Dimensions".into(),
                    value: dimensions.clone(),
                },
            );
            if *has_ocr { "Image · OCR" } else { "Image" }
        }
        ClipboardPreviewKind::Color(_) => "Color",
        ClipboardPreviewKind::Url { .. } => "Link",
        ClipboardPreviewKind::PendingFile | ClipboardPreviewKind::File { .. } => "File",
        ClipboardPreviewKind::PlainText => "Text",
    };
    info.insert(
        after_source,
        cast_protocol::MetadataEntry {
            label: "Type".into(),
            value: kind_name.into(),
        },
    );
    match kind {
        ClipboardPreviewKind::Image { .. } => {
            if let Some((w, h, render)) = cache.image.clone() {
                let max_w = (f32::from(window.viewport_size().width) * 0.58 - 34.).max(1.);
                let max_h = (f32::from(window.viewport_size().height) - 300.).max(72.);
                let scale = (max_w / w as f32).min(max_h / h as f32).min(1.0);
                let disp_w = (w as f32 * scale).max(16.0);
                let disp_h = (h as f32 * scale).max(16.0);
                preview = preview.child(
                    div()
                        .flex()
                        .justify_center()
                        .flex_shrink_0()
                        .child(
                            img(render)
                                .w(px(disp_w))
                                .h(px(disp_h))
                                .rounded(px(6.0))
                                .flex_shrink_0(),
                        ),
                );
            } else if let Some(thumb_line) = value.split('\n').nth(1) {
                if let Some(thumb) = legacy_thumbnail(thumb_line) {
                    preview = preview.child(thumb);
                }
            }
            if let Some(ocr) = ocr_snippet(value) {
                preview = preview.child(
                    div()
                        .id("clipboard-ocr-text")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .text_xs()
                        .text_color(muted)
                        .child(ocr.to_owned()),
                );
            }
        }
        ClipboardPreviewKind::Color(color) => {
            cache.reset_selection(window);
            let swatch_rgb = color.rgb_u32();
            let swatch_fg = rgb(theme::readable(0xffffff, swatch_rgb));
            let hex = color.hex_string();
            let rgb_str = color.rgb_string();
            let hsl_str = color.hsl_string();
            preview = preview
                .child(
                    div()
                        .w_full()
                        .h(px(76.0))
                        .flex_shrink_0()
                        .rounded(px(8.0))
                        .bg(rgb(swatch_rgb))
                        .border_1()
                        .border_color(border)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_base()
                        .text_color(swatch_fg)
                        .child(SharedString::from(hex.clone())),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .p(px(10.0))
                        .rounded(px(8.0))
                        .bg(panel_bg)
                        .border_1()
                        .border_color(border)
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .text_xs()
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .child(div().text_color(panel_muted).child("HEX"))
                                .child(
                                    div()
                                        .font_family("monospace")
                                        .text_color(panel_fg)
                                        .child(SharedString::from(hex)),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .child(div().text_color(panel_muted).child("RGB"))
                                .child(
                                    div()
                                        .font_family("monospace")
                                        .text_color(panel_fg)
                                        .child(SharedString::from(rgb_str)),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .child(div().text_color(panel_muted).child("HSL"))
                                .child(
                                    div()
                                        .font_family("monospace")
                                        .text_color(panel_fg)
                                        .child(SharedString::from(hsl_str)),
                                ),
                        ),
                );
        }
        ClipboardPreviewKind::Url { scheme, host } => {
            cache.reset_selection(window);
            preview = preview
                .child(
                    div()
                        .flex_shrink_0()
                        .p(px(10.0))
                        .rounded(px(8.0))
                        .bg(panel_bg)
                        .border_1()
                        .border_color(border)
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .bg(accent_bg)
                                        .text_color(accent_fg)
                                        .text_xs()
                                        .child("LINK"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(panel_muted)
                                        .child(SharedString::from(scheme)),
                                ),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_sm()
                                .text_color(panel_fg)
                                .child(SharedString::from(host)),
                        ),
                )
                .child(
                    div()
                        .font_family("monospace")
                        .text_xs()
                        .text_color(muted)
                        .child(value.clone()),
                );
        }
        ClipboardPreviewKind::File {
            name,
            size_bytes,
            is_dir,
            is_image_file,
            ..
        } => {
            let badge = if is_dir { "FOLDER" } else { "FILE" };
            let detail_text = if is_dir {
                "Directory".to_owned()
            } else {
                format_file_size(size_bytes)
            };
            preview = preview.child(
                div()
                    .flex_shrink_0()
                    .p(px(10.0))
                    .rounded(px(8.0))
                    .bg(panel_bg)
                    .border_1()
                    .border_color(border)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .bg(accent_bg)
                                    .text_color(accent_fg)
                                    .text_xs()
                                    .child(badge),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(panel_muted)
                                    .child(SharedString::from(detail_text)),
                            ),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .text_color(panel_fg)
                            .child(SharedString::from(name)),
                    ),
            );
            if is_image_file {
                if let Some((w, h, render)) = cache.image.clone() {
                    let max_w = (f32::from(window.viewport_size().width) * 0.58 - 34.).max(1.);
                    let max_h = 170.0f32;
                    let scale = (max_w / w as f32).min(max_h / h as f32).min(1.0);
                    let disp_w = (w as f32 * scale).max(16.0);
                    let disp_h = (h as f32 * scale).max(16.0);
                    preview = preview.child(
                        img(render)
                            .w(px(disp_w))
                            .h(px(disp_h))
                            .rounded(px(6.0))
                            .flex_shrink_0(),
                    );
                }
            }
            preview = preview.child(
                div()
                    .font_family("monospace")
                    .text_xs()
                    .text_color(muted)
                    .child(value.clone()),
            );
        }
        ClipboardPreviewKind::PendingFile | ClipboardPreviewKind::PlainText => {
            preview = preview.child(
                div()
                    .id("clipboard-text")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .font_family("monospace")
                    .child(value.clone()),
            );
        }
    }
    let information = information_section(info, muted, panel_bg, panel_muted, panel_fg);
    col.child(preview).child(information)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_classification_and_formatting() {
        let hex = classify_preview("#FF5733");
        let ClipboardPreviewKind::Color(c) = hex else {
            panic!("expected color, got {hex:?}");
        };
        assert_eq!((c.r, c.g, c.b, c.alpha), (255, 87, 51, None));
        assert_eq!(c.hex_string(), "#FF5733");
        assert_eq!(c.rgb_string(), "rgb(255, 87, 51)");
        assert_eq!(c.hsl_string(), "hsl(11°, 100%, 60%)");

        let short_hex = parse_color("#0f8").unwrap();
        assert_eq!((short_hex.r, short_hex.g, short_hex.b), (0, 255, 136));

        let rgb_c = parse_color("rgb(16, 185, 129)").unwrap();
        assert_eq!(rgb_c.hex_string(), "#10B981");

        let rgba_c = parse_color("rgba(255, 0, 0, 0.5)").unwrap();
        assert_eq!(rgba_c.alpha, Some(128));
        assert!(rgba_c.rgb_string().starts_with("rgba(255, 0, 0,"));

        let hsl_c = parse_color("hsl(240, 100%, 50%)").unwrap();
        assert_eq!((hsl_c.r, hsl_c.g, hsl_c.b), (0, 0, 255));
        assert_eq!(hsl_c.hex_string(), "#0000FF");
    }

    #[test]
    fn url_classification_extracts_scheme_and_host() {
        assert_eq!(
            classify_preview("https://docs.rs/gpui/latest/gpui/"),
            ClipboardPreviewKind::Url {
                scheme: "HTTPS".into(),
                host: "docs.rs".into(),
            }
        );
        assert_eq!(
            classify_preview("http://localhost:8080/api"),
            ClipboardPreviewKind::Url {
                scheme: "HTTP".into(),
                host: "localhost".into(),
            }
        );
        assert_eq!(
            classify_preview("https://example.com with spaces"),
            ClipboardPreviewKind::PlainText
        );
    }

    #[test]
    fn local_file_and_image_envelope_classification_and_size_formatting() {
        assert_eq!(format_file_size(512), "512 B");
        assert_eq!(format_file_size(2048), "2.0 KB");
        assert_eq!(format_file_size(3 * 1024 * 1024), "3.0 MB");

        let tmp = std::env::temp_dir().join("aerocast_preview_test_file.txt");
        std::fs::write(&tmp, b"hello aerocast").unwrap();
        let kind = classify_preview(&tmp.to_string_lossy());
        let loaded = classify_local_file(&tmp.to_string_lossy());
        let _ = std::fs::remove_file(&tmp);
        // The first frame must not depend on filesystem metadata.
        assert_eq!(kind, ClipboardPreviewKind::PlainText);
        assert!(matches!(
            loaded,
            Some(ClipboardPreviewKind::File {
                ref name, size_bytes: 14, is_dir: false, is_image_file: false, ..
            }) if name == "aerocast_preview_test_file.txt"
        ));

        let img_kind = classify_preview("\0PNG 842×420\nJ:24:12:AAAA\nOCR:Hello World");
        assert_eq!(
            img_kind,
            ClipboardPreviewKind::Image {
                dimensions: "842×420".into(),
                has_ocr: true,
            }
        );
    }

    #[test]
    fn preview_region_absorbs_vertical_space_so_metadata_stays_anchored_to_bottom() {
        let mut col = pane_column();
        let col_style = col.style();
        assert_eq!(col_style.flex_direction, Some(gpui::FlexDirection::Column));
        assert_eq!(col_style.size.height, Some(gpui::relative(1.0).into()));
        assert_eq!(col_style.min_size.height, Some(px(0.).into()));

        let mut preview = preview_region();
        let preview_style = preview.style();
        assert_eq!(preview_style.flex_grow, Some(1.0));
        assert_eq!(preview_style.flex_shrink, Some(1.0));
        assert_eq!(preview_style.min_size.height, Some(px(0.).into()));

        let mut info = information_section(
            vec![cast_protocol::MetadataEntry {
                label: "Source".into(),
                value: "Shottr".into(),
            }],
            rgb(0x888888),
            rgb(0x222222),
            rgb(0x999999),
            rgb(0xffffff),
        );
        let info_style = info.style();
        assert_eq!(info_style.flex_grow, Some(0.0));
        assert_eq!(info_style.flex_shrink, Some(0.0));
    }
}

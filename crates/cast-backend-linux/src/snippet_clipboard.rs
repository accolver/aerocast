//! One foreground X11 selection read. No clipboard history, files, or fallback
//! format conversions. A dedicated connection isolates events and properties.
use cast_platform::{ClipboardCapture, ClipboardSensitivity, ClipboardTextPolicy};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::sync_channel,
};
use std::time::{Duration, Instant};
use x11rb::protocol::xproto::{Atom, AtomEnum, GetPropertyReply, Window};
use zeroize::Zeroizing;

mod x11;

const MAX_TEXT: usize = 1024 * 1024;
const MAX_CLASS: usize = 1024;
const MAX_TARGETS: usize = 128;

pub(super) fn read(policy: &ClipboardTextPolicy) -> Option<ClipboardCapture> {
    static BUSY: AtomicBool = AtomicBool::new(false);
    if policy.max_bytes == 0 || !policy.live() {
        return None;
    }
    let policy = ClipboardTextPolicy {
        excluded_apps: policy.excluded_apps.clone(),
        max_bytes: policy.max_bytes.min(MAX_TEXT),
        deadline: policy.deadline.min(Instant::now() + Duration::from_secs(2)),
        cancelled: policy.cancelled.clone(),
    };
    bounded(&BUSY, policy.deadline, move || {
        let mut x = x11::Selection::open(&policy)?;
        fetch(&mut x, &policy)
    })
}

// x11rb's connect and synchronous replies can block even when event polling
// has a deadline. Never strand the shared clipboard worker or accumulate
// threads if DISPLAY stops answering. A stuck exchange disables further reads.
fn bounded(
    busy: &'static AtomicBool,
    deadline: Instant,
    job: impl FnOnce() -> Option<ClipboardCapture> + Send + 'static,
) -> Option<ClipboardCapture> {
    struct Permit(&'static AtomicBool);
    impl Drop for Permit {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }
    if Instant::now() >= deadline || busy.swap(true, Ordering::AcqRel) {
        return None;
    }
    let permit = Permit(busy);
    let (tx, rx) = sync_channel(1);
    std::thread::Builder::new()
        .name("snippet-x11".into())
        .spawn(move || {
            let result = if Instant::now() < deadline {
                job()
            } else {
                None
            };
            drop(permit);
            let _ = tx.try_send(result);
        })
        .ok()?;
    let result = rx
        .recv_timeout(deadline.checked_duration_since(Instant::now())?)
        .ok()??;
    (Instant::now() < deadline).then_some(result)
}

trait Transport {
    fn owner(&mut self) -> Option<(Window, GetPropertyReply)>;
    fn targets(&mut self) -> Option<GetPropertyReply>;
    fn name(&mut self, atom: Atom) -> Option<String>;
    fn request_data(&mut self, target: Atom) -> Option<()>;
    fn retrieve_data(&mut self, cap: usize) -> Option<GetPropertyReply>;
}

fn complete(reply: &GetPropertyReply, kind: Atom, format: u8, cap: usize) -> bool {
    reply.type_ == kind
        && reply.format == format
        && reply.bytes_after == 0
        && !reply.value.is_empty()
        && reply.value.len() <= cap
        && (reply.value_len as usize).checked_mul(usize::from(format / 8))
            == Some(reply.value.len())
}

#[derive(PartialEq)]
struct Owner {
    window: Window,
    instance: String,
    class: String,
}

fn identity(x: &mut impl Transport, p: &ClipboardTextPolicy) -> Option<Owner> {
    if !p.live() {
        return None;
    }
    let (window, reply) = x.owner()?;
    if window == 0 || !complete(&reply, AtomEnum::STRING.into(), 8, MAX_CLASS) {
        return None;
    }
    let raw = std::str::from_utf8(&reply.value).ok()?.strip_suffix('\0')?;
    let (instance, class) = raw.split_once('\0')?;
    for id in [instance, class] {
        if id.trim().is_empty()
            || !id.is_ascii()
            || id.chars().any(char::is_control)
            || p.excluded_apps
                .iter()
                .any(|s| s.trim().eq_ignore_ascii_case(id.trim()))
        {
            return None;
        }
    }
    Some(Owner {
        window,
        instance: instance.into(),
        class: class.into(),
    })
}

fn plain_text_target(x: &mut impl Transport, p: &ClipboardTextPolicy) -> Option<Atom> {
    let targets = x.targets()?;
    if !complete(&targets, AtomEnum::ATOM.into(), 32, MAX_TARGETS * 4) {
        return None;
    }
    let mut best = None;
    for atom in targets.value32()? {
        if atom == 0 || !p.live() {
            return None;
        }
        // Inspect the entire offer even after finding UTF8_STRING. An allowlist
        // rejects mixed file/image offers, private hints and unknown markers.
        let priority = match x.name(atom)?.to_ascii_lowercase().as_str() {
            "utf8_string" => 3,
            "text/plain;charset=utf-8" | "text/plain; charset=utf-8" => 2,
            "text/plain" => 1,
            "targets" | "timestamp" | "multiple" | "save_targets" | "string" | "text"
            | "compound_text" => continue,
            _ => return None,
        };
        if best.is_none_or(|(rank, _)| priority > rank) {
            best = Some((priority, atom));
        }
    }
    best.map(|(_, atom)| atom)
}

fn fetch(x: &mut impl Transport, p: &ClipboardTextPolicy) -> Option<ClipboardCapture> {
    let cap = p.max_bytes.min(MAX_TEXT);
    if cap == 0 {
        return None;
    }
    let owner = identity(x, p)?;
    if !p.live() {
        return None;
    }
    let target = plain_text_target(x, p)?;
    if identity(x, p)? != owner || !p.live() {
        return None;
    }
    x.request_data(target)?;
    if !p.live() {
        return None;
    }
    let reply = x.retrieve_data(cap)?;
    let valid = complete(&reply, target, 8, cap);
    let raw = Zeroizing::new(reply.value);
    if !valid || identity(x, p)? != owner || raw.contains(&0) {
        return None;
    }
    let capture = ClipboardCapture {
        text: std::str::from_utf8(&raw).ok()?.into(),
        source_app_id: Some(owner.class),
        sensitivity: ClipboardSensitivity::Normal,
        echo_nonce: None,
    };
    p.permits(&capture).then_some(capture)
}

#[cfg(test)]
mod tests;

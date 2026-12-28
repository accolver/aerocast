// Included in macos_native to share Carbon FFI. Carbon delivers application
// events on the main thread; neither raw handles nor the map cross threads.
type Callback = std::sync::Arc<dyn Fn() + Send + Sync>;

struct Binding {
    reference: EventHotKeyRef,
    command: bool,
    callback: Callback,
}

thread_local! {
    static BINDINGS: std::cell::RefCell<std::collections::BTreeMap<u32, Binding>> = const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
    static NEXT_ID: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static INSTALLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

extern "C" fn hotkey_trampoline(
    _next: EventHandlerCallRef,
    event: EventRef,
    _data: *mut c_void,
) -> OSStatus {
    const UNHANDLED: OSStatus = -9874;
    std::panic::catch_unwind(|| {
        let mut key = EventHotKeyID {
            signature: 0,
            id: 0,
        };
        // SAFETY: Carbon supplies a live event. The direct object type is
        // typeEventHotKeyID; the buffer is a matching repr(C) struct.
        let status = unsafe {
            GetEventParameter(
                event,
                u32::from_be_bytes(*b"----"),
                u32::from_be_bytes(*b"hkid"),
                std::ptr::null_mut(),
                std::mem::size_of_val(&key),
                std::ptr::null_mut(),
                &mut key,
            )
        };
        if status != 0 || key.signature != u32::from_be_bytes(*b"ACST") {
            return UNHANDLED;
        }
        let callback = BINDINGS.with(|map| map.borrow().get(&key.id).map(|b| b.callback.clone()));
        if let Some(callback) = callback {
            callback();
            0
        } else {
            UNHANDLED
        }
    })
    .unwrap_or(UNHANDLED)
}

/// Replace only command bindings. Unique ids make trailing events from old
/// registrations harmless, even after assigning their chord to another command.
pub fn replace_command_hotkeys(
    chords: Vec<String>,
    trigger: impl Fn(String) + Send + Sync + 'static,
    failed: impl Fn(String) + Send + Sync + 'static,
) {
    use std::sync::Arc;
    let trigger = Arc::new(trigger);
    let apply = move || {
        let removed: Vec<EventHotKeyRef> = BINDINGS.with(|map| {
            let mut map = map.borrow_mut();
            let mut refs = Vec::new();
            map.retain(|_, binding| {
                if !binding.command {
                    return true;
                }
                refs.push(binding.reference);
                false
            });
            refs
        });
        for reference in removed {
            // SAFETY: these handles are live and owned by the main thread.
            let status = unsafe { UnregisterEventHotKey(reference) };
            if status != 0 {
                failed(format!(
                    "UnregisterEventHotKey failed with OSStatus {status}"
                ));
            }
        }
        for spec in &chords {
            let chord = spec.clone();
            let send = trigger.clone();
            if let Err(error) = install(spec, true, Arc::new(move || send(chord.clone()))) {
                failed(error.to_string());
            }
        }
    };
    if MainThreadMarker::new().is_some() {
        apply();
    } else {
        let block = block2::RcBlock::new(move || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(&apply));
        });
        // SAFETY: the queue copies a heap block owning only Send + 'static data.
        unsafe { objc2_foundation::NSOperationQueue::mainQueue().addOperationWithBlock(&block) };
    }
}

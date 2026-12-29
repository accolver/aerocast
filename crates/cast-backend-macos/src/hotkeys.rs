// Included in macos_native to share Carbon FFI. Carbon delivers application
// events on the main thread; neither raw handles nor the map cross threads.
type Callback = std::sync::Arc<dyn Fn() + Send + Sync>;

struct Binding {
    reference: EventHotKeyRef,
    command: Option<CommandHotkey>,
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

/// Acquire replacements before releasing obsolete handles. Callbacks carry
/// both the physical chord and its owner across the main-thread/daemon hop.
pub fn replace_command_hotkeys(
    configured: std::collections::BTreeMap<String, String>,
    available: HashSet<String>,
    trigger: impl Fn(CommandHotkey) + Send + Sync + 'static,
    failed: impl Fn(String) + Send + Sync + 'static,
) {
    use std::sync::Arc;
    let trigger = Arc::new(trigger);
    let apply = move || {
        let previous = BINDINGS.with(|map| {
            map.borrow()
                .values()
                .filter_map(|b| {
                    let key = b.command.as_ref()?;
                    Some((key.chord.clone(), key.clone()))
                })
                .collect()
        });
        let callback = |key: CommandHotkey| -> Callback {
            let send = trigger.clone();
            Arc::new(move || send(key.clone()))
        };
        let (active, mut failures) = hotkey_policy::reconcile(
            &previous,
            &configured,
            |key| available.contains(key),
            |key| {
                install(&key.chord, Some(key.clone()), callback(key.clone()))
                    .map_err(|e| e.to_string())
            },
        );
        let removed = BINDINGS.with(|map| {
            let mut refs = Vec::new();
            map.borrow_mut().retain(|_, binding| {
                let Some(old) = &mut binding.command else {
                    return true;
                };
                if let Some(key) = active.get(&old.chord) {
                    if old != key {
                        old.clone_from(key);
                        binding.callback = callback(key.clone());
                    }
                    return true;
                }
                refs.push((old.chord.clone(), binding.reference));
                false
            });
            refs
        });
        for (chord, reference) in removed {
            // SAFETY: these handles are live and owned by the main thread.
            let status = unsafe { UnregisterEventHotKey(reference) };
            if status != 0 {
                failures.push(format!("{chord}: unregister failed with OSStatus {status}"));
            }
        }
        if !failures.is_empty() {
            failed(failures.join("; "));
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

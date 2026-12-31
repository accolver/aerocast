// Included in macos_native to share Carbon FFI. Carbon delivers application
// events on the main thread; neither raw handles nor the map cross threads.
type Callback = std::sync::Arc<dyn Fn() + Send + Sync>;

struct Binding {
    reference: EventHotKeyRef,
    chord: Option<String>,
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

struct Carbon(std::sync::Arc<dyn Fn(&str) + Send + Sync>);

impl cast_platform::hotkey::Registrar for Carbon {
    fn register(&mut self, chord: &str) -> Result<(), String> {
        let send = self.0.clone();
        let key = chord.to_owned();
        install(
            chord,
            Some(key.clone()),
            std::sync::Arc::new(move || send(&key)),
        )
        .map_err(|e| e.to_string())
    }

    fn unregister(&mut self, chord: &str) -> Result<(), String> {
        BINDINGS.with(|map| {
            let mut map = map.borrow_mut();
            let Some((&id, binding)) = map.iter().find(|(_, b)| b.chord.as_deref() == Some(chord))
            else {
                return Ok(());
            };
            // SAFETY: handles are live and owned by the main thread.
            let status = unsafe { UnregisterEventHotKey(binding.reference) };
            map.remove(&id);
            if status == 0 {
                Ok(())
            } else {
                Err(format!("OSStatus {status}"))
            }
        })
    }
}

/// Run the shared registration update on Carbon's owning thread.
pub fn replace_command_hotkeys(
    trigger: impl Fn(&str) + Send + Sync + 'static,
    update: impl Fn(&mut dyn cast_platform::hotkey::Registrar) + Send + Sync + 'static,
) {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    static LATEST: AtomicU64 = AtomicU64::new(0);
    let revision = LATEST.fetch_add(1, Ordering::AcqRel) + 1;
    let trigger = Arc::new(trigger);
    let apply = move || {
        // An older queued reload must not overwrite a newer set of registrations.
        if LATEST.load(Ordering::Acquire) != revision {
            return;
        }
        update(&mut Carbon(trigger.clone()));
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

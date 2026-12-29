//! All status item and target ownership stays on the AppKit main thread.
use objc2::{
    DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained, runtime::AnyObject, sel,
};
use objc2_app_kit::{NSImage, NSStatusBar, NSStatusItem, NSVariableStatusItemLength};
use objc2_foundation::{MainThreadMarker, NSObject, NSOperationQueue, ns_string};
use std::cell::RefCell;

define_class!(
    // SAFETY: NSObject has no additional subclassing requirements.
    #[unsafe(super = NSObject)]
    #[name = "AeroCastStatusTarget"]
    #[thread_kind = MainThreadOnly]
    #[ivars = fn()]
    struct Target;

    impl Target {
        #[unsafe(method(toggle:))]
        fn toggle(&self, _sender: &AnyObject) {
            (self.ivars())();
        }
    }
);

type Item = (Retained<NSStatusItem>, Retained<Target>);
thread_local! {
    static ITEM: RefCell<Option<Item>> = const { RefCell::new(None) };
}

pub fn set_visible(show: bool, toggle: fn(), report: fn(Option<bool>)) {
    let block = block2::RcBlock::new(move || {
        let mtm = MainThreadMarker::new().expect("main queue");
        ITEM.with_borrow_mut(|slot| {
            let bar = NSStatusBar::systemStatusBar();
            if !show {
                if let Some((item, _target)) = slot.take() {
                    bar.removeStatusItem(&item);
                }
            } else if slot.is_none() {
                let item = bar.statusItemWithLength(NSVariableStatusItemLength);
                if let Some(button) = item.button(mtm) {
                    let target = Target::alloc(mtm).set_ivars(toggle);
                    // SAFETY: NSObject init on a newly allocated main-thread target.
                    let target: Retained<Target> = unsafe { msg_send![super(target), init] };
                    if objc2::available!(macos = 11.0)
                        && let Some(icon) =
                            NSImage::imageWithSystemSymbolName_accessibilityDescription(
                                ns_string!("paperplane.fill"),
                                Some(ns_string!("Toggle AeroCast")),
                            )
                    {
                        button.setImage(Some(&icon));
                    } else {
                        button.setTitle(ns_string!("A"));
                    }
                    button.setToolTip(Some(ns_string!("Toggle AeroCast")));
                    // SAFETY: the retained target implements toggle: and lives with the item.
                    unsafe {
                        button.setTarget(Some(&target));
                        button.setAction(Some(sel!(toggle:)));
                    }
                    *slot = Some((item, target));
                } else {
                    bar.removeStatusItem(&item);
                }
            }
            report((slot.is_some() == show).then_some(show));
        });
    });
    // SAFETY: the queue copies the block; only function pointers and a bool cross threads.
    unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&block) };
}

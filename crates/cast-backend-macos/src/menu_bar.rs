//! All status item and target ownership stays on the AppKit main thread.
use objc2::{
    AnyThread, DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::AnyObject, sel,
};
use objc2_app_kit::{NSImage, NSStatusBar, NSStatusItem, NSVariableStatusItemLength};
use objc2_foundation::{
    MainThreadMarker, NSData, NSObject, NSOperationQueue, NSSize, ns_string,
};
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

pub(crate) fn app_icon_image() -> Option<Retained<NSImage>> {
    let data = NSData::with_bytes(cast_platform::app_icon::APP_ICON_128_PNG);
    NSImage::initWithData(NSImage::alloc(), &data)
}

fn status_bar_icon() -> Option<Retained<NSImage>> {
    let data = NSData::with_bytes(cast_platform::app_icon::MACOS_TRAY_TEMPLATE_PNG);
    let icon = NSImage::initWithData(NSImage::alloc(), &data)?;
    icon.setSize(NSSize::new(18.0, 18.0));
    icon.setTemplate(true);
    icon.setAccessibilityDescription(Some(ns_string!("Toggle AeroCast")));
    Some(icon)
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
                    if let Some(icon) = status_bar_icon() {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_bar_icon_loads_as_18pt_template_image() {
        let icon = status_bar_icon().expect("embedded AeroCast template icon should decode");
        assert!(icon.isTemplate());
        assert_eq!(icon.size(), NSSize::new(18.0, 18.0));
        assert_eq!(
            icon.accessibilityDescription().map(|s| s.to_string()),
            Some("Toggle AeroCast".into())
        );
    }

    #[test]
    fn app_icon_decodes_as_nsimage() {
        let icon = app_icon_image().expect("embedded AeroCast app icon should decode");
        assert_eq!(icon.size(), NSSize::new(128.0, 128.0));
    }
}

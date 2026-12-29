//! As much of a Mac app as it takes to be asked to quit.

use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSApplicationDelegate, NSApplicationTerminateReply, NSEventMask};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode};
use std::cell::Cell;

define_class!(
    // SAFETY: NSObject has no rules for its subclasses, and this has no Drop
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<bool>]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        /// Noted, for the program's own loop to do
        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _app: &NSApplication) -> NSApplicationTerminateReply {
            self.ivars().set(true);
            NSApplicationTerminateReply::TerminateCancel
        }
    }
);

pub struct MacApp {
    app: Retained<NSApplication>,
    delegate: Retained<Delegate>,
}

impl MacApp {
    pub fn start() -> MacApp {
        let main_thread = MainThreadMarker::new().expect("called by main");
        let app = NSApplication::sharedApplication(main_thread);
        let delegate = Delegate::alloc(main_thread).set_ivars(Cell::new(false));
        // SAFETY: NSObject's own `init`
        let delegate: Retained<Delegate> = unsafe { msg_send![super(delegate), init] };
        app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        app.finishLaunching();
        MacApp { app, delegate }
    }

    /// Handle what macOS sent: whether it asked the app to quit since the last look
    pub fn is_asked_to_quit(&self) -> bool {
        // SAFETY: a constant of the system's
        let mode = unsafe { NSDefaultRunLoopMode };
        let now = NSDate::distantPast();
        while let Some(event) =
            self.app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, Some(&now), mode, true)
        {
            self.app.sendEvent(&event);
        }
        self.delegate.ivars().replace(false)
    }
}

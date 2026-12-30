//! Holding back a quit that comes from outside the app, while it would lose something.
//!
//! ⌘Q, the menu and the window's close button reach an app as actions and callbacks of its own,
//! and it can put off quitting there. The system's own requests don't: on macOS the Dock's Quit,
//! another program's request (`kiln upgrade`), logging out, restarting and shutting down send
//! `terminate:` to the application, which GPUI lets through (its delegate has no
//! `applicationShouldTerminate:`, and `applicationWillTerminate:` can't say no). So
//! [`install`] gives GPUI's delegate class that method before the app runs: while the app says
//! that quitting would lose something ([`hold`]), it answers "cancel" and the app hears of the
//! request ([`requests`]). The app then asks, or saves, and once nothing can be lost quits by
//! itself, which the method lets through ([`allow`]). A logout is cancelled by that, and macOS
//! says which app stopped it.
//!
//! What no app can guard: a force quit or a kill (SIGKILL), and on Linux a session that ends
//! by closing the display connection or sending SIGTERM (GPUI offers no hook for either).

use futures::channel::mpsc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// Quitting now would lose something
static HOLD: AtomicBool = AtomicBool::new(false);
/// The app itself decided to quit, with nothing left to lose or as its user chose
static ALLOWED: AtomicBool = AtomicBool::new(false);
/// Where the system's requests go; and the other end, until the app takes it
static ASK: Mutex<Option<mpsc::UnboundedSender<()>>> = Mutex::new(None);
static REQUESTS: Mutex<Option<mpsc::UnboundedReceiver<()>>> = Mutex::new(None);

/// Whether quitting now would lose something. For the app to keep up to date.
pub fn hold(on: bool) {
    HOLD.store(on, Ordering::Relaxed);
}

/// The app quits now: call this right before it does
pub fn allow() {
    ALLOWED.store(true, Ordering::Relaxed);
}

/// The system asks the app to quit: whether it may go now. If not, the app hears of it through
/// [`requests`], and is to quit by itself once nothing can be lost.
pub fn system_asks() -> bool {
    if ALLOWED.load(Ordering::Relaxed) || !HOLD.load(Ordering::Relaxed) {
        return true;
    }
    if let Some(tx) = ASK.lock().ok().and_then(|g| g.clone()) {
        let _ = tx.unbounded_send(());
    }
    false
}

/// Set up before the app runs (macOS reads its delegate's methods when the app starts)
pub fn install() {
    let (tx, rx) = mpsc::unbounded();
    if let Ok(mut g) = ASK.lock() {
        *g = Some(tx);
    }
    if let Ok(mut g) = REQUESTS.lock() {
        *g = Some(rx);
    }
    #[cfg(target_os = "macos")]
    mac::install();
}

/// The system's requests to quit that were held back, for the app to act on. Only the first
/// caller gets them.
pub fn requests() -> Option<mpsc::UnboundedReceiver<()>> {
    REQUESTS.lock().ok().and_then(|mut g| g.take())
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::{c_char, c_void};

    #[link(name = "objc")]
    extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn class_addMethod(cls: *mut c_void, name: *mut c_void, imp: *const c_void, types: *const c_char) -> i8;
    }

    /// NSApplicationTerminateReply
    const TERMINATE_CANCEL: usize = 0;
    const TERMINATE_NOW: usize = 1;

    extern "C" fn should_terminate(_this: *mut c_void, _sel: *mut c_void, _sender: *mut c_void) -> usize {
        if super::system_asks() {
            TERMINATE_NOW
        } else {
            TERMINATE_CANCEL
        }
    }

    pub fn install() {
        // GPUI registers its delegate class when it loads; the app sets an instance as its
        // delegate when it runs, after this
        unsafe {
            let cls = objc_getClass(c"GPUIApplicationDelegate".as_ptr());
            if cls.is_null() {
                log::warn!("quit: GPUI's application delegate isn't there; a quit from the Dock or a logout can't be held back");
                return;
            }
            let sel = sel_registerName(c"applicationShouldTerminate:".as_ptr());
            // NSUInteger (id self, SEL _cmd, id sender)
            if class_addMethod(cls, sel, should_terminate as *const c_void, c"Q@:@".as_ptr()) == 0 {
                log::warn!("quit: GPUI's delegate already answers applicationShouldTerminate:; quits aren't held back");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quit_is_held_back_only_while_it_would_lose_something() {
        install();
        let mut asked = requests().expect("the first to ask for them");
        assert!(requests().is_none());
        assert!(system_asks(), "nothing to lose");
        assert!(asked.try_recv().is_err());

        hold(true);
        assert!(!system_asks());
        assert!(asked.try_recv().is_ok(), "the app hears of it");

        hold(false);
        assert!(system_asks(), "saved meanwhile");

        hold(true);
        allow();
        assert!(system_asks(), "the app's own decision");
        assert!(asked.try_recv().is_err());
    }
}

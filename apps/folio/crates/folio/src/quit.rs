//! Quitting from outside Folio's own keys, menus and window (docs/EDITING.md §1, "Unsaved").
//! ⌘Q, File ▸ Quit and the window's close button reach Folio as actions and ask about unsaved
//! edits there. The system's own requests don't: on macOS the Dock's Quit, logging out,
//! restarting and shutting down send `terminate:` to the application, which GPUI lets through
//! (its delegate has no `applicationShouldTerminate:`, and `applicationWillTerminate:` can't
//! say no). So Folio gives GPUI's delegate class that method before the app runs: while there
//! are edits a quit would lose, it answers "cancel" and asks Save / Don't Save / Cancel in the
//! window instead (as TextEdit does; a logout is then cancelled, and macOS says Folio stopped
//! it). Once the question is answered Folio quits itself, and the method lets that through.
//!
//! What no app can guard: a force quit or a kill (SIGKILL), and on Linux a session that ends
//! by closing Folio's display connection or sending SIGTERM (GPUI offers no hook for either).

use futures::channel::mpsc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// There are edits (or a save under way) that quitting now would lose
static HOLD: AtomicBool = AtomicBool::new(false);
/// Folio itself decided to quit (the question was answered, or there was nothing to ask)
static ALLOWED: AtomicBool = AtomicBool::new(false);
/// Where the system's requests go (the window asks); and the other end, until the app takes it
static ASK: Mutex<Option<mpsc::UnboundedSender<()>>> = Mutex::new(None);
static REQUESTS: Mutex<Option<mpsc::UnboundedReceiver<()>>> = Mutex::new(None);

/// Whether quitting now would lose edits (kept up to date as the window draws)
pub fn hold(on: bool) {
    HOLD.store(on, Ordering::Relaxed);
}

/// Folio quits now, asked and answered
pub fn allow() {
    ALLOWED.store(true, Ordering::Relaxed);
}

/// The system asks Folio to quit: whether it may go now. If not, the window asks about the
/// edits, and Folio quits itself once that's answered.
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

/// The system's requests to quit, for the window to ask about (once)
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
                log::warn!("quit: GPUI's application delegate isn't there; quitting from the Dock or a logout won't ask about edits");
                return;
            }
            let sel = sel_registerName(c"applicationShouldTerminate:".as_ptr());
            // NSUInteger (id self, SEL _cmd, id sender)
            if class_addMethod(cls, sel, should_terminate as *const c_void, c"Q@:@".as_ptr()) == 0 {
                log::warn!("quit: GPUI's delegate already answers applicationShouldTerminate:; Folio's question isn't added");
            }
        }
    }
}

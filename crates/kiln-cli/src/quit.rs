//! Closing an app as its own Quit does, so that it can ask about unsaved work.

use kiln_update::processes::running_from;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// What macOS does for Quit in the Dock's menu, for the processes given.
/// Those it doesn't know as apps (one's helper processes) are passed over.
const ASK_TO_QUIT: &str = "\
ObjC.import('AppKit');
function run(processes) {
    for (const process of processes) {
        const app = $.NSRunningApplication.runningApplicationWithProcessIdentifier(Number(process));
        if (!app.isNil()) app.terminate;
    }
}";

/// Ask the app installed in `folder` to quit, and wait: whether it did
pub fn quit(folder: &Path, limit: Duration) -> bool {
    let give_up = Instant::now() + limit;
    let mut ask = Command::new("/usr/bin/osascript");
    ask.args(["-l", "JavaScript", "-e", ASK_TO_QUIT]).args(running_from(folder).iter().map(u32::to_string));
    let _ = ask.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    while !running_from(folder).is_empty() {
        if Instant::now() >= give_up {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

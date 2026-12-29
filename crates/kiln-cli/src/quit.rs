//! Closing an app as its own Quit does, so that it can ask about unsaved work.

use kiln_update::processes::running_from;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// What macOS does for Quit in the Dock's menu, for the processes given.
/// Those it doesn't know as apps are passed over: one's worker processes, and
/// an app that has only just started. The answer is how many it asked.
const ASK_TO_QUIT: &str = "\
ObjC.import('AppKit');
function run(processes) {
    let asked = 0;
    for (const process of processes) {
        const app = $.NSRunningApplication.runningApplicationWithProcessIdentifier(Number(process));
        if (!app.isNil() && app.terminate) asked += 1;
    }
    return asked;
}";

/// Ask the app installed in `folder` to quit, and wait: whether it did
pub fn quit(folder: &Path, limit: Duration) -> bool {
    let mut give_up = Instant::now() + limit;
    let mut is_asked = false;
    loop {
        let running = running_from(folder);
        if running.is_empty() {
            return true;
        }
        if Instant::now() >= give_up {
            return false;
        }
        // Once only: a second time would be a second question about unsaved work
        if !is_asked && ask(&running) {
            is_asked = true;
            give_up = Instant::now() + limit;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Whether there was an app among them to ask
fn ask(processes: &[u32]) -> bool {
    let mut osascript = Command::new("/usr/bin/osascript");
    osascript.args(["-l", "JavaScript", "-e", ASK_TO_QUIT]).args(processes.iter().map(u32::to_string));
    let answer = osascript.stdin(Stdio::null()).stderr(Stdio::null()).output();
    answer.is_ok_and(|answer| !["", "0"].contains(&String::from_utf8_lossy(&answer.stdout).trim()))
}

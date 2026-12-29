//! What the user sees: plain lines, with colour only on a terminal.

use std::io::{IsTerminal, Write};

/// A line on standard output. Whoever reads it may stop early (`| head`).
macro_rules! say {
    ($($text:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(std::io::stdout(), $($text)*);
    }};
}
/// A line on standard error, for what didn't work
macro_rules! complain {
    ($($text:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), $($text)*);
    }};
}
pub(crate) use {complain, say};

pub fn bold(text: &str) -> String {
    styled("1", text)
}

pub fn green(text: &str) -> String {
    styled("32", text)
}

fn styled(style: &str, text: &str) -> String {
    let wanted = std::io::stdout().is_terminal()
        && std::env::var_os("NO_COLOR").is_none()
        && std::env::var_os("TERM").is_none_or(|terminal| terminal != "dumb");
    if wanted {
        format!("\x1b[{style}m{text}\x1b[0m")
    } else {
        text.into()
    }
}

/// How far a download is, on one line that is written over: only on a terminal
pub fn show_progress(received: u64, size: u64) {
    let mut terminal = std::io::stderr();
    if terminal.is_terminal() && size > 0 {
        let percent = received.saturating_mul(100) / size;
        // Erased at the end, for the next line to take its place
        let line = if percent < 100 { format!("  {percent}%") } else { String::new() };
        let _ = write!(terminal, "\r\x1b[K{line}");
        let _ = terminal.flush();
    }
}

/// `18 MB`
pub fn megabytes(bytes: u64) -> String {
    format!("{} MB", bytes.div_ceil(1_000_000))
}

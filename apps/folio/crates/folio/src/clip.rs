//! A PNG on the system clipboard (Copy Page as Image).
//!
//! macOS (and Windows): GPUI writes the image itself (NSPasteboard, `public.png`).
//! Linux: GPUI's X11 and Wayland backends offer only text: an image item becomes an empty string
//! on X11 (VERIFY-M5 M-2). So Folio hands the PNG to the desktop's own clipboard tool, `wl-copy`
//! (Wayland) or `xclip` (X11), which serve it as `image/png`. Without one, nothing is copied and the
//! reader is told why; the clipboard is left as it was.

/// How copying went
#[derive(Debug, PartialEq, Eq)]
pub enum Copied {
    Done,
    /// There is no tool to hand the image to (Linux: elsewhere the system takes the image)
    #[cfg(target_os = "linux")]
    NoTool,
    Failed(String),
}

/// Linux: put `png` on the clipboard with wl-copy or xclip. Blocks briefly: off the UI thread.
#[cfg(target_os = "linux")]
pub fn png(png: &[u8]) -> Copied {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let x11 = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
    let mut tools: Vec<(&str, Vec<&str>)> = Vec::new();
    if wayland {
        tools.push(("wl-copy", vec!["--type", "image/png"]));
    }
    if x11 {
        tools.push(("xclip", vec!["-selection", "clipboard", "-t", "image/png", "-i"]));
    }
    let Some((prog, args, path)) = tools.into_iter().find_map(|(p, a)| on_path(p).map(|path| (p, a, path))) else {
        return Copied::NoTool;
    };
    let child = Command::new(&path).args(&args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return Copied::Failed(format!("{prog} didn't start ({})", e.kind())),
    };
    let wrote = child.stdin.take().map(|mut i| i.write_all(png));
    // Both tools read the image, then leave a process of their own serving it: this one ends
    let start = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() < std::time::Duration::from_secs(5) => std::thread::sleep(std::time::Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Err(_) => break None,
        }
    };
    match (wrote, status) {
        (Some(Ok(())), Some(s)) if s.success() => {
            log::info!("copy: the page went to the clipboard as image/png ({} bytes, by {prog})", png.len());
            Copied::Done
        }
        (_, Some(s)) => Copied::Failed(format!("{prog} failed ({s})")),
        _ => Copied::Failed(format!("{prog} didn't finish")),
    }
}

/// `name` in a PATH folder, as an executable file
#[cfg(target_os = "linux")]
fn on_path(name: &str) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0))
}

/// What the reader is told
pub fn said(c: &Copied) -> String {
    match c {
        Copied::Done => "Page copied as an image".into(),
        #[cfg(target_os = "linux")]
        Copied::NoTool => "Nothing was copied: install wl-copy or xclip to copy images.".into(),
        Copied::Failed(why) => format!("Nothing was copied: {why}."),
    }
}

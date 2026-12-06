//! Received attachments: which parts a body shows inline, and the files
//! downloaded on demand.
//!
//! Only the description of each part is stored (the `attachments` table, see
//! `db/attachments.rs`). Bytes are fetched when the reader asks for a file, or
//! when a body that shows an inline image renders, and kept in a per-user
//! cache: `~/Library/Caches/flint/attachments` on macOS,
//! `~/.cache/flint/attachments` elsewhere, or next to `$FLINT_DB` when that is
//! set. Each attachment gets its own folder there
//! (`<account>/<message>/<index>/<name>`), so names never collide and the
//! file keeps the name it was sent with when it is opened.

use crate::types::{AccountId, Attachment, RemoteId};
use regex::Regex;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// The download cache: `$FLINT_DB` with an `.attachments` extension when set
/// (as the image cache does), else the platform's per-user cache folder
pub fn default_cache_dir() -> PathBuf {
    if let Some(db) = std::env::var_os("FLINT_DB").filter(|p| !p.is_empty()) {
        return PathBuf::from(db).with_extension("attachments");
    }
    let home = home_dir();
    let caches = if cfg!(target_os = "macos") {
        home.join("Library/Caches")
    } else {
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".cache"))
    };
    caches.join("flint/attachments")
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// Where "Save to Downloads" puts copies
pub fn downloads_dir() -> PathBuf {
    home_dir().join("Downloads")
}

fn short_hash(value: &str) -> String {
    Sha256::digest(value.as_bytes()).iter().take(10).map(|b| format!("{b:02x}")).collect()
}

/// The cached file for one attachment (whether or not it has been downloaded)
pub fn cache_path(root: &Path, account_id: &AccountId, gmail_id: &RemoteId, att: &Attachment) -> PathBuf {
    root.join(short_hash(account_id))
        .join(short_hash(gmail_id))
        .join(att.idx.to_string())
        .join(sanitize_filename(&att.display_name()))
}

static CID_REF: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)\bcid:([^"'\s<>()\\]+)"#).unwrap());

/// `%XX` escapes decoded (invalid ones kept as written)
pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| (b as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A Content-ID as the `cid:` URLs of a body name it: brackets off,
/// percent-escapes decoded (RFC 2392), lowercased for matching
pub fn normalize_cid(cid: &str) -> String {
    let t = cid.trim().trim_start_matches('<').trim_end_matches('>');
    percent_decode(t).to_lowercase()
}

/// Every Content-ID an HTML body references with `cid:`, normalized
pub fn referenced_cids(html: &str) -> HashSet<String> {
    CID_REF.captures_iter(html).map(|c| normalize_cid(&c[1])).collect()
}

/// Settle which parts the body shows inline. With the HTML at hand that is
/// exactly the ones it references by `cid:`; without it (metadata-only
/// fetches), a part with a Content-ID that was marked inline or sits in a
/// multipart/related is taken to be (the parser's guess, kept as is).
pub fn mark_inline(atts: &mut [Attachment], html: Option<&str>) {
    let Some(html) = html else { return };
    let cids = referenced_cids(html);
    for a in atts {
        a.inline = a.content_id.as_deref().is_some_and(|c| cids.contains(&normalize_cid(c)));
    }
}

/// The guess for a part when the HTML isn't known yet
pub fn guess_inline(content_id: Option<&str>, disposition: Option<&str>, in_related: bool) -> bool {
    content_id.is_some_and(|c| !c.trim().is_empty())
        && (in_related || disposition.is_some_and(|d| d.eq_ignore_ascii_case("inline")))
}

/// The attachment a `cid:` URL names, among a message's attachments
pub fn find_by_cid<'a>(atts: &'a [Attachment], url: &str) -> Option<&'a Attachment> {
    let scheme = url.get(..4)?;
    if !scheme.eq_ignore_ascii_case("cid:") {
        return None;
    }
    let want = normalize_cid(&url[4..]);
    atts.iter().find(|a| a.content_id.as_deref().is_some_and(|c| normalize_cid(c) == want))
}

const RESERVED_WINDOWS: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2",
    "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Longest file name kept, in bytes (file systems allow 255)
const NAME_MAX: usize = 180;

/// A sender's file name made safe to create: no folders (only the last path
/// component counts), no control or reserved characters, no leading dots
/// (hidden files) or trailing dots and spaces, not a device name, not too
/// long (the extension is kept), and never empty ("attachment" instead)
pub fn sanitize_filename(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let mut s: String = last
        .chars()
        .map(|c| if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') { '_' } else { c })
        .collect();
    s = s.trim_matches(|c: char| c.is_whitespace() || c == '.').to_string();
    if s.chars().all(|c| c == '_') {
        s.clear();
    }
    if s.is_empty() {
        return "attachment".into();
    }
    let stem_lower = s.split('.').next().unwrap_or("").to_lowercase();
    if RESERVED_WINDOWS.contains(&stem_lower.as_str()) {
        s.insert(0, '_');
    }
    if s.len() > NAME_MAX {
        let (stem, ext) = split_ext(&s);
        let ext = if ext.len() <= 16 { ext } else { "" };
        let mut cut = NAME_MAX.saturating_sub(ext.len());
        while !stem.is_char_boundary(cut.min(stem.len())) {
            cut -= 1;
        }
        s = format!("{}{ext}", stem[..cut.min(stem.len())].trim_end());
    }
    s
}

/// ("report", ".pdf"); a name without a dot (or only a leading one) has no extension
fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

/// `dir/name`, or `dir/name (2)`, `dir/name (3)`… the first that doesn't exist
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = split_ext(name);
    (2..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .expect("some free name")
}

/// Extensions that run code when opened (or install, or mount something
/// that may): these are revealed in the file manager instead of opened
const EXECUTABLE_EXTENSIONS: &[&str] = &[
    "app", "pkg", "mpkg", "dmg", "command", "tool", "sh", "bash", "zsh", "csh", "ksh", "fish", "py", "pl", "rb",
    "php", "exe", "msi", "bat", "cmd", "com", "scr", "pif", "cpl", "ps1", "vbs", "vbe", "js", "jse", "wsf", "wsh",
    "hta", "jar", "scpt", "scptd", "applescript", "workflow", "action", "terminal", "url", "webloc", "inetloc",
    "fileloc", "lnk", "desktop", "appimage", "run", "bin", "deb", "rpm", "dylib", "so", "kext", "prefpane",
    "saver", "definition", "mobileconfig", "osax", "plugin", "iso", "img", "vhd", "reg", "inf", "dll", "msc",
];

/// Would opening this run code? By extension (the last one, and a hidden
/// one behind a harmless-looking one, e.g. `invoice.pdf.app`) and by type
pub fn is_executable(name: &str, mime_type: &str) -> bool {
    let lower = name.trim().to_lowercase();
    let exts: Vec<&str> = lower.split('.').skip(1).collect();
    if exts.iter().any(|e| EXECUTABLE_EXTENSIONS.contains(&e.trim())) {
        return true;
    }
    let mime = mime_type.to_lowercase();
    matches!(
        mime.as_str(),
        "application/x-msdownload"
            | "application/x-msdos-program"
            | "application/x-executable"
            | "application/x-mach-binary"
            | "application/x-sh"
            | "application/x-shellscript"
            | "application/x-apple-diskimage"
            | "application/vnd.apple.installer+xml"
            | "application/java-archive"
            | "application/javascript"
            | "text/javascript"
            | "application/x-javascript"
    )
}

/// The `com.apple.quarantine` value macOS Mail writes on what it saves:
/// flags, hex timestamp, the agent's name, no event id
pub fn quarantine_value(unix_secs: u64) -> String {
    format!("0081;{unix_secs:08x};Flint;")
}

/// Mark a file as downloaded from the internet, so Gatekeeper checks it before
/// anything in it runs (macOS only; elsewhere a no-op)
pub fn quarantine(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let res = std::process::Command::new("/usr/bin/xattr")
            .arg("-w")
            .arg("com.apple.quarantine")
            .arg(quarantine_value(secs))
            .arg(path)
            .status();
        match res {
            Ok(s) if s.success() => {}
            Ok(s) => log::warn!("[attachments] xattr exited with {s} for {}", path.display()),
            Err(e) => log::warn!("[attachments] could not quarantine {}: {e}", path.display()),
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = path;
}

/// Write `bytes` as `path` all at once (a temporary file renamed into place),
/// so a file that exists is always complete; then quarantine it
pub fn write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().ok_or_else(|| std::io::Error::other("no parent folder"))?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".partial-{}", uuid::Uuid::new_v4()));
    std::fs::write(&tmp, bytes)?;
    quarantine(&tmp);
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Copy a downloaded file into `dir` under a free name; returns where it went
pub fn save_copy(src: &Path, dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let dest = unique_path(dir, &sanitize_filename(name));
    std::fs::copy(src, &dest)?;
    quarantine(&dest);
    Ok(dest)
}

/// Why a download failed, in words for the reader
pub fn error_text(e: &anyhow::Error) -> String {
    let status = e.downcast_ref::<crate::google::gmail::GmailError>().map(|g| g.status);
    match status {
        Some(0) => "Couldn't reach the mail server. Check your connection and try again.".into(),
        Some(401 | 403) => "The account needs to be signed in again (Settings).".into(),
        Some(404 | 410) => "It is no longer on the server.".into(),
        _ => {
            let text = format!("{e}");
            let text = text.lines().next().unwrap_or("").trim();
            if text.is_empty() {
                "Something went wrong.".into()
            } else {
                text.chars().take(200).collect()
            }
        }
    }
}

/// "12 KB", "3.4 MB": decimal units, as Finder shows sizes
pub fn format_size(bytes: u64) -> String {
    let b = bytes as f64;
    if b < 1000.0 {
        format!("{bytes} bytes")
    } else if b < 1_000_000.0 {
        format!("{} KB", (b / 1000.0).round().max(1.0))
    } else if b < 1_000_000_000.0 {
        let mb = b / 1_000_000.0;
        if mb < 10.0 {
            format!("{mb:.1} MB")
        } else {
            format!("{} MB", mb.round())
        }
    } else {
        format!("{:.1} GB", b / 1_000_000_000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn att(cid: Option<&str>) -> Attachment {
        Attachment { content_id: cid.map(str::to_string), mime_type: "image/png".into(), ..Default::default() }
    }

    #[test]
    fn finds_cid_references_however_written() {
        let html = r#"<img src="cid:logo@x"><img src='CID:Photo%201.jpg@01D9'><div style="background:url(cid:bg)">"#;
        let cids = referenced_cids(html);
        assert_eq!(cids, HashSet::from(["logo@x".to_string(), "photo 1.jpg@01d9".to_string(), "bg".to_string()]));
        assert!(referenced_cids("<p>no images, but a cidery</p>").is_empty());
    }

    #[test]
    fn inline_is_what_the_html_references() {
        let mut atts = vec![att(Some("<logo@x>")), att(Some("unused@x")), att(None)];
        atts[1].inline = true;
        mark_inline(&mut atts, Some(r#"<img src="cid:logo@x">"#));
        assert_eq!(atts.iter().map(|a| a.inline).collect::<Vec<_>>(), vec![true, false, false]);
        // Without the HTML the parser's guess stands
        let mut guessed = vec![Attachment { inline: true, ..att(Some("a")) }];
        mark_inline(&mut guessed, None);
        assert!(guessed[0].inline);
        assert!(guess_inline(Some("a"), None, true));
        assert!(guess_inline(Some("a"), Some("INLINE"), false));
        assert!(!guess_inline(Some("a"), Some("attachment"), false));
        assert!(!guess_inline(None, Some("inline"), true));
    }

    #[test]
    fn finds_attachments_by_cid_url() {
        let atts = vec![att(Some("<one@x>")), att(Some("Two%40x"))];
        assert_eq!(find_by_cid(&atts, "cid:one@x"), Some(&atts[0]));
        assert_eq!(find_by_cid(&atts, "CID:two%40X"), Some(&atts[1]));
        assert_eq!(find_by_cid(&atts, "cid:three"), None);
        assert_eq!(find_by_cid(&atts, "https://x/one@x"), None);
        assert_eq!(find_by_cid(&atts, "ci"), None);
    }

    #[test]
    fn sanitizes_file_names() {
        assert_eq!(sanitize_filename("report.pdf"), "report.pdf");
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_filename("..\\..\\Windows\\evil.exe"), "evil.exe");
        assert_eq!(sanitize_filename("/"), "attachment");
        assert_eq!(sanitize_filename(".."), "attachment");
        assert_eq!(sanitize_filename(""), "attachment");
        assert_eq!(sanitize_filename("   "), "attachment");
        assert_eq!(sanitize_filename(".bashrc"), "bashrc");
        assert_eq!(sanitize_filename("a\u{0}b\nc:d?.txt"), "a_b_c_d_.txt");
        assert_eq!(sanitize_filename("name. "), "name");
        assert_eq!(sanitize_filename("CON.txt"), "_CON.txt");
        assert_eq!(sanitize_filename("::"), "attachment");
        assert_eq!(sanitize_filename("Résumé – final.docx"), "Résumé – final.docx");
        let long = format!("{}.pdf", "é".repeat(200));
        let cut = sanitize_filename(&long);
        assert!(cut.len() <= NAME_MAX && cut.ends_with(".pdf"), "{cut}");
    }

    #[test]
    fn unique_paths_number_collisions() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(unique_path(dir.path(), "a.pdf"), dir.path().join("a.pdf"));
        std::fs::write(dir.path().join("a.pdf"), b"1").unwrap();
        assert_eq!(unique_path(dir.path(), "a.pdf"), dir.path().join("a (2).pdf"));
        std::fs::write(dir.path().join("a (2).pdf"), b"2").unwrap();
        assert_eq!(unique_path(dir.path(), "a.pdf"), dir.path().join("a (3).pdf"));
        std::fs::write(dir.path().join("README"), b"").unwrap();
        assert_eq!(unique_path(dir.path(), "README"), dir.path().join("README (2)"));
        let saved = save_copy(&dir.path().join("a.pdf"), &dir.path().join("dl"), "../a.pdf").unwrap();
        assert_eq!(saved, dir.path().join("dl").join("a.pdf"));
        assert_eq!(std::fs::read(saved).unwrap(), b"1");
    }

    #[test]
    fn cache_paths_keep_the_name_in_a_folder_per_attachment() {
        let root = Path::new("/c");
        let a = Attachment { idx: 2, filename: "../x/Q3 plan.pdf".into(), ..Default::default() };
        let p = cache_path(root, &"acct".into(), &"g1".into(), &a);
        assert!(p.starts_with(root));
        assert!(p.ends_with("2/Q3 plan.pdf"), "{}", p.display());
        let b = Attachment { idx: 3, ..a.clone() };
        assert_ne!(cache_path(root, &"acct".into(), &"g1".into(), &b), p);
        assert_ne!(cache_path(root, &"acct".into(), &"g2".into(), &a), p);
        let unnamed = Attachment { idx: 0, mime_type: "image/png".into(), ..Default::default() };
        assert!(cache_path(root, &"acct".into(), &"g1".into(), &unnamed).ends_with("0/image.png"));
    }

    #[test]
    fn executables_are_recognized() {
        for n in ["Setup.exe", "run.SH", "x.command", "App.app", "i.pkg", "d.dmg", "a.jar", "s.scpt", "m.js", "invoice.pdf.app"] {
            assert!(is_executable(n, "application/octet-stream"), "{n}");
        }
        for n in ["report.pdf", "photo.jpg", "notes.txt", "deck.key", "archive.zip", "Makefile"] {
            assert!(!is_executable(n, "application/octet-stream"), "{n}");
        }
        assert!(is_executable("noext", "application/x-msdownload"));
    }

    #[test]
    fn display_names_fill_in_missing_names() {
        let a = |mime: &str| Attachment { mime_type: mime.into(), ..Default::default() };
        assert_eq!(a("image/png").display_name(), "image.png");
        assert_eq!(a("image/jpeg").display_name(), "image.jpg");
        assert_eq!(a("message/rfc822").display_name(), "message.eml");
        assert_eq!(a("text/calendar").display_name(), "invite.ics");
        assert_eq!(a("application/pdf").display_name(), "attachment.pdf");
        assert_eq!(a("application/x-weird").display_name(), "attachment.bin");
        assert_eq!(Attachment { filename: " a.txt ".into(), ..a("text/plain") }.display_name(), "a.txt");
    }

    #[test]
    fn sizes_read_like_finder() {
        assert_eq!(format_size(0), "0 bytes");
        assert_eq!(format_size(999), "999 bytes");
        assert_eq!(format_size(1000), "1 KB");
        assert_eq!(format_size(48_200), "48 KB");
        assert_eq!(format_size(3_400_000), "3.4 MB");
        assert_eq!(format_size(25_000_000), "25 MB");
        assert_eq!(quarantine_value(0x5f00_0000), "0081;5f000000;Flint;");
    }

    #[test]
    fn writes_files_whole() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a/b/c.bin");
        write_file(&p, b"hello").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"hello");
        let leftovers: Vec<_> = std::fs::read_dir(p.parent().unwrap()).unwrap().flatten().collect();
        assert_eq!(leftovers.len(), 1);
    }

    #[test]
    fn percent_decoding_keeps_bad_escapes() {
        assert_eq!(percent_decode("a%20b%4"), "a b%4");
        assert_eq!(percent_decode("%zz%41"), "%zzA");
        assert_eq!(percent_decode("%"), "%");
    }
}

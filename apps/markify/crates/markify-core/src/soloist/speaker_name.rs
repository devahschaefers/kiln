//! The name this Mac's Markify has in Spotify's device list.
//!
//! The owner can choose one ([`KeptSpeakerName::choose`], kept in Markify's data
//! folder). Until they do, it's made from the computer's name, so two Macs
//! can be told apart ([`SpeakerName::for_computer`]):
//!
//! | Computer | Speaker |
//! |---|---|
//! | Sam’s MacBook Pro | Sam’s MacBook Markify |
//! | juniper | Juniper Markify |
//! | (no name) | Markify |
//!
//! The app and `markify-cli` both read it here ([`speaker_name`]), and it's
//! only for people to read: Markify finds its own speaker by Soloist's
//! device id ([`crate::connect::own`]), so a name another device has too
//! does no harm.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The longest name, in UTF-8 bytes. Spotify documents no limit. Pairing
/// finds Soloist on the local network, where a service's name can't be
/// longer than this (a DNS label), so a longer one might not be found.
const MAX_BYTES: usize = 63;

/// The app's name, at the end of every name made from the computer's
const APP: &str = "Markify";

/// A name fit for Spotify's device list: one line, not blank, at most
/// [`MAX_BYTES`] long, and never taken for a flag on Soloist's command line.
/// What is shown to the owner is exactly what Soloist is given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpeakerName(String);

impl SpeakerName {
    /// `typed`, cleaned: line breaks, control characters and runs of spaces
    /// become one space, invisible marks go, and so do hyphens at the start
    /// (Soloist could read the name as a flag). Too long, it's cut. None if
    /// nothing is left.
    pub fn new(typed: &str) -> Option<SpeakerName> {
        let name = shorten(&clean(typed), MAX_BYTES);
        (!name.is_empty()).then_some(SpeakerName(name))
    }

    /// The name for a computer called `computer`: that and "Markify", with
    /// the "Pro" or "Air" after "MacBook" left out, and a first word that's
    /// all lowercase capitalised. Without a usable name, "Markify".
    pub fn for_computer(computer: Option<&str>) -> SpeakerName {
        let computer = capitalized(&without_macbook_model(&clean(computer.unwrap_or_default())));
        let computer = shorten(&computer, MAX_BYTES - APP.len() - 1);
        SpeakerName(if computer.is_empty() { APP.into() } else { format!("{computer} {APP}") })
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The name where nothing better is known
impl Default for SpeakerName {
    fn default() -> SpeakerName {
        SpeakerName::for_computer(None)
    }
}

impl fmt::Display for SpeakerName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// This computer's speaker name: the owner's choice, else the one made from
/// the computer's name
pub fn speaker_name() -> SpeakerName {
    KeptSpeakerName::of_this_computer().name()
}

/// Where the owner's choice of a name is kept, and the name without one
#[derive(Clone, Debug)]
pub struct KeptSpeakerName {
    file: PathBuf,
    default: SpeakerName,
}

impl KeptSpeakerName {
    /// The one Soloist is started with ([`speaker_name`])
    pub fn of_this_computer() -> KeptSpeakerName {
        KeptSpeakerName::within(&crate::session::support_dir(), SpeakerName::for_computer(computer_name()))
    }

    /// Kept in the folder `support`: tests and fixture runs, which leave the
    /// owner's alone
    pub fn within(support: &Path, default: SpeakerName) -> KeptSpeakerName {
        KeptSpeakerName { file: support.join("speaker-name"), default }
    }

    /// The owner's choice, else the default
    pub fn name(&self) -> SpeakerName {
        chosen_in(&self.file).unwrap_or_else(|| self.default.clone())
    }

    /// The name without a choice of the owner's
    pub fn default_name(&self) -> &SpeakerName {
        &self.default
    }

    /// The name `typed` comes to: cleaned and cut ([`SpeakerName::new`]), or
    /// the default if that leaves nothing
    pub fn name_for(&self, typed: &str) -> SpeakerName {
        SpeakerName::new(typed).unwrap_or_else(|| self.default.clone())
    }

    /// Keep `typed` as the owner's choice, and return the name it comes to.
    /// A blank one, or the default typed out, goes back to the default, which
    /// follows the computer's name. A running Soloist keeps its name until
    /// [`crate::player::Command::RenameSpeaker`].
    pub fn choose(&self, typed: &str) -> io::Result<SpeakerName> {
        choose_in(&self.file, typed, self.default.clone())
    }
}

fn chosen_in(file: &Path) -> Option<SpeakerName> {
    match std::fs::read_to_string(file) {
        Ok(text) => SpeakerName::new(&text),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => {
            log::warn!("[soloist] can't read the speaker's name in {}: {e}", file.display());
            None
        }
    }
}

fn choose_in(file: &Path, typed: &str, default: SpeakerName) -> io::Result<SpeakerName> {
    match SpeakerName::new(typed).filter(|name| *name != default) {
        Some(name) => {
            kiln_core::fs::write_atomic(file, format!("{name}\n").as_bytes())?;
            Ok(name)
        }
        None => match std::fs::remove_file(file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(default),
        },
    }
}

/// What the owner calls this computer. Read once: a computer renamed while
/// Markify runs is noticed the next time it opens.
fn computer_name() -> Option<&'static str> {
    static NAME: OnceLock<Option<String>> = OnceLock::new();
    NAME.get_or_init(read_computer_name).as_deref()
}

/// The name in System Settings › General › About
#[cfg(target_os = "macos")]
fn read_computer_name() -> Option<String> {
    let out = std::process::Command::new("/usr/sbin/scutil").args(["--get", "ComputerName"]).output();
    match out {
        Ok(out) if out.status.success() => String::from_utf8(out.stdout).ok(),
        Ok(out) => {
            log::warn!("[soloist] this Mac has no name (scutil: {})", out.status);
            None
        }
        Err(e) => {
            log::warn!("[soloist] can't read this Mac's name: {e}");
            None
        }
    }
}

/// The host name, without its domain
#[cfg(not(target_os = "macos"))]
fn read_computer_name() -> Option<String> {
    let mut buffer = [0u8; 256];
    // One byte short, so the name always ends in a zero
    let read = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len() - 1) };
    if read != 0 {
        return None;
    }
    let host = std::ffi::CStr::from_bytes_until_nul(&buffer).ok()?.to_str().ok()?;
    host.split('.').next().filter(|name| *name != "localhost").map(str::to_owned)
}

fn clean(name: &str) -> String {
    let spaced: String = name.chars().filter(|c| !is_invisible_mark(*c)).map(|c| if c.is_control() { ' ' } else { c }).collect();
    let words: Vec<&str> = spaced.split_whitespace().collect();
    words.join(" ").trim_start_matches(['-', ' ']).to_string()
}

/// Characters that show nothing and could make two names look the same, or
/// turn the text around. Not the joiner and selector that emoji are made of.
fn is_invisible_mark(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{200b}' | '\u{200c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

/// The start of `name` that fits in `max` bytes, with no space or half an
/// emoji's joiner left at its end
fn shorten(name: &str, max: usize) -> String {
    let end = name.char_indices().map(|(at, c)| at + c.len_utf8()).take_while(|end| *end <= max).last().unwrap_or(0);
    name[..end].trim_end_matches([' ', '\u{200d}']).to_string()
}

/// "Sam’s MacBook Pro (2)" → "Sam’s MacBook (2)"
fn without_macbook_model(computer: &str) -> String {
    let mut words: Vec<&str> = Vec::new();
    for word in computer.split(' ') {
        let is_model = matches!(word, "Pro" | "Air") && words.last() == Some(&"MacBook");
        if !is_model {
            words.push(word);
        }
    }
    words.join(" ")
}

/// "juniper" → "Juniper", but "iMac" stays
fn capitalized(computer: &str) -> String {
    let first_word = computer.split(' ').next().unwrap_or_default();
    let mut chars = computer.chars();
    match chars.next() {
        Some(first) if !first_word.contains(char::is_uppercase) => first.to_uppercase().chain(chars).collect(),
        _ => computer.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cleaned(typed: &str) -> Option<String> {
        SpeakerName::new(typed).map(|name| name.to_string())
    }

    fn for_computer(computer: &str) -> String {
        SpeakerName::for_computer(Some(computer)).to_string()
    }

    #[test]
    fn the_default_says_which_computer() {
        for (computer, speaker) in [
            ("Sam’s MacBook Pro", "Sam’s MacBook Markify"),
            ("Sam's MacBook Air\n", "Sam's MacBook Markify"),
            // macOS numbers a name another Mac on the network has
            ("Sam’s MacBook Pro (2)", "Sam’s MacBook (2) Markify"),
            ("juniper", "Juniper Markify"),
            ("mac-mini", "Mac-mini Markify"),
            ("élan vital", "Élan vital Markify"),
            ("Sam’s Mac mini", "Sam’s Mac mini Markify"),
            ("iMac", "iMac Markify"),
            // Only a MacBook's model goes
            ("Mac Pro", "Mac Pro Markify"),
            ("Air", "Air Markify"),
            ("🎧 den", "🎧 den Markify"),
        ] {
            assert_eq!(for_computer(computer), speaker);
        }
    }

    #[test]
    fn without_a_computer_name_it_is_markify() {
        assert_eq!(SpeakerName::for_computer(None).as_str(), "Markify");
        for blank in ["", " \n", "--", "\u{200b}"] {
            assert_eq!(for_computer(blank), "Markify", "{blank:?}");
        }
    }

    #[test]
    fn a_long_computer_name_keeps_markify_at_its_end() {
        let speaker = for_computer(&"Observatory ".repeat(20));
        assert!(speaker.len() <= MAX_BYTES && speaker.starts_with("Observatory Observatory"), "{speaker}");
        assert!(speaker.ends_with(" Markify"), "{speaker}");
    }

    #[test]
    fn typed_names_are_cleaned() {
        for (typed, name) in [
            ("  Living   room ", "Living room"),
            ("Living\nroom\r\n", "Living room"),
            ("Living\u{0}\u{1b}[31mroom\t!", "Living [31mroom !"),
            ("Living\u{a0}room\u{2028}", "Living room"),
            ("Living\u{202e}room\u{200b}", "Livingroom"),
            // Never a flag of Soloist's
            ("--api-key", "api-key"),
            ("- - den", "den"),
            ("den-2", "den-2"),
            // Odd, but theirs
            ("a=b", "a=b"),
            ("x device_id=y", "x device_id=y"),
            ("👩‍💻 den ❤️", "👩‍💻 den ❤️"),
            ("書斎", "書斎"),
        ] {
            assert_eq!(cleaned(typed).as_deref(), Some(name), "{typed:?}");
            assert_eq!(cleaned(name).as_deref(), Some(name), "cleaning twice changes nothing");
        }
        for nothing in ["", "   ", "\n\t", "-", "-- -", "\u{200b}\u{feff}"] {
            assert_eq!(cleaned(nothing), None, "{nothing:?}");
        }
    }

    #[test]
    fn a_long_name_is_cut_between_characters() {
        assert_eq!(cleaned(&"a".repeat(500)).unwrap(), "a".repeat(63));
        assert_eq!(cleaned(&"🎧".repeat(500)).unwrap(), "🎧".repeat(15), "60 bytes: a 16th doesn't fit");
        assert_eq!(cleaned(&format!("{} b", "a".repeat(62))).unwrap(), "a".repeat(62), "no space left at the end");
        let joined = cleaned(&format!("{}👩‍💻", "a".repeat(57))).unwrap();
        assert_eq!(joined, format!("{}👩", "a".repeat(57)), "no joiner left at the end");
    }

    struct Folder(PathBuf);

    impl Folder {
        fn new(test: &str) -> Folder {
            let folder = std::env::temp_dir().join(format!("markify-speaker-name-{test}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            Folder(folder)
        }
        fn file(&self) -> PathBuf {
            self.0.join("speaker-name")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_choice_is_kept_and_a_blank_one_forgets_it() {
        let folder = Folder::new("choice");
        let (file, default) = (folder.file(), SpeakerName::for_computer(Some("juniper")));
        assert_eq!(chosen_in(&file), None, "none yet");
        let chosen = choose_in(&file, "  Den\nspeaker ", default.clone()).unwrap();
        assert_eq!(chosen.as_str(), "Den speaker", "what's returned is what's kept");
        assert_eq!(chosen_in(&file), Some(chosen));
        for back_to_default in ["", "  ", "Juniper Markify"] {
            choose_in(&file, "Den", default.clone()).unwrap();
            assert_eq!(choose_in(&file, back_to_default, default.clone()).unwrap(), default);
            assert_eq!(chosen_in(&file), None, "so a renamed computer renames it: {back_to_default:?}");
        }
        assert_eq!(choose_in(&file, "", default.clone()).unwrap(), default, "nothing to forget");
    }

    #[test]
    fn a_damaged_file_is_no_choice() {
        let folder = Folder::new("damaged");
        std::fs::create_dir_all(&folder.0).unwrap();
        for damaged in [&b""[..], b"\n\n", b"\xff\xfe\x00"] {
            std::fs::write(folder.file(), damaged).unwrap();
            assert_eq!(chosen_in(&folder.file()), None, "{damaged:?}");
        }
        // Edited by hand: cleaned as a typed one is
        std::fs::write(folder.file(), "-Den\nspeaker\n").unwrap();
        assert_eq!(chosen_in(&folder.file()).unwrap().as_str(), "Den speaker");
    }
}

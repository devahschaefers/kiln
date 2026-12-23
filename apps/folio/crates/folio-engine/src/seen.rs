//! What pdfium itself finds in a document, object by object, to hold a saved file against the
//! document it's a save of (docs/EDITING.md §5).
//!
//! finish.rs decides what a saved file lists, and its own check can't see what they both get
//! wrong. So this shares nothing with either. pdfium is asked for a whole copy, twice: of the
//! document as it is in memory with the edits in it, and of the saved file opened again. It
//! writes every object it can reach, by its number, and nothing it can't. The two copies have to
//! be the same: a page's content, a font, a field or an attached file that's missing, empty or
//! another one in the saved file shows, wherever the mistake was made.
//!
//! The copies are written without the protection (the same words encrypted twice needn't look
//! the same), so they're never kept: each object goes into a hash as it comes by.

use crate::finish::Healed;
use memchr::memmem;
use pdfium_render::prelude::*;
use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::Hasher;
use std::io::Read;

type B<'a> = &'a dyn PdfiumLibraryBindings;

const FPDF_REMOVE_SECURITY: u32 = 3;
/// A bigger metadata stream than this isn't kept, only hashed
const MAX_KEPT: usize = 8 << 20;

/// How pdfium ends an object's value and begins a stream's data (strings never hold a line's end:
/// it writes those as `\r\n`)
const END: &[u8] = b"\r\nendobj\r\n";
const DATA: &[u8] = b">>stream\r\n";
const DATA_END: &[u8] = b"\r\nendstream\r\nendobj\r\n";

/// One object as pdfium wrote it
#[derive(Default)]
struct Thing {
    hash: u64,
    /// The objects it points at
    to: Vec<u32>,
    /// It's a metadata stream, with this in it (its hash is of nothing then)
    metadata: Option<Vec<u8>>,
}

/// All that can be reached in a document
pub(crate) struct Seen {
    objs: HashMap<u32, Thing>,
    /// What the trailer points at
    from: Vec<u32>,
    /// Its title, author and so on
    info: Vec<Vec<u8>>,
}

#[derive(Clone, Copy)]
enum At {
    /// Before the first object
    Start,
    /// At an object, or what comes after the last
    Object,
    /// In a stream's data: so much of it is left, or it's to be told by its end
    Data(Option<usize>),
}

/// pdfium's file-writing interface over what's found. `repr(C)` with the interface first, so
/// pdfium's pointer to the interface is a pointer to this.
#[repr(C)]
struct Reader {
    iface: FPDF_FILEWRITE,
    at: At,
    /// What isn't dealt with yet
    buf: Vec<u8>,
    num: u32,
    thing: Thing,
    hash: DefaultHasher,
    objs: HashMap<u32, Thing>,
}

unsafe extern "C" fn read_block(this: *mut FPDF_FILEWRITE, data: *const std::ffi::c_void, size: std::ffi::c_ulong) -> std::ffi::c_int {
    if size > 0 {
        // SAFETY: `this` is the `iface` field of a live `Reader` (`Seen::of` below)
        let r = &mut *(this as *mut Reader);
        r.take(std::slice::from_raw_parts(data as *const u8, size as usize));
    }
    1
}

/// The number `b` starts with, and how long it is
fn number(b: &[u8]) -> Option<(usize, usize)> {
    let n = b.iter().take_while(|c| c.is_ascii_digit()).count();
    Some((std::str::from_utf8(&b[..n]).ok()?.parse().ok()?, n))
}

/// Every object `b` points at (what looks like it in a string does no harm)
fn refs(b: &[u8]) -> Vec<u32> {
    let number_before = |i: usize| {
        let n = b[..i].iter().rev().take_while(|c| c.is_ascii_digit()).count();
        std::str::from_utf8(&b[i - n..i]).ok()?.parse().ok()
    };
    memmem::find_iter(b, b" 0 R").filter_map(number_before).collect()
}

/// What follows `key` in the dictionary `head` is, if it's that dictionary's own and not one's
/// within it
fn own<'a>(head: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    let start = memmem::find(head, b"<<")? + 2;
    let mut at = start;
    // How deep in it `at` is, and whether the last key has its value yet
    let (mut depth, mut valued) = (0u32, true);
    while at < head.len() {
        let b = &head[at..];
        let word = |b: &[u8]| 1 + b[1..].iter().take_while(|c| !b" \r\n\t\0\x0c()<>[]{}/%".contains(c)).count();
        match b[0] {
            b'(' => {
                let mut open = 0;
                while at < head.len() {
                    match head[at] {
                        b'\\' => at += 1,
                        b'(' => open += 1,
                        b')' => open -= 1,
                        _ => {}
                    }
                    at += 1;
                    if open == 0 {
                        break;
                    }
                }
                valued |= depth == 0;
            }
            b'<' if b.starts_with(b"<<") => {
                depth += 1;
                at += 2;
            }
            b'>' if b.starts_with(b">>") => {
                depth = depth.checked_sub(1)?;
                valued |= depth == 0;
                at += 2;
            }
            b'<' => {
                at += memchr::memchr(b'>', b)? + 1;
                valued |= depth == 0;
            }
            b'[' => {
                depth += 1;
                at += 1;
            }
            b']' => {
                depth = depth.checked_sub(1)?;
                valued |= depth == 0;
                at += 1;
            }
            b'/' => {
                let n = word(b);
                at += n;
                if depth == 0 {
                    if valued && b[..n] == *key {
                        return Some(b[n..].trim_ascii_start());
                    }
                    valued = !valued;
                }
            }
            b' ' | b'\r' | b'\n' => at += 1,
            _ => {
                at += word(b);
                valued |= depth == 0;
            }
        }
    }
    None
}

impl Reader {
    fn take(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
        let buf = std::mem::take(&mut self.buf);
        let mut done = 0;
        while let Some(n) = self.step(&buf[done..]) {
            done += n;
        }
        self.buf = buf;
        self.buf.drain(..done);
    }

    /// Reads one more piece at the start of `b` and answers how long it was; None if there isn't
    /// enough of it yet
    fn step(&mut self, b: &[u8]) -> Option<usize> {
        match self.at {
            At::Start => {
                // Two lines: its version, and one that says it isn't text
                let line = memmem::find(b, b"\r\n")? + 2;
                let end = line + memmem::find(&b[line..], b"\r\n")? + 2;
                self.at = At::Object;
                Some(end)
            }
            At::Object => {
                let (num, _) = number(b)?;
                let end = memmem::find(b, END);
                let data = memmem::find(&b[..end.unwrap_or(b.len())], DATA);
                let head = &b[..data.map(|i| i + 2).or(end)?];
                self.num = num as u32;
                self.hash = DefaultHasher::new();
                self.thing = Thing { to: refs(head), ..Thing::default() };
                if data.is_none() {
                    self.hash.write(head);
                    self.put();
                    return Some(head.len() + END.len());
                }
                if own(head, b"/Type").is_some_and(|v| v.starts_with(b"/Metadata")) {
                    self.thing.metadata = Some(Vec::new());
                } else {
                    self.hash.write(head);
                }
                // (Not `/Length 8 0 R`)
                let told = own(head, b"/Length").and_then(|l| number(l).filter(|(_, n)| l.get(*n) != Some(&b' ')));
                self.at = At::Data(told.map(|(len, _)| len));
                Some(head.len() - 2 + DATA.len())
            }
            At::Data(Some(0)) => {
                self.ended(b)?;
                Some(DATA_END.len())
            }
            At::Data(Some(left)) => {
                let n = left.min(b.len());
                self.data(&b[..n]);
                self.at = At::Data(Some(left - n));
                (n > 0).then_some(n)
            }
            At::Data(None) => match memmem::find(b, DATA_END) {
                Some(n) => {
                    self.data(&b[..n]);
                    self.ended(&b[n..])?;
                    Some(n + DATA_END.len())
                }
                None => {
                    // (Its end may have begun)
                    let n = b.len().saturating_sub(DATA_END.len());
                    self.data(&b[..n]);
                    (n > 0).then_some(n)
                }
            },
        }
    }

    fn data(&mut self, b: &[u8]) {
        match &mut self.thing.metadata {
            Some(m) if m.len() + b.len() <= MAX_KEPT => m.extend_from_slice(b),
            Some(m) => {
                self.hash.write(m);
                self.hash.write(b);
                self.thing.metadata = None;
            }
            None => self.hash.write(b),
        }
    }

    /// At a stream's end
    fn ended(&mut self, b: &[u8]) -> Option<()> {
        b.get(..DATA_END.len())?;
        self.put();
        self.at = At::Object;
        Some(())
    }

    fn put(&mut self) {
        self.thing.hash = self.hash.finish();
        self.objs.insert(self.num, std::mem::take(&mut self.thing));
    }
}

/// Why a saved file isn't the document it should be
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Differs {
    /// The encrypted metadata put back in force doesn't say what the open one did
    Metadata(String),
    Other(String),
}

impl Seen {
    /// All that's in `doc`, with the edits made to it
    pub(crate) fn of(b: B, doc: FPDF_DOCUMENT) -> Result<Seen, String> {
        let iface = FPDF_FILEWRITE { version: 1, WriteBlock: Some(read_block) };
        let mut r = Reader { iface, at: At::Start, buf: Vec::new(), num: 0, thing: Thing::default(), hash: DefaultHasher::new(), objs: HashMap::new() };
        let ok = unsafe { b.FPDF_SaveAsCopy(doc, &mut r.iface, FPDF_REMOVE_SECURITY as _) } != 0;
        // (What's left is the cross-reference and the trailer)
        let trailer = memmem::rfind(&r.buf, b"trailer").filter(|_| r.buf.starts_with(b"xref"));
        let Some(trailer) = trailer.filter(|_| ok && matches!(r.at, At::Object)) else {
            return Err("pdfium couldn't go through the document".into());
        };
        let info = ["Title", "Author", "Subject", "Keywords", "Creator", "Producer", "CreationDate", "ModDate"].map(|key| {
            let n = unsafe { b.FPDF_GetMetaText(doc, key, std::ptr::null_mut(), 0) };
            let mut text = vec![0u8; n as usize];
            unsafe { b.FPDF_GetMetaText(doc, key, text.as_mut_ptr().cast(), n) };
            text
        });
        Ok(Seen { from: refs(&r.buf[trailer..]), objs: r.objs, info: info.into() })
    }

    /// Whether `now`, the saved file, has every object this document has, each just as it is
    pub(crate) fn same(&self, now: &Seen, healed: &Healed) -> Result<(), Differs> {
        let other = |what: String| Err(Differs::Other(what));
        // (What a damaged file kept from pdfium may be back)
        if self.info.iter().zip(&now.info).any(|(was, now)| was.len() > 2 && was != now) {
            return other("the document's title, author or dates aren't what they were".into());
        }
        let mut next = self.from.clone();
        let mut met: HashSet<u32> = next.iter().copied().collect();
        while let Some(n) = next.pop() {
            // (Nothing there in the document either)
            let Some(was) = self.objs.get(&n) else { continue };
            next.extend(was.to.iter().filter(|n| met.insert(**n)));
            match (now.objs.get(&n), &was.metadata) {
                (None, Some(_)) if healed.lost.contains(&n) => {}
                (None, _) => return other(format!("object {n} is missing")),
                (Some(Thing { metadata: Some(now), .. }), Some(was)) => match healed.closed.get(&n) {
                    Some(open) if plain(open) != plain(now) => return Err(Differs::Metadata(format!("the metadata in object {n} was newer"))),
                    None if plain(was) != plain(now) => return other(format!("the metadata in object {n} isn't what it was")),
                    _ => {}
                },
                (Some(now), _) if now.hash != was.hash => return other(format!("object {n} isn't what it was")),
                _ => {}
            }
        }
        Ok(())
    }
}

/// Metadata unpacked, if it's packed (whether or not it says so). Without what's after it: where
/// its length is wrong, pdfium counts the word `endstream` in.
fn plain(b: &[u8]) -> Cow<'_, [u8]> {
    let mut out = Vec::new();
    match flate2::read::ZlibDecoder::new(b).take(MAX_KEPT as u64).read_to_end(&mut out) {
        Ok(n) if n > 0 => out.into(),
        _ => {
            let b = b.trim_ascii_end();
            b.strip_suffix(b"endstream").map_or(b, <[u8]>::trim_ascii_end).into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &[u8] = b"%PDF-1.7\r\n%\xa1\xb3\r\n1 0 obj\r\n<</Metadata 4 0 R /Pages 2 0 R >>\r\nendobj\r\n2 0 obj\r\n<</Length 21>>stream\r\n\r\nendstream\r\nendobj\r\n\r\nendstream\r\nendobj\r\n3 0 obj\r\n<</Length 9 0 R >>stream\r\nabcdefghijklmnopqrstuvwxyz0123456789\r\nendstream\r\nendobj\r\n4 0 obj\r\n<</Length 3/Type/Metadata>>stream\r\nabc\r\nendstream\r\nendobj\r\n5 0 obj\r\n[ 1 0 R  12 0 R ]\r\nendobj\r\nxref\r\n0 6\r\ntrailer\r\n<</Root 1 0 R >>";

    fn read(block: usize) -> Reader {
        let mut r = Reader { iface: FPDF_FILEWRITE { version: 1, WriteBlock: None }, at: At::Start, buf: Vec::new(), num: 0, thing: Thing::default(), hash: DefaultHasher::new(), objs: HashMap::new() };
        FILE.chunks(block).for_each(|c| r.take(c));
        r
    }

    #[test]
    fn a_dictionarys_own_keys_are_told_from_those_within_it() {
        let d = br"<</A(/Length 1 \) )/B<2F4C>/DecodeParms[<</Length 5/Type/Metadata>>]/F/Length/Length1 7/G<</Length 6>>/Length 30/Type/XObject>>";
        assert!(own(d, b"/Length").unwrap().starts_with(b"30/"));
        assert!(own(d, b"/Type").unwrap().starts_with(b"/XObject"));
        assert_eq!(own(b"3 0 obj\r\n<</P<</Length 5>>>>", b"/Length"), None);
        assert!(own(b"3 0 obj\r\n<</P 8 0 R /Length 9 0 R >>", b"/Length").unwrap().starts_with(b"9 0 R"));
    }

    #[test]
    fn a_copy_reads_the_same_however_its_cut() {
        let whole = read(FILE.len());
        assert!(whole.buf.starts_with(b"xref") && matches!(whole.at, At::Object));
        let mut nums: Vec<u32> = whole.objs.keys().copied().collect();
        nums.sort_unstable();
        assert_eq!(nums, [1, 2, 3, 4, 5]);
        assert_eq!((&whole.objs[&1].to[..], &whole.objs[&5].to[..]), (&[4, 2][..], &[1, 12][..]));
        assert_eq!(whole.objs[&4].metadata.as_deref(), Some(&b"abc"[..]));
        for block in 1..60 {
            let r = read(block);
            assert_eq!(r.buf, whole.buf, "{block}");
            assert!(r.objs.len() == 5 && r.objs.iter().all(|(n, t)| t.hash == whole.objs[n].hash && t.metadata == whole.objs[n].metadata), "{block}");
        }
    }
}

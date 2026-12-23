//! What pdfium's writer leaves, made into a correct PDF, and the check every save has to pass
//! before it can take the document's place (docs/EDITING.md §5).
//!
//! pdfium's own update opens again in pdfium, but isn't one other readers can rely on:
//! - it writes XMP metadata unencrypted into an encrypted file (that says it is encrypted), and
//!   without its `/Filter`, so packed metadata can't be read any more in any file;
//! - its cross-reference stream has no `/Type` and no `endobj`;
//! - it writes again every object it happened to read, changed or not.
//!
//! So of an update only Folio's own work is kept ([`update`]): the new objects and the pages (or
//! their annotation lists) that point at them, under a new cross-reference section. All else is
//! left in force as it lies in the original's bytes, still encrypted, its signatures untouched.
//! Where the original's own cross-reference is one other readers stumble over, the new section
//! lists the whole file and leads to no other: every byte stays, and the fault is out of the way.
//!
//! Only a file pdfium had to repair is written whole ([`whole`]; never a signed one). It gets the
//! original's metadata back, byte for byte: the key and the object's number are the same, so it's
//! still encrypted as it should be. So does its `/Info` (title, author…), which pdfium leaves out.
//!
//! A fault the original has is no reason to refuse: it's put right, or left as it is. And the
//! original can be anything at all, so nothing here is sized by what it says (the limits below).
//!
//! [`check`] then reads the result by its structure alone, knowing nothing of how it was made. It
//! reads with the same code, though: what that misses, seen.rs finds.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{Read, Write};
use std::ops::Range;

/// How far values nest before a file is taken for nonsense
const DEPTH: u32 = 200;
/// Cross-reference sections a file may have
const SECTIONS: usize = 20_000;
/// No object has a higher number: pdfium's own limit is 4 << 20, and it numbers new ones past that
const MAX_OBJECT: u32 = 5 << 20;
/// Rows all of a file's cross-reference sections may have between them
const MAX_ROWS: u64 = 64 << 20;
/// What one stream may unpack to, and all of a file's object streams between them
const MAX_UNPACKED: u64 = 128 << 20;
const MAX_ALL_UNPACKED: u64 = 1 << 30;
/// As much of a metadata stream as it takes to tell that it's packed
const MAX_PEEK: u64 = 8 << 20;
/// Values one object may hold
const MAX_VALUES: u32 = 4 << 20;
/// Words that don't belong in an object, before it's taken for nonsense
const MAX_MENDS: u32 = 1000;
/// Objects brought back from the original for a file written whole (its `/Info` and what that
/// points at), and metadata streams looked at in an update
const MAX_BROUGHT: usize = 1000;
/// Bytes of the original an update may write once more so that strict readers find them
const MAX_AGAIN: usize = 16 << 20;
/// How far from its end a file may name its cross-reference (pdfium looks through 4 KB)
const TAIL: usize = 8192;

/// Why a file couldn't be finished, or isn't right
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    /// An update can't put it right, but the whole file written anew may
    Update(String),
    /// Not without giving up some of its protection
    Protection(String),
    /// What's written isn't a correct file
    Broken(String),
    /// It couldn't be written at all (a full disk)
    Io(String),
}

type Res<T> = Result<T, String>;

// --- reading ----------------------------------------------------------------------------------------

fn white(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32)
}

fn regular(c: u8) -> bool {
    !white(c) && !b"()<>[]{}/%".contains(&c)
}

fn find(b: &[u8], what: &[u8]) -> Option<usize> {
    let first = *what.first()?;
    let mut at = 0;
    while let Some(i) = b.get(at..)?.iter().position(|c| *c == first) {
        if b[at + i..].starts_with(what) {
            return Some(at + i);
        }
        at += i + 1;
    }
    None
}

fn rfind(b: &[u8], what: &[u8]) -> Option<usize> {
    (0..=b.len().checked_sub(what.len())?).rev().find(|&i| b[i..].starts_with(what))
}

#[derive(Debug)]
enum Val {
    Int(i64),
    /// Another object: its number and generation
    Ref(u32, u32),
    Name(Vec<u8>),
    Array(Vec<Node>),
    Dict(Vec<(Vec<u8>, Node)>),
    Str,
    False,
    /// A real number, true, null…
    Other,
}

/// A value and where it lies
#[derive(Debug)]
struct Node {
    val: Val,
    at: Range<usize>,
}

impl Node {
    fn get(&self, key: &str) -> Option<&Node> {
        match &self.val {
            Val::Dict(d) => d.iter().find(|(k, _)| k == key.as_bytes()).map(|(_, v)| v),
            _ => None,
        }
    }

    fn int(&self, key: &str) -> Option<i64> {
        match self.get(key)?.val {
            Val::Int(i) => Some(i),
            _ => None,
        }
    }

    fn is_name(&self, name: &str) -> bool {
        matches!(&self.val, Val::Name(n) if n == name.as_bytes())
    }

    fn named(&self, key: &str, name: &str) -> bool {
        self.get(key).is_some_and(|v| v.is_name(name))
    }

    /// Whether a stream's `/Filter` is or has `name`
    fn filtered(&self, name: &str) -> bool {
        self.get("Filter").is_some_and(|f| match &f.val {
            Val::Array(a) => a.iter().any(|v| v.is_name(name)),
            _ => f.is_name(name),
        })
    }

    /// Whether there's a string in it: encrypted, it's bound to its object's number and generation
    fn has_strings(&self) -> bool {
        match &self.val {
            Val::Str => true,
            Val::Array(a) => a.iter().any(Node::has_strings),
            Val::Dict(d) => d.iter().any(|(_, v)| v.has_strings()),
            _ => false,
        }
    }

    /// `f` with every reference in it: its number, its generation and its place
    fn refs(&self, f: &mut impl FnMut(u32, u32, &Range<usize>)) {
        match &self.val {
            Val::Ref(n, g) => f(*n, *g, &self.at),
            Val::Array(a) => a.iter().for_each(|v| v.refs(f)),
            Val::Dict(d) => d.iter().for_each(|(_, v)| v.refs(f)),
            _ => {}
        }
    }
}

struct Lex<'a> {
    b: &'a [u8],
    at: usize,
    /// Values it may still read
    left: u32,
    /// How much more it forgives of what pdfium forgives in a value: words that don't belong in a
    /// dictionary, or one that `endobj` cuts short
    mends: u32,
}

impl Lex<'_> {
    fn new(b: &[u8], at: usize) -> Lex<'_> {
        // (Any place may be asked for: past the end there's nothing)
        Lex { b, at: at.min(b.len()), left: MAX_VALUES, mends: 0 }
    }

    fn peek(&self) -> Option<u8> {
        self.b.get(self.at).copied()
    }

    /// Past white space and comments
    fn skip(&mut self) {
        while let Some(c) = self.peek() {
            if c == b'%' {
                while self.peek().is_some_and(|c| c != b'\n' && c != b'\r') {
                    self.at += 1;
                }
            } else if white(c) {
                self.at += 1;
            } else {
                break;
            }
        }
    }

    /// The next run of regular characters ("" at a delimiter or the end)
    fn word(&mut self) -> &[u8] {
        self.skip();
        let s = self.at;
        while self.peek().is_some_and(regular) {
            self.at += 1;
        }
        &self.b[s..self.at]
    }

    /// The next word, if it's this one
    fn is(&mut self, what: &str) -> bool {
        let back = self.at;
        let yes = self.word() == what.as_bytes();
        if !yes {
            self.at = back;
        }
        yes
    }

    fn expect(&mut self, what: &str) -> Res<()> {
        let at = self.at;
        if self.is(what) {
            Ok(())
        } else {
            Err(format!("no {what} at {at}"))
        }
    }

    fn uint(&mut self) -> Option<u64> {
        let back = self.at;
        let w = self.word();
        let n = if w.is_empty() || !w.iter().all(u8::is_ascii_digit) { None } else { std::str::from_utf8(w).ok().and_then(|s| s.parse().ok()) };
        if n.is_none() {
            self.at = back;
        }
        n
    }

    fn value(&mut self, depth: u32) -> Res<Node> {
        if depth > DEPTH {
            self.mends = 0;
            return Err(format!("values nested too deep at {}", self.at));
        }
        self.left = self.left.checked_sub(1).ok_or("too many values in one object")?;
        self.skip();
        let s = self.at;
        let val = match self.peek().ok_or("the file ends inside an object")? {
            b'/' => Val::Name(self.name()),
            b'(' => {
                self.string()?;
                Val::Str
            }
            b'<' if self.b.get(s + 1) == Some(&b'<') => {
                self.at += 2;
                let mut d = Vec::new();
                loop {
                    self.skip();
                    match self.peek() {
                        Some(b'/') => {
                            let k = self.name();
                            match self.value(depth + 1) {
                                Ok(v) => d.push((k, v)),
                                Err(e) => self.mend(100, e)?,
                            }
                        }
                        Some(b'>') if self.b.get(self.at + 1) == Some(&b'>') => {
                            self.at += 2;
                            break;
                        }
                        c => {
                            self.mend(1, format!("a broken dictionary at {}", self.at))?;
                            let back = self.at;
                            if c.is_none() || self.is("endobj") {
                                self.at = back;
                                break;
                            }
                            if self.word().is_empty() {
                                self.at += 1;
                            }
                        }
                    }
                }
                Val::Dict(d)
            }
            b'<' => {
                while self.peek() != Some(b'>') {
                    if self.peek().is_none() {
                        self.mends = 0;
                        return Err("a string without an end".into());
                    }
                    self.at += 1;
                }
                self.at += 1;
                Val::Str
            }
            b'[' => {
                self.at += 1;
                let mut a = Vec::new();
                loop {
                    self.skip();
                    if self.peek() == Some(b']') {
                        self.at += 1;
                        break;
                    }
                    match self.value(depth + 1) {
                        Ok(v) => a.push(v),
                        Err(e) => {
                            self.mend(100, e)?;
                            break;
                        }
                    }
                }
                Val::Array(a)
            }
            c if regular(c) => match self.uint() {
                Some(n) => {
                    let end = self.at;
                    let r = self.uint().filter(|_| self.is("R"));
                    match (u32::try_from(n), r.and_then(|g| u32::try_from(g).ok())) {
                        (Ok(n), Some(g)) => Val::Ref(n, g),
                        _ => {
                            self.at = end;
                            Val::Int(i64::try_from(n).map_err(|_| format!("a number too big at {s}"))?)
                        }
                    }
                }
                None => {
                    let w = self.word();
                    std::str::from_utf8(w).ok().and_then(|w| w.parse().ok()).map_or(if w == b"false" { Val::False } else { Val::Other }, Val::Int)
                }
            },
            _ => return Err(format!("no value at {s}")),
        };
        Ok(Node { val, at: s..self.at })
    }

    /// Goes on after `e`, if it may
    fn mend(&mut self, cost: u32, e: String) -> Res<()> {
        self.mends = self.mends.checked_sub(cost).ok_or(e)?;
        Ok(())
    }

    /// (at its slash)
    fn name(&mut self) -> Vec<u8> {
        self.at += 1;
        let mut out = Vec::new();
        while let Some(c) = self.peek().filter(|c| regular(*c)) {
            let hex = |i: usize| self.b.get(self.at + i).and_then(|c| (*c as char).to_digit(16));
            match (c, hex(1), hex(2)) {
                (b'#', Some(a), Some(b)) => {
                    out.push((a * 16 + b) as u8);
                    self.at += 3;
                }
                _ => {
                    out.push(c);
                    self.at += 1;
                }
            }
        }
        out
    }

    /// (at its parenthesis)
    fn string(&mut self) -> Res<()> {
        let mut open = 0;
        while let Some(c) = self.peek() {
            self.at += 1;
            match c {
                b'\\' => self.at += 1,
                b'(' => open += 1,
                b')' => {
                    open -= 1;
                    if open == 0 {
                        return Ok(());
                    }
                }
                _ => {}
            }
        }
        self.mends = 0;
        Err("a string without an end".into())
    }
}

/// Where a stream's data ends, when its `/Length` doesn't say, and how much else is forgiven
#[derive(Clone, Copy)]
enum End<'a> {
    /// It has to say, and the object has to end as it should
    Told,
    /// At the last `endstream` before here (what pdfium wrote)
    Before(usize),
    /// At the first `endstream`, or at `endobj` if that comes first; this finds a length that's
    /// another object. Neither word has to be there (an original as other apps left it).
    Loose(&'a dyn Fn(u32) -> Option<usize>),
}

const LOOSE: End<'static> = End::Loose(&|_| None);

/// An object as it lies in the file
#[derive(Debug)]
struct Object {
    num: u32,
    gen: u32,
    /// Where its number stands
    at: usize,
    val: Node,
    /// A stream's data, as stored
    data: Option<Range<usize>>,
    /// The data's length was told, not guessed
    exact: bool,
    /// It has its `endobj`
    ended: bool,
    /// Its value is broken: this is what can be made of it
    mended: bool,
    /// Just past it
    end: usize,
}

impl Object {
    fn is_metadata(&self) -> bool {
        self.data.is_some() && self.val.named("Type", "Metadata")
    }

    /// `/Length` is there, and isn't another object
    fn told(&self) -> bool {
        self.data.as_ref().is_none_or(|d| self.val.int("Length") == Some(d.len() as i64))
    }
}

fn object(b: &[u8], at: usize, end: End) -> Res<Object> {
    object_in(&mut Lex::new(b, at), end)
}

/// (Failed, `l` is as far as it looked)
fn object_in(l: &mut Lex, end: End) -> Res<Object> {
    let b = l.b;
    l.skip();
    let at = l.at;
    let bad = || format!("no object at {at}");
    let num = l.uint().and_then(|n| u32::try_from(n).ok()).ok_or_else(bad)?;
    let gen = l.uint().and_then(|n| u32::try_from(n).ok()).ok_or_else(bad)?;
    // (`obj` may touch what follows, as in `obj<<`)
    l.expect("obj")?;
    l.mends = if matches!(end, End::Loose(_)) { MAX_MENDS } else { 0 };
    let mends = l.mends;
    let val = l.value(0)?;
    let mended = l.mends < mends;
    let mut data = None;
    let mut exact = true;
    if l.is("stream") {
        if !matches!(val.val, Val::Dict(_)) {
            return Err(format!("object {num} has a stream but no dictionary"));
        }
        if l.peek() == Some(b'\r') {
            l.at += 1;
        }
        if l.peek() == Some(b'\n') {
            l.at += 1;
        }
        let s = l.at;
        let says = match (val.get("Length").map(|v| &v.val), end) {
            (Some(Val::Int(n)), _) => usize::try_from(*n).ok(),
            (Some(Val::Ref(n, _)), End::Loose(len)) => len(*n),
            _ => None,
        };
        let told = says.and_then(|n| s.checked_add(n)).filter(|e| *e <= b.len() && Lex::new(b, *e).is("endstream"));
        exact = told.is_some();
        let none = || format!("object {num}'s stream has no end");
        let e = match (told, end) {
            (Some(e), _) => e,
            (None, End::Told) => return Err(format!("object {num}'s stream isn't as long as it says")),
            (None, End::Before(z)) => s + trim_line(b.get(s..z).and_then(|d| rfind(d, b"endstream").map(|n| &d[..n])).ok_or_else(none)?).len(),
            (None, End::Loose(_)) => {
                let mut to = s;
                loop {
                    let Some(i) = find(&b[to..], b"end") else {
                        l.at = b.len();
                        return Err(none());
                    };
                    to += i;
                    if b[to..].starts_with(b"endstream") || b[to..].starts_with(b"endobj") {
                        break;
                    }
                    to += 3;
                }
                s + trim_line(&b[s..to]).len()
            }
        };
        data = Some(s..e);
        l.at = e;
        if !l.is("endstream") && !matches!(end, End::Loose(_)) {
            return Err(none());
        }
    }
    let ended = l.is("endobj");
    if !ended && !matches!(end, End::Loose(_)) {
        return Err(format!("object {num} has no endobj"));
    }
    Ok(Object { num, gen, at, val, data, exact, ended, mended, end: l.at })
}

/// The generation of object `num`, if it starts at `at`
fn starts(b: &[u8], at: usize, num: u32) -> Option<u32> {
    let mut l = Lex::new(b, at);
    let gen = l.uint().filter(|n| *n == u64::from(num)).and_then(|_| l.uint())?;
    u32::try_from(gen).ok().filter(|_| l.is("obj"))
}

/// Without the one line end it finishes with
fn trim_line(d: &[u8]) -> &[u8] {
    d.strip_suffix(b"\r\n").or_else(|| d.strip_suffix(b"\n")).or_else(|| d.strip_suffix(b"\r")).unwrap_or(d)
}

// --- the cross-reference ----------------------------------------------------------------------------

/// Where an object in use is
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// At this place in the file, with this generation
    At(usize, u32),
    /// In this object stream, so many objects in
    Packed(u32, u32),
}

/// A number and where its object is: None if it's free
type Row = (u32, Option<Place>);

/// One cross-reference section
struct Section {
    rows: Vec<Row>,
    /// Its trailer (for a stream, the stream's dictionary)
    trailer: Node,
    /// It's a stream, not a table
    stream: bool,
    /// What a stricter reader than this may not forgive
    fault: Option<String>,
}

/// The section at `at`, of no more than `left` rows (taken off it)
fn section(b: &[u8], at: usize, left: &mut u64) -> Res<Section> {
    let mut take = |n: u64| {
        *left = left.checked_sub(n).ok_or("its cross-reference is too long")?;
        Ok::<(), String>(())
    };
    let mut l = Lex::new(b, at);
    let mut rows = Vec::new();
    if l.is("xref") {
        while !l.is("trailer") {
            let bad = || format!("a broken cross-reference table at {at}");
            let first = l.uint().ok_or_else(bad)?;
            let count = l.uint().ok_or_else(bad)?;
            for i in 0..count {
                take(1)?;
                let (offset, gen) = (l.uint().ok_or_else(bad)?, l.uint().ok_or_else(bad)?);
                let num = first.checked_add(i).and_then(|n| u32::try_from(n).ok()).filter(|n| *n <= MAX_OBJECT).ok_or_else(bad)?;
                let gen = u32::try_from(gen).map_err(|_| bad())?;
                let used = l.is("n");
                if !used {
                    l.expect("f").map_err(|_| bad())?;
                }
                rows.push((num, used.then_some(Place::At(offset as usize, gen))));
            }
        }
        let trailer = l.value(0)?;
        if !matches!(trailer.val, Val::Dict(_)) {
            return Err(format!("no trailer after the table at {at}"));
        }
        return Ok(Section { rows, trailer, stream: false, fault: None });
    }
    let ob = object(b, at, LOOSE)?;
    let data = ob.data.clone().filter(|_| !ob.mended).ok_or_else(|| format!("no cross-reference at {at}"))?;
    let bad = |what: &str| format!("the cross-reference stream at {at} has {what}");
    let fault = if !ob.val.named("Type", "XRef") {
        Some(bad("no /Type"))
    } else if !ob.ended || !ob.exact || !ob.told() {
        Some(bad("no proper end"))
    } else {
        None
    };
    let ints = |v: &Node| match &v.val {
        Val::Array(a) => a.iter().map(|n| if let Val::Int(i) = n.val { u64::try_from(i).ok() } else { None }).collect::<Option<Vec<u64>>>(),
        _ => None,
    };
    let w = ob.val.get("W").and_then(ints).filter(|w| w.len() == 3 && w.iter().all(|n| *n <= 8) && w.iter().any(|n| *n > 0)).ok_or_else(|| bad("no widths"))?;
    let index = match ob.val.get("Index") {
        Some(v) => ints(v).filter(|v| v.len() % 2 == 0).ok_or_else(|| bad("a broken index"))?,
        None => vec![0, ob.val.int("Size").and_then(|n| u64::try_from(n).ok()).ok_or_else(|| bad("no size"))?],
    };
    // (Before anything is unpacked, or room made for it)
    for run in index.chunks(2) {
        if run[0].checked_add(run[1]).is_none_or(|end| end > u64::from(MAX_OBJECT) + 1) {
            return Err(bad("a number too big"));
        }
        take(run[1])?;
    }
    let data = unpack(&ob.val, &b[data], MAX_UNPACKED).map_err(|e| bad(&e))?;
    let mut lines = data.chunks_exact(w.iter().sum::<u64>() as usize);
    for run in index.chunks(2) {
        for num in run[0]..run[0] + run[1] {
            let mut line = lines.next().ok_or_else(|| bad("rows missing"))?;
            let mut field = |n: u64| {
                let (f, rest) = line.split_at(n as usize);
                line = rest;
                f.iter().fold(0, |v, c| v << 8 | u64::from(*c))
            };
            let (kind, a, g) = (field(w[0]), field(w[1]), field(w[2]));
            let small = |n: u64| u32::try_from(n).map_err(|_| bad("a broken row"));
            let place = match if w[0] == 0 { 1 } else { kind } {
                1 => Some(Place::At(a as usize, small(g)?)),
                2 => Some(Place::Packed(small(a)?, small(g)?)),
                _ => None,
            };
            rows.push((num as u32, place));
        }
    }
    Ok(Section { rows, trailer: ob.val, stream: true, fault })
}

/// A cross-reference stream's rows: plain, or deflated, with a PNG predictor or none
fn unpack<'a>(dict: &Node, data: &'a [u8], most: u64) -> Res<Cow<'a, [u8]>> {
    let one = |key: &str| match dict.get(key) {
        Some(Node { val: Val::Array(a), .. }) if a.len() <= 1 => Ok(a.first()),
        Some(Node { val: Val::Array(_), .. }) => Err("more than one filter".to_string()),
        v => Ok(v),
    };
    let Some(filter) = one("Filter")? else { return Ok(data.into()) };
    if !filter.is_name("FlateDecode") {
        return Err("a filter Folio doesn't know".into());
    }
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(data).take(most + 1).read_to_end(&mut out).map_err(|_| "data that doesn't unpack")?;
    if out.len() as u64 > most {
        return Err("data that unpacks to too much".into());
    }
    let Some(p) = one("DecodeParms")? else { return Ok(out.into()) };
    let int = |key, or| p.int(key).unwrap_or(or);
    match int("Predictor", 1) {
        1 => Ok(out.into()),
        10..=15 => {
            let bits = int("Colors", 1).checked_mul(int("BitsPerComponent", 8)).filter(|b| (1..=1024).contains(b)).ok_or("a broken predictor")? as usize;
            let cols = usize::try_from(int("Columns", 1)).ok().filter(|c| (1..=1 << 20).contains(c)).ok_or("a broken predictor")?;
            Ok(unfilter(&out, (bits * cols).div_ceil(8), bits.div_ceil(8)).into())
        }
        _ => Err("a predictor Folio doesn't know".into()),
    }
}

/// PNG's row filters undone
fn unfilter(data: &[u8], row: usize, px: usize) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(data.len());
    for line in data.chunks_exact(row + 1) {
        let start = out.len();
        for (i, c) in line[1..].iter().enumerate() {
            let up = if start >= row { out[start - row + i] } else { 0 };
            let left = if i >= px { out[start + i - px] } else { 0 };
            let corner = if i >= px && start >= row { out[start - row + i - px] } else { 0 };
            out.push(c.wrapping_add(match line[0] {
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => {
                    let p = i16::from(left) + i16::from(up) - i16::from(corner);
                    let d = |v: u8| (p - i16::from(v)).abs();
                    if d(left) <= d(up) && d(left) <= d(corner) {
                        left
                    } else if d(up) <= d(corner) {
                        up
                    } else {
                        corner
                    }
                }
                _ => 0,
            }));
        }
    }
    out
}

/// A file's whole cross-reference
pub(crate) struct Xref {
    /// Where the last section is, and every section
    at: usize,
    sections: BTreeSet<usize>,
    last: Section,
    map: HashMap<u32, Option<Place>>,
    /// Above every number it gives a place or calls free (it may say more: that's not taken from it)
    size: u32,
    /// What other readers may stumble over in it
    fault: Option<String>,
    /// An object this can't see: a mistake of Folio's own, for the test that such a one is caught
    blind: Option<u32>,
}

/// `FOLIO_SAVE_FAULT=drop:7` (tests only, never set in a real run)
fn blind() -> Option<u32> {
    std::env::var("FOLIO_SAVE_FAULT").ok()?.strip_prefix("drop:")?.parse().ok()
}

/// Where the file says its last cross-reference is. `b` is the end of a file, `before` bytes in.
fn startxref(b: &[u8], before: usize) -> Res<usize> {
    let tail = b.len().saturating_sub(TAIL);
    let at = rfind(&b[tail..], b"startxref").ok_or("no startxref")? + tail;
    let to = Lex::new(b, at + 9).uint().ok_or("startxref says nothing")? as usize;
    if to == 0 || to < before || to - before >= at {
        return Err(format!("startxref says {to}, which isn't in the file"));
    }
    Ok(to)
}

impl Xref {
    /// From its last section back to its first
    pub(crate) fn read(b: &[u8]) -> Res<Xref> {
        let at = startxref(b, 0)?;
        let mut map = HashMap::new();
        let mut sections = BTreeSet::new();
        let mut last = None;
        let mut size = 0;
        let mut fault = None;
        let mut left = MAX_ROWS;
        let mut next = Some(at);
        while let Some(at) = next {
            if !sections.insert(at) || sections.len() > SECTIONS {
                return Err("its cross-reference goes in a circle".into());
            }
            let mut s = section(b, at, &mut left)?;
            let place = |key: &str| match s.trailer.get(key) {
                None => Ok(None),
                Some(Node { val: Val::Int(i), .. }) if *i >= 0 && (*i as u64) < b.len() as u64 => Ok(Some(*i as usize).filter(|i| *i > 0)),
                Some(_) => Err(format!("the section at {at} has a broken /{key}")),
            };
            let (prev, beside) = (place("Prev")?, place("XRefStm")?);
            // (A hybrid file's table calls free what only its stream lists)
            for (n, p) in s.rows.iter().filter(|(_, p)| p.is_some()) {
                map.entry(*n).or_insert(*p);
            }
            if let Some(x) = beside {
                let x = section(b, x, &mut left)?;
                fault = fault.or(x.fault);
                for (n, p) in x.rows {
                    map.entry(n).or_insert(p);
                }
            }
            for (n, _) in s.rows.iter().filter(|(_, p)| p.is_none()) {
                map.entry(*n).or_insert(None);
            }
            match s.trailer.int("Size").and_then(|n| u32::try_from(n).ok()).filter(|n| *n <= MAX_OBJECT + 1) {
                Some(n) => size = size.max(n),
                None => fault = fault.or_else(|| Some(format!("the section at {at} has no /Size"))),
            }
            fault = fault.or(s.fault.take());
            next = prev;
            last.get_or_insert(s);
        }
        let last = last.ok_or("no cross-reference")?;
        if !matches!(last.trailer.get("Root"), Some(Node { val: Val::Ref(..), .. })) {
            return Err("its trailer has no /Root".into());
        }
        let listed = map.keys().max().map_or(0, |n| n + 1);
        size = if last.trailer.int("Size").is_none() { listed } else { size.min(listed) };
        Ok(Xref { at, sections, last, map, size, fault, blind: blind() })
    }

    /// By reading the file through, whatever its cross-reference says, under `trailer`
    fn found(b: &[u8], trailer: Node) -> Res<Xref> {
        let (map, shut) = through(b, trailer.get("Encrypt").is_some(), &mut |_| {});
        if shut {
            return Err("its objects are packed and encrypted, and its cross-reference is no use".into());
        }
        let size = map.keys().max().map_or(0, |n| n + 1);
        let map = map.into_iter().map(|(n, p)| (n, Some(p))).collect();
        let last = Section { rows: Vec::new(), trailer, stream: false, fault: None };
        Ok(Xref { at: 0, sections: BTreeSet::new(), last, map, size, fault: Some("it's no use".into()), blind: blind() })
    }

    fn place(&self, num: u32) -> Option<Place> {
        self.map.get(&num).copied().flatten()
    }

    fn at(&self, num: u32) -> Option<usize> {
        match self.place(num) {
            Some(Place::At(at, _)) => Some(at),
            _ => None,
        }
    }

    /// Where object `num` is, if it's where it's said to be and isn't a cross-reference itself.
    /// The generation is the object's own: pdfium goes by the number alone, so what the
    /// cross-reference says of it may be wrong, and its key (if it has one) is made from its own.
    fn holds(&self, b: &[u8], num: u32) -> Option<Place> {
        if self.blind == Some(num) {
            return None;
        }
        match self.place(num)? {
            Place::At(at, _) => starts(b, at, num).filter(|_| !self.sections.contains(&at)).map(|gen| Place::At(at, gen)),
            packed @ Place::Packed(s, _) => self.at(s).and_then(|at| starts(b, at, s)).map(|_| packed),
        }
    }
}

/// Object `num`'s value as a stream's length, `at` finding an object in `b`
fn length(b: &[u8], at: Option<usize>) -> Option<usize> {
    match object(b, at?, LOOSE).ok()?.val.val {
        Val::Int(n) => usize::try_from(n).ok(),
        _ => None,
    }
}

/// The next thing from `from` on that looks like the start of an object ("12 0 obj"): its place,
/// and just past it
fn header(b: &[u8], mut from: usize) -> Option<(usize, usize)> {
    loop {
        let i = find(b.get(from..)?, b"obj")? + from;
        let back = |mut i: usize, f: fn(u8) -> bool| {
            while i > from && f(b[i - 1]) {
                i -= 1;
            }
            i
        };
        let digit = |c: u8| c.is_ascii_digit();
        let gen = back(back(i, white), digit);
        let at = back(back(gen, white), digit);
        from = i + 3;
        let mut l = Lex::new(b, at);
        if l.uint().is_some() && l.uint().is_some() && l.is("obj") {
            return Some((at, from));
        }
    }
}

/// Every object there is, by reading the file through, as a reader does that has to repair it: of
/// each number the last counts. `each` sees them all in their order. Also whether some are packed
/// where they can't be seen (`sealed`: the file is encrypted).
fn through(b: &[u8], sealed: bool, each: &mut dyn FnMut(&Object)) -> (HashMap<u32, Place>, bool) {
    let mut map = HashMap::new();
    // Which object stream (by its place) each packed one is in
    let mut inside: HashMap<u32, usize> = HashMap::new();
    let mut shut = false;
    let mut room = MAX_ALL_UNPACKED;
    // What's read for nothing, of text that only looks like objects
    let mut waste = (b.len() as u64).saturating_mul(16).saturating_add(1 << 24);
    let mut from = 0;
    while let Some((at, next)) = header(b, from) {
        from = next;
        let mut l = Lex::new(b, at);
        let Ok(o) = object_in(&mut l, LOOSE) else {
            // (pdfium may still make something of it)
            let mut head = Lex::new(b, at);
            if let (Some(num), Some(gen)) = (head.uint(), head.uint()) {
                if let (Ok(num @ 1..=MAX_OBJECT), Ok(gen)) = (u32::try_from(num), u32::try_from(gen)) {
                    map.entry(num).or_insert(Place::At(at, gen));
                }
            }
            waste = waste.saturating_sub((l.at - at) as u64);
            if waste == 0 {
                log::warn!("too much in the file only looks like objects");
                break;
            }
            continue;
        };
        // (An object's insides aren't looked through: a PDF attached to this one has its own)
        // Where a broken one ends is a guess, though.
        if o.mended {
            waste = waste.saturating_sub((o.end - at) as u64);
        } else {
            from = from.max(o.end);
        }
        if o.num == 0 || o.num > MAX_OBJECT || (o.data.is_some() && o.val.named("Type", "XRef")) {
            continue;
        }
        each(&o);
        map.insert(o.num, Place::At(o.at, o.gen));
        if o.data.is_some() && o.val.named("Type", "ObjStm") {
            if sealed {
                shut = true;
            } else if let Some((data, list)) = packed(b, &o, room.min(MAX_UNPACKED)) {
                room -= (data.len() as u64).min(room);
                for (i, (n, _)) in list.iter().enumerate() {
                    map.insert(*n, Place::Packed(o.num, i as u32));
                    inside.insert(*n, o.at);
                }
            }
        }
    }
    // What was in an object stream that has been replaced is gone
    let gone: Vec<u32> = map
        .iter()
        .filter(|(n, p)| matches!(p, Place::Packed(s, _) if !matches!(map.get(s), Some(Place::At(at, _)) if inside.get(n) == Some(at))))
        .map(|(n, _)| *n)
        .collect();
    gone.iter().for_each(|n| {
        map.remove(n);
    });
    (map, shut)
}

/// An object stream unpacked, and each object in it: its number and place
type Unpacked<'a> = (Cow<'a, [u8]>, Vec<(u32, usize)>);

fn packed<'a>(b: &'a [u8], ob: &Object, most: u64) -> Option<Unpacked<'a>> {
    let data = unpack(&ob.val, &b[ob.data.clone()?], most).ok()?;
    let first = usize::try_from(ob.val.int("First")?).ok()?;
    let mut list = Vec::new();
    let mut l = Lex::new(&data, 0);
    while let Some((n, at)) = l.uint().zip(l.uint()).filter(|_| l.at <= first && list.len() < MAX_OBJECT as usize) {
        list.push((u32::try_from(n).ok().filter(|n| *n <= MAX_OBJECT)?, first.checked_add(usize::try_from(at).ok()?)?));
    }
    Some((data, list))
}

/// A mended value's bytes, without what doesn't belong
fn sound(b: &[u8], v: &Node) -> Vec<u8> {
    let mut out = Vec::new();
    match &v.val {
        Val::Array(a) => {
            out.push(b'[');
            a.iter().for_each(|v| out.extend([b" ".to_vec(), sound(b, v)].concat()));
            out.extend(b" ]");
        }
        Val::Dict(d) => {
            out.extend(b"<<");
            for (k, v) in d {
                put_name(&mut out, k);
                out.extend(sound(b, v));
            }
            out.extend(b" >>");
        }
        _ => out.extend_from_slice(&b[v.at.clone()]),
    }
    out
}

/// ` /Name ` as a file has it
fn put_name(out: &mut Vec<u8>, name: &[u8]) {
    out.extend_from_slice(b" /");
    for c in name {
        if regular(*c) && *c != b'#' && c.is_ascii_graphic() {
            out.push(*c);
        } else {
            out.extend_from_slice(format!("#{c:02X}").as_bytes());
        }
    }
    out.push(b' ');
}

/// Object `num` of `b`, `place` finding it, and the bytes it's in: `b`, or what it was packed in
/// (which may take no more than `room`, for all that's asked for)
fn fetch<'a>(b: &'a [u8], num: u32, place: &dyn Fn(u32) -> Option<Place>, room: &Cell<u64>) -> Option<(Cow<'a, [u8]>, Object)> {
    let len = |n| length(b, if let Some(Place::At(at, _)) = place(n) { Some(at) } else { None });
    match place(num)? {
        Place::At(at, _) => {
            let o = object(b, at, End::Loose(&len)).ok().filter(|o| o.num == num)?;
            if !o.mended {
                return Some((b.into(), o));
            }
            let mut clean = [format!("{num} {} obj\n", o.gen).as_bytes(), &sound(b, &o.val)].concat();
            if let Some(d) = o.data {
                clean = [&clean[..], b"\nstream\n", &b[d], b"\nendstream"].concat();
            }
            clean.extend(b"\nendobj\n");
            let b = clean;
            let o = object(&b, 0, End::Before(b.len())).ok()?;
            Some((b.into(), o))
        }
        Place::Packed(s, i) => {
            let Some(Place::At(at, _)) = place(s) else { return None };
            let (data, list) = packed(b, &object(b, at, End::Loose(&len)).ok()?, room.get().min(MAX_UNPACKED))?;
            room.set(room.get().saturating_sub(data.len() as u64));
            let (n, at) = *list.get(i as usize)?;
            let v = Lex::new(&data, at).value(0).ok().filter(|_| n == num)?;
            let b = [format!("{num} 0 obj\n").as_bytes(), &data[v.at], b"\nendobj\n"].concat();
            let o = object(&b, 0, End::Told).ok()?;
            Some((b.into(), o))
        }
    }
}

/// How a file is encrypted
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seal {
    /// Each object's key is its own, made from its number and generation (all but AES-256)
    own_keys: bool,
    aes: bool,
    /// The XMP metadata too (as it is unless the file says otherwise)
    metadata: bool,
}

impl Seal {
    fn of(dict: &Node) -> Res<Seal> {
        let v = dict.int("V").unwrap_or(0);
        let open = dict.get("EncryptMetadata").is_some_and(|m| matches!(m.val, Val::False)) || dict.get("StmF").is_none_or(|f| f.is_name("Identity"));
        let aes = v >= 4 && dict.get("CF").is_some_and(|cf| matches!(&cf.val, Val::Dict(d) if d.iter().any(|(_, f)| f.named("CFM", "AESV2") || f.named("CFM", "AESV3"))));
        match v {
            1..=5 => Ok(Seal { own_keys: v < 5, aes, metadata: v < 4 || !open }),
            _ => Err("an encryption Folio doesn't know".into()),
        }
    }

    /// From the encryption dictionary the trailer names, `at` finding an object in `b`
    fn read(b: &[u8], trailer: &Node, at: impl Fn(u32) -> Option<usize>) -> Res<Option<Seal>> {
        match trailer.get("Encrypt") {
            None => Ok(None),
            Some(Node { val: Val::Ref(n, _), .. }) => {
                let at = at(*n).ok_or("its encryption dictionary is missing")?;
                Seal::of(&object(b, at, LOOSE)?.val).map(Some)
            }
            Some(d) => Seal::of(d).map(Some),
        }
    }

    /// Whether metadata meant to be encrypted lies open. `data` is as stored.
    fn lies_open(self, ob: &Object, b: &[u8]) -> bool {
        let Some(data) = ob.data.as_ref().map(|d| &b[d.clone()]).filter(|_| self.metadata && !ob.val.filtered("Crypt")) else { return false };
        // (AES: a 16-byte start value, then whole blocks. A length that's a guess proves nothing.)
        (self.aes && ob.exact && (data.len() < 32 || data.len() % 16 != 0)) || is_xmp(data) || inflates(data)
    }
}

/// Packed metadata that doesn't say so (what pdfium makes of it)
fn unnamed(ob: &Object, b: &[u8]) -> bool {
    ob.is_metadata() && ob.val.get("Filter").is_none() && ob.data.as_ref().is_some_and(|d| inflates(&b[d.clone()]))
}

fn is_xmp(b: &[u8]) -> bool {
    [&b"<?xpacket"[..], b"<x:xmpmeta", b"http://ns.adobe.com/xap/", b"<rdf:RDF"].iter().any(|w| find(b, w).is_some())
}

/// A whole deflated stream, its checksum right: encrypted bytes never are
fn inflates(b: &[u8]) -> bool {
    // (So much that unpacks isn't chance either)
    std::io::copy(&mut flate2::read::ZlibDecoder::new(b).take(MAX_PEEK), &mut std::io::sink()).is_ok_and(|n| n > 0)
}

// --- writing ----------------------------------------------------------------------------------------

/// A value's bytes, its references with the generation they should have (`gen_of`: None for as
/// it is)
fn fixed(b: &[u8], v: &Node, gen_of: &dyn Fn(u32) -> Option<u32>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut from = v.at.start;
    v.refs(&mut |n, g, at| {
        if let Some(want) = gen_of(n).filter(|w| *w != g) {
            out.extend_from_slice(&b[from..at.start]);
            out.extend_from_slice(format!(" {n} {want} R ").as_bytes());
            from = at.end;
        }
    });
    out.extend_from_slice(&b[from..v.at.end]);
    out
}

/// A PDF being written from the pieces of others, and where each object went
struct Sink<W: Write> {
    w: W,
    at: usize,
    rows: Vec<Row>,
}

impl<W: Write> Sink<W> {
    fn put(&mut self, b: &[u8]) -> std::io::Result<()> {
        self.at += b.len();
        self.w.write_all(b)
    }

    /// `ob` from `b`, under generation `gen`, with the generations its references should have
    /// (`gen_of`: None for as it is) and its length told
    fn object(&mut self, b: &[u8], ob: &Object, gen: u32, gen_of: &dyn Fn(u32) -> Option<u32>) -> std::io::Result<()> {
        let mut fix: Vec<(Range<usize>, String)> = Vec::new();
        ob.val.refs(&mut |n, g, at| {
            if let Some(want) = gen_of(n).filter(|w| *w != g) {
                fix.push((at.clone(), format!("{n} {want} R")));
            }
        });
        if let Some(d) = ob.data.as_ref().filter(|_| !ob.told()) {
            match ob.val.get("Length") {
                Some(l) => {
                    fix.retain(|(at, _)| at.start < l.at.start || at.end > l.at.end);
                    fix.push((l.at.clone(), d.len().to_string()));
                }
                None => fix.push((ob.val.at.end - 2..ob.val.at.end - 2, format!("/Length {}", d.len()))),
            }
        }
        if unnamed(ob, b) {
            fix.push((ob.val.at.end - 2..ob.val.at.end - 2, "/Filter /FlateDecode".into()));
        }
        fix.sort_by_key(|(at, _)| at.start);
        self.rows.push((ob.num, Some(Place::At(self.at, gen))));
        self.put(format!("{} {gen} obj\n", ob.num).as_bytes())?;
        let mut from = ob.val.at.start;
        for (at, with) in fix {
            self.put(&b[from..at.start])?;
            // (`/Length 5` may have touched what it followed: never two words in one)
            self.put(format!(" {with} ").as_bytes())?;
            from = at.end;
        }
        self.put(&b[from..ob.val.at.end])?;
        if let Some(d) = &ob.data {
            self.put(b"\nstream\n")?;
            self.put(&b[d.clone()])?;
            self.put(b"\nendstream")?;
        }
        self.put(b"\nendobj\n")
    }

    /// The cross-reference of everything put: a stream (object `size` itself) or a table. `all`:
    /// it's the only one the file has.
    fn finish(&mut self, trailer: &[u8], size: u32, stream: bool, all: bool) -> std::io::Result<()> {
        let at = self.at;
        // (A table with no rows at all is one some readers call broken)
        if all || (self.rows.is_empty() && !stream) {
            self.rows.push((0, None));
        }
        if stream {
            self.rows.push((size, Some(Place::At(at, 0))));
        }
        self.rows.sort_unstable_by_key(|r| r.0);
        let mut data = Vec::new();
        if stream {
            let bytes = |n: usize| (usize::BITS - n.leading_zeros()).div_ceil(8) as usize;
            let row = |r: &Row| match r.1 {
                None => (0, 0, 65535),
                Some(Place::At(at, gen)) => (1, at, gen as usize),
                Some(Place::Packed(s, i)) => (2, s as usize, i as usize),
            };
            let wide = |f: fn((u8, usize, usize)) -> usize, least: usize| self.rows.iter().map(|r| bytes(f(row(r)))).max().unwrap_or(0).max(least);
            let (a, g) = (wide(|r| r.1, 4), wide(|r| r.2, 2));
            const LONG: usize = std::mem::size_of::<usize>();
            for r in &self.rows {
                let (kind, x, y) = row(r);
                data.push(kind);
                data.extend_from_slice(&x.to_be_bytes()[LONG - a..]);
                data.extend_from_slice(&y.to_be_bytes()[LONG - g..]);
            }
            let index: String = runs(&self.rows).iter().map(|r| format!("{} {} ", r[0].0, r.len())).collect();
            self.put(format!("{size} 0 obj\n<< /Type /XRef /W [1 {a} {g}] /Index [{}] /Length {} /Size {}", index.trim_end(), data.len(), size + 1).as_bytes())?;
        } else {
            let mut table = String::from("xref\n");
            let row = |r: &Row| match r.1 {
                Some(Place::At(at, gen)) => format!("{at:010} {gen:05} n \n"),
                _ => "0000000000 65535 f \n".into(),
            };
            if all && size as usize <= 1024 + 16 * self.rows.len() {
                // One run from 0, as a file never updated has; the numbers not used are free. (Not
                // if they're most of them: a few KB would grow to many MB.)
                table += &format!("0 {size}\n");
                let mut rows = self.rows.iter().peekable();
                for n in 0..size {
                    table += &rows.next_if(|r| r.0 == n).map_or_else(|| row(&(n, None)), row);
                }
            } else {
                for run in runs(&self.rows) {
                    table += &format!("{} {}\n", run[0].0, run.len());
                    table.extend(run.iter().map(row));
                }
            }
            self.put(table.as_bytes())?;
            self.put(format!("trailer\n<< /Size {size}").as_bytes())?;
        }
        self.put(trailer)?;
        self.put(b" >>\n")?;
        if stream {
            self.put(b"stream\n")?;
            self.put(&data)?;
            self.put(b"\nendstream\nendobj\n")?;
        }
        self.put(format!("startxref\n{at}\n%%EOF\n").as_bytes())
    }
}

/// Rows in number order, cut where a number is missing
fn runs(rows: &[Row]) -> Vec<&[Row]> {
    rows.chunk_by(|a, b| b.0 == a.0 + 1).collect()
}

/// What a trailer says of the document, not of the section it's in (nor the key `but`)
fn carried(b: &[u8], trailer: &Node, but: Option<&str>, gen_of: &dyn Fn(u32) -> Option<u32>) -> Vec<u8> {
    // (The last ones are an object stream's: pdfium takes them for a damaged file's trailer)
    const OF_THE_SECTION: [&str; 16] = ["N", "First", "Extends", "Size", "Prev", "XRefStm", "Type", "W", "Index", "Length", "Filter", "DecodeParms", "DL", "F", "FFilter", "FDecodeParms"];
    let Val::Dict(d) = &trailer.val else { return Vec::new() };
    let mut out = Vec::new();
    for (k, v) in d.iter().filter(|(k, _)| !OF_THE_SECTION.iter().copied().chain(but).any(|s| s.as_bytes() == k.as_slice())) {
        put_name(&mut out, k);
        out.extend(fixed(b, v, gen_of));
    }
    out
}

/// An object pdfium wrote: its number, and where it lies (up to what's next)
type Piece = (u32, Range<usize>);

/// What pdfium wrote, `out` being the end of its file, from `before` on: its cross-reference, and
/// each object's number and place in `out`, in the order they lie
fn written(out: &[u8], before: usize) -> Res<(Section, Vec<Piece>)> {
    let x = startxref(out, before)? - before;
    let mut left = MAX_ROWS;
    let s = section(out, x, &mut left)?;
    let place = |p: &Option<Place>| if let Some(Place::At(at, _)) = p { at.checked_sub(before).filter(|at| *at < x) } else { None };
    let mut at: Vec<(usize, u32)> = s.rows.iter().filter_map(|(n, p)| Some((place(p)?, *n))).collect();
    at.sort_unstable();
    if at.is_empty() {
        return Err("nothing was written".into());
    }
    let ends = at.iter().skip(1).map(|n| n.0).chain([x]);
    let objs = at.iter().zip(ends).map(|((at, n), end)| (*n, *at..end)).collect();
    Ok((s, objs))
}

/// One of the objects `written` lists
fn one(out: &[u8], (n, at): &Piece) -> Res<Object> {
    let ob = object(out, at.start, End::Before(at.end))?;
    if ob.num != *n || ob.end > at.end || out[ob.end..at.end].iter().any(|c| !white(*c)) {
        return Err(format!("object {n} isn't written as its place says"));
    }
    Ok(ob)
}

/// The file from its header on: what places in it count from
pub(crate) fn from_header(b: &[u8]) -> &[u8] {
    &b[find(&b[..b.len().min(1024)], b"%PDF-").unwrap_or(0)..]
}

fn is_ref(v: Option<&Node>) -> Option<u32> {
    match v {
        Some(Node { val: Val::Ref(n, _), .. }) => Some(*n),
        _ => None,
    }
}

/// What a save did to the document's metadata on purpose
#[derive(Default)]
pub(crate) struct Healed {
    /// Metadata that lay open, though the file is encrypted, and what it said: an encrypted copy
    /// from before that counts again
    pub(crate) closed: HashMap<u32, Vec<u8>>,
    /// Metadata a damaged file has no readable copy of
    pub(crate) lost: HashSet<u32>,
}

/// The update that should follow `base` (the original, from its header on) in place of `tail`,
/// the one pdfium wrote there. `repaired`: pdfium could make nothing of the original's
/// cross-reference. `all`: keep whatever pdfium wrote again, not Folio's own work alone. `heal`:
/// metadata left open gives way to its encrypted copy from before, if there's one (it's answered
/// which: they're to say the same).
pub(crate) fn update(base: &[u8], tail: &[u8], repaired: bool, all: bool, heal: bool) -> Result<(Vec<u8>, Healed), Fault> {
    let again = |e: String| Fault::Update(e);
    let (theirs, objs) = written(tail, base.len()).map_err(again)?;
    let objs: Vec<Object> = objs.iter().map(|o| one(tail, o)).collect::<Res<_>>().map_err(again)?;
    let read = if repaired { Err("pdfium had to repair it".into()) } else { Xref::read(base) };
    // (`said`: what the trailer is part of)
    let (old, said) = match read {
        Ok(x) => (x, base),
        Err(why) => {
            log::info!("the original's cross-reference is no use ({why}): the file is read through");
            (Xref::found(base, theirs.trailer).map_err(again)?, tail)
        }
    };
    // The new section leads on to the original's, if other readers can follow it there; else it
    // lists the whole file itself
    let fresh = old.fault.is_some();
    if let Some(why) = &old.fault {
        log::info!("the update lists the whole file: {why}");
    }
    let len = |n| length(base, old.at(n));
    let place = |n| old.place(n);
    let seal = Seal::read(base, &old.last.trailer, |n| old.at(n)).map_err(again)?;
    // Folio's work: what's new, and what leads to it
    let new: BTreeSet<u32> = objs.iter().map(|o| o.num).filter(|n| old.place(*n).is_none()).collect();
    let encrypt = is_ref(old.last.trailer.get("Encrypt"));
    let room = Cell::new(MAX_ALL_UNPACKED);
    let page = |o: &Object| {
        let kind = o.val.get("Type").and_then(|t| match &t.val {
            Val::Ref(n, _) => fetch(base, *n, &place, &room).map(|f| f.1.val.is_name("Page")),
            _ => Some(t.is_name("Page")),
        });
        let has = |k: &str| o.val.get(k).is_some();
        // (Without a type it can be told by, by what only a page has)
        o.data.is_none() && kind.unwrap_or(has("Parent") && !has("Kids") && !has("Subtype") && !has("FT") && ["Annots", "MediaBox", "Contents", "Resources"].into_iter().any(has))
    };
    let mut keep: BTreeSet<u32> = new.clone();
    for o in objs.iter().filter(|o| !new.contains(&o.num)) {
        let mut leads = all && !o.is_metadata() && encrypt != Some(o.num) && !(o.data.is_some() && (o.val.named("Type", "XRef") || o.val.named("Type", "ObjStm")));
        o.val.refs(&mut |n, _, _| leads |= new.contains(&n));
        if page(o) {
            leads = true;
            keep.extend(is_ref(o.val.get("Annots")));
        }
        if leads {
            keep.insert(o.num);
        }
    }
    // What strict readers can't find: they look for generation 0, and the object says it's another.
    // It's written once more, as 0, unless that would undo its encryption or touch what's signed.
    let mut again0: Vec<Object> = Vec::new();
    if fresh && !may_be_signed(base) {
        let mut left = MAX_AGAIN;
        for (n, p) in old.map.iter().filter(|(n, _)| !keep.contains(n) && encrypt != Some(**n)) {
            let (Some(Place::At(at, 0)), Some(Place::At(_, 1..))) = (p, old.holds(base, *n)) else { continue };
            let Ok(o) = object(base, *at, End::Loose(&len)) else { continue };
            let bound = o.is_metadata() || (seal.is_some_and(|s| s.own_keys) && (o.data.is_some() || o.val.has_strings()));
            if bound || o.mended || !o.ended || o.val.named("Type", "ObjStm") || o.end - o.at > left {
                continue;
            }
            left -= o.end - o.at;
            again0.push(o);
        }
    }
    let as_told: HashSet<u32> = again0.iter().map(|o| o.num).chain(keep.iter().copied()).collect();
    let gen_of = |n: u32| match old.holds(base, n).filter(|_| fresh && !as_told.contains(&n)).or_else(|| old.place(n)) {
        Some(Place::At(_, g)) => Some(g),
        // (What's packed has generation 0, and so has what's new)
        Some(Place::Packed(..)) => Some(0),
        None => new.contains(&n).then_some(0),
    };
    let mut sink = Sink { w: Vec::new(), at: base.len(), rows: Vec::new() };
    let io = |e: std::io::Error| Fault::Io(e.to_string());
    if !base.ends_with(b"\n") && !base.ends_with(b"\r") {
        sink.put(b"\n").map_err(io)?;
    }
    for o in &again0 {
        sink.object(base, o, 0, &gen_of).map_err(io)?;
    }
    // Metadata an earlier Folio left open: its generation and place
    let mut open: HashMap<u32, (u32, usize)> = HashMap::new();
    let mut looks = MAX_BROUGHT;
    for o in &objs {
        if keep.contains(&o.num) {
            let gen = gen_of(o.num).unwrap_or(0);
            if o.is_metadata() || (gen != 0 && seal.is_some_and(|s| s.own_keys) && (o.data.is_some() || o.val.has_strings())) {
                // (pdfium encrypts everything as generation 0)
                return Err(again(format!("object {} can't be updated in place", o.num)));
            }
            sink.object(tail, o, gen, &gen_of).map_err(io)?;
            continue;
        }
        // Left as it lies in the original, but for metadata an earlier Folio spoiled
        if !o.is_metadata() || looks == 0 {
            continue;
        }
        looks -= 1;
        let Some(was) = old.at(o.num).and_then(|at| object(base, at, End::Loose(&len)).ok()) else { continue };
        match seal {
            None if unnamed(&was, base) => sink.object(base, &was, was.gen, &gen_of).map_err(io)?,
            Some(s) if heal && s.lies_open(&was, base) => drop(open.insert(o.num, (was.gen, was.at))),
            _ => {}
        }
    }
    let mut healed = Healed::default();
    if let Some(s) = seal.filter(|_| !open.is_empty()) {
        // As it was before that, if the file still has it: then that counts again. Else it's
        // left as it is.
        let mut good = HashMap::new();
        through(base, true, &mut |o| {
            if o.ended && o.is_metadata() && open.get(&o.num).is_some_and(|(gen, at)| *gen == o.gen && o.at < *at) && !s.lies_open(o, base) {
                good.insert(o.num, Place::At(o.at, o.gen));
            }
        });
        for (n, p) in good {
            sink.rows.push((n, Some(p)));
            healed.closed.insert(n, open.get(&n).and_then(|(_, at)| object(base, *at, End::Loose(&len)).ok()?.data).map_or_else(Vec::new, |d| base[d].to_vec()));
        }
    }
    let size = objs.iter().map(|o| o.num + 1).max().unwrap_or(0).max(old.size);
    let mut stream = old.last.stream;
    let mut trailer = carried(said, &old.last.trailer, None, &|_| None);
    if fresh {
        let have: HashSet<u32> = sink.rows.iter().map(|r| r.0).collect();
        // (What isn't where it's said to be reads as nothing either way)
        sink.rows.extend(old.map.keys().filter(|n| **n > 0 && !have.contains(n)).filter_map(|n| Some((*n, Some(old.holds(base, *n)?)))));
        stream |= sink.rows.iter().any(|r| matches!(r.1, Some(Place::Packed(..))));
    } else {
        trailer.extend_from_slice(format!(" /Prev {}", old.at).as_bytes());
    }
    sink.finish(&trailer, size, stream, fresh).map_err(io)?;
    Ok((sink.w, healed))
}

/// The file pdfium wrote whole in `out`, from a damaged `src`, as it should be, into `to`.
/// (`heal`: as for `update`)
pub(crate) fn whole(src: &[u8], out: &[u8], to: impl Write, heal: bool) -> Result<Healed, Fault> {
    let broken = Fault::Broken;
    let (s, objs) = written(out, 0).map_err(broken)?;
    let at: HashMap<u32, usize> = objs.iter().map(|(n, at)| (*n, at.start)).collect();
    let seal = Seal::read(out, &s.trailer, |n| at.get(&n).copied()).map_err(Fault::Protection)?;
    // What only the original has as it should be: metadata, streams encrypted in a way of their
    // own, and the `/Info` pdfium left out
    let mut raw = BTreeSet::new();
    for o in &objs {
        let o = one(out, o).map_err(broken)?;
        if o.is_metadata() || (seal.is_some() && o.data.is_some() && o.val.filtered("Crypt")) {
            raw.insert(o.num);
        }
    }
    let info = is_ref(s.trailer.get("Info")).filter(|n| !at.contains_key(n));
    let mut best: HashMap<u32, (u8, usize, u32)> = HashMap::new();
    // The last copy that lies open of each
    let mut open: HashMap<u32, (usize, Range<usize>)> = HashMap::new();
    let mut healed = Healed::default();
    let map = if raw.is_empty() && info.is_none() {
        HashMap::new()
    } else {
        // The last of each number counts, as it does to pdfium, but one an earlier Folio spoiled
        // only if there's no other
        through(src, seal.is_some(), &mut |o| {
            if !raw.contains(&o.num) || !(o.is_metadata() || (o.data.is_some() && o.val.filtered("Crypt"))) {
                return;
            }
            let good = if heal && seal.is_some_and(|s| s.lies_open(o, src)) {
                open.insert(o.num, (o.at, o.data.clone().unwrap_or_default()));
                0
            } else {
                u8::from(!unnamed(o, src)) + 1
            };
            if best.get(&o.num).is_none_or(|b| good >= b.0) {
                best.insert(o.num, (good, o.at, o.gen));
            }
        })
        .0
    };
    for (n, (at, data)) in open {
        if best.get(&n).is_some_and(|b| b.0 > 0 && b.1 < at) {
            healed.closed.insert(n, src[data].to_vec());
        }
    }
    let room = Cell::new(MAX_ALL_UNPACKED);
    let place = |n: u32| best.get(&n).map(|(_, at, gen)| Place::At(*at, *gen)).or_else(|| map.get(&n).copied());
    // What comes from the original keeps the generation it was encrypted with; pdfium numbers
    // everything else as generation 0
    let own_keys = seal.is_some_and(|s| s.own_keys);
    let gen_of = |n: u32| match place(n) {
        Some(Place::At(_, gen)) if own_keys && (best.contains_key(&n) || !at.contains_key(&n)) => Some(gen),
        _ => Some(0),
    };
    let mut sink = Sink { w: to, at: 0, rows: Vec::new() };
    let io = |e: std::io::Error| Fault::Io(e.to_string());
    sink.put(&out[..objs[0].1.start]).map_err(io)?;
    for o in &objs {
        let o = one(out, o).map_err(broken)?;
        // The damaged file's own cross-reference and packed objects: written one by one now
        if o.data.is_some() && (o.val.named("Type", "XRef") || o.val.named("Type", "ObjStm")) {
            continue;
        }
        if let Some((b, was)) = Some(o.num).filter(|n| best.contains_key(n)).and_then(|n| fetch(src, n, &place, &room)) {
            sink.object(&b, &was, gen_of(o.num).unwrap_or(0), &gen_of).map_err(io)?;
        } else if o.is_metadata() && seal.is_some_and(|s| s.metadata) {
            // (Nothing can tell where it was, and pdfium's copy is for all to read)
            log::warn!("the damaged file's metadata (object {}) can't be made out, so it's left out", o.num);
            healed.lost.insert(o.num);
        } else {
            sink.object(out, &o, 0, &gen_of).map_err(io)?;
        }
    }
    // The `/Info`, and whatever it points at that isn't there either
    let mut next: Vec<u32> = info.into_iter().collect();
    let mut seen: HashSet<u32> = next.iter().copied().collect();
    let mut gone = None;
    while let Some(n) = next.pop() {
        let found = fetch(src, n, &place, &room).filter(|(_, o)| Some(n) != info || (o.data.is_none() && matches!(o.val.val, Val::Dict(_))));
        if let Some((b, o)) = found {
            sink.object(&b, &o, gen_of(n).unwrap_or(0), &gen_of).map_err(io)?;
            o.val.refs(&mut |n, _, _| {
                if !at.contains_key(&n) && seen.len() < MAX_BROUGHT && seen.insert(n) {
                    next.push(n);
                }
            });
        } else if Some(n) == info {
            // It pointed at nothing before, too
            log::warn!("the damaged file has no /Info (object {n})");
            gone = Some("Info");
        }
    }
    let size = sink.rows.iter().map(|r| r.0).max().unwrap_or(0) + 1;
    sink.finish(&carried(out, &s.trailer, gone, &gen_of), size, false, true).map_err(io)?;
    sink.w.flush().map_err(io)?;
    Ok(healed)
}

/// Whether a file with no signature pdfium lists may be signed all the same
pub(crate) fn may_be_signed(b: &[u8]) -> bool {
    find(b, b"/ByteRange").is_some()
}

// --- the check --------------------------------------------------------------------------------------

/// How a file was made of the original
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Made {
    /// Appended to it. `repaired`: its own cross-reference is no use.
    Appended { repaired: bool },
    /// Written whole
    Whole,
}

/// Whether `out` is a correct file, as private as its original `src` (both from their headers on)
pub(crate) fn check(out: &[u8], src: &[u8], made: Made) -> Result<(), Fault> {
    let broken = Fault::Broken;
    let x = Xref::read(out).map_err(broken)?;
    if let Some(why) = &x.fault {
        return Err(broken(why.clone()));
    }
    let appended = made != Made::Whole;
    let from = if appended { src.len() } else { 0 };
    let prev = x.last.trailer.get("Prev");
    if appended {
        if !out.starts_with(src) {
            return Err(broken("the original's bytes aren't all there".into()));
        }
        if x.at < from || prev.is_some_and(|_| x.last.trailer.int("Prev").map(|p| p as usize) != startxref(src, 0).ok()) {
            return Err(broken("the update doesn't lead to what it updates".into()));
        }
    }
    // It has the whole file to itself, or leads on to the original's
    let fresh = prev.is_none();
    if fresh && x.map.iter().any(|(n, p)| p.is_some() && *n >= x.size) {
        return Err(broken("/Size is too small".into()));
    }
    let seal = Seal::read(out, &x.last.trailer, |n| x.at(n)).map_err(Fault::Protection)?;
    let encrypt = is_ref(x.last.trailer.get("Encrypt"));
    let mut rows: Vec<(usize, u32, u32)> = Vec::new();
    for (n, p) in &x.last.rows {
        let fine = match p {
            Some(Place::At(at, gen)) if *at >= from && *n < x.size => {
                rows.push((*at, *n, *gen));
                true
            }
            // The original's own, in a list of the whole file
            Some(p) if appended && fresh => x.holds(out, *n) == Some(*p),
            // Metadata as it was before it was left open
            Some(Place::At(at, gen)) if appended => starts(out, *at, *n) == Some(*gen) && object(out, *at, LOOSE).is_ok_and(|o| o.ended && o.is_metadata() && !seal.is_some_and(|s| s.lies_open(&o, out))),
            Some(_) => false,
            // (Object 0 is always free; freeing any other in an update would take it from the
            // original. A list of the whole file is held against the original's below.)
            None => fresh || *n == 0,
        };
        if !fine {
            return Err(broken(format!("object {n} isn't among what was written")));
        }
    }
    let was = if made == (Made::Appended { repaired: false }) { Xref::read(src).ok() } else { None };
    if let Some(was) = was.as_ref().filter(|_| fresh) {
        if let Some(n) = was.map.keys().find(|n| **n > 0 && was.holds(src, **n).is_some() && x.place(**n).is_none()) {
            return Err(broken(format!("object {n} is lost")));
        }
    }
    rows.sort_unstable();
    let mut last = from;
    // Metadata that lies open: only as the original had it
    let mut open: Vec<Range<usize>> = Vec::new();
    for (at, n, gen) in rows {
        let o = object(out, at, End::Told).map_err(broken)?;
        if (o.num, o.gen, o.at) != (n, gen, at) || at < last {
            return Err(broken(format!("object {n} isn't where the cross-reference says")));
        }
        last = o.end;
        let mut wrong = None;
        o.val.refs(&mut |r, g, _| {
            let is = match x.place(r) {
                Some(Place::At(_, g)) => g,
                Some(Place::Packed(..)) => 0,
                // (Pointing at nothing is allowed: it reads as null)
                None => g,
            };
            if is != g {
                wrong = Some(r);
            }
        });
        if let Some(r) = wrong {
            return Err(broken(format!("object {n} points at a generation of object {r} that isn't there")));
        }
        if o.is_metadata() && seal.is_some_and(|s| s.lies_open(&o, out)) {
            if appended {
                return Err(Fault::Protection(format!("the metadata in object {n} isn't encrypted")));
            }
            open.extend(o.data.clone());
        } else if unnamed(&o, out) {
            return Err(broken(format!("the metadata in object {n} doesn't say how it's packed")));
        }
        if appended && seal.is_some() && (o.is_metadata() || encrypt == Some(n)) {
            return Err(Fault::Protection(format!("object {n}, which guards the file, was written again")));
        }
    }
    if !open.is_empty() {
        let mut had: HashSet<&[u8]> = HashSet::new();
        through(src, true, &mut |o| had.extend(o.data.clone().filter(|_| o.is_metadata()).map(|d| trim_line(&src[d]))));
        if !open.iter().all(|d| had.contains(trim_line(&out[d.clone()]))) {
            return Err(Fault::Protection("the metadata isn't encrypted, though it was".into()));
        }
    }
    if seal.is_some_and(|s| s.metadata) {
        let mut at = from;
        let mut legible = false;
        for had in &open {
            legible |= is_xmp(&out[at..had.start]);
            at = had.end;
        }
        if legible || is_xmp(&out[at..]) {
            return Err(Fault::Protection("some of the metadata isn't encrypted".into()));
        }
    }
    // Then what the trailer says
    for key in ["Root", "Encrypt", "ID", "Info"] {
        let of = |b: &[u8], t: &Node| t.get(key).map(|v| b[v.at.clone()].to_vec());
        if was.as_ref().is_some_and(|was| of(out, &x.last.trailer) != of(src, &was.last.trailer)) {
            return Err(Fault::Protection(format!("the update has another /{key}")));
        }
        // (An update leaves an `/Info` that points at nothing as it is)
        if fresh && (key == "Root" || !appended) && is_ref(x.last.trailer.get(key)).is_some_and(|n| x.place(n).is_none()) {
            return Err(broken(format!("its /{key} is missing")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Node {
        Lex::new(s.as_bytes(), 0).value(0).unwrap()
    }

    #[test]
    fn values_parse() {
        let s = "<</A 1/B[1 0 R 2 3 0 R(a \\) (b) c)<00ff>]/C#20D/E/F -4/G .5/H true/I<</J 7 0 R>>>>";
        let d = parse(s);
        assert_eq!(d.at, 0..s.len());
        assert_eq!((d.int("A"), d.int("F"), d.int("G")), (Some(1), Some(-4), None));
        assert!(d.named("C D", "E"));
        let mut refs = Vec::new();
        d.refs(&mut |n, g, at| refs.push((n, g, &s[at.clone()])));
        assert_eq!(refs, [(1, 0, "1 0 R"), (3, 0, "3 0 R"), (7, 0, "7 0 R")]);
        for bad in ["<</A", "[1 2", "(a", "<00", ")", ""] {
            assert!(Lex::new(bad.as_bytes(), 0).value(0).is_err(), "{bad}");
        }
        assert!(Lex::new("[".repeat(100_000).as_bytes(), 0).value(0).is_err(), "nested without end");
    }

    #[test]
    fn an_object_ends_where_it_says_or_not_at_all() {
        let b = b"7 0 obj<</Length 9>>stream\r\nendstream\r\nendstream endobj";
        let o = object(b, 0, End::Told).unwrap();
        assert_eq!((o.num, o.gen, &b[o.data.clone().unwrap()]), (7, 0, &b"endstream"[..]));
        let b = b"7 0 obj<</Length 8 0 R>>stream\nendstream!\nendstream\nendobj\n";
        assert!(object(b, 0, End::Told).is_err());
        assert_eq!(&b[object(b, 0, End::Before(b.len())).unwrap().data.unwrap()], b"endstream!");
        assert!(object(b"7 0 obj<<>>\n8 0 obj", 0, End::Told).is_err(), "no endobj");
    }

    #[test]
    fn png_rows_come_back() {
        // None, left, up, average, Paeth over the same rows
        let rows = [[1u8, 2, 3], [4, 6, 8], [5, 7, 9], [9, 9, 9], [10, 12, 14]];
        let mut packed = vec![0, 1, 2, 3];
        packed.extend([1, 4, 2, 2]);
        packed.extend([2, 1, 1, 1]);
        packed.extend([3, 9 - 2, 9 - 8, 9 - 9]);
        packed.extend([4, 1, 12 - 10, 14 - 12]);
        assert_eq!(unfilter(&packed, 3, 1), rows.concat());
    }

    #[test]
    fn an_objects_references_and_length_are_put_right() {
        let b = b"7 0 obj<</P 4 0 R/L[4 0 R 5 0 R]/Length 9 0 R>>stream\nab\nendstream\nendobj\n";
        let o = object(b, 0, End::Before(b.len())).unwrap();
        let mut s = Sink { w: Vec::new(), at: 100, rows: vec![] };
        s.object(b, &o, 2, &|n| Some(u32::from(n == 4))).unwrap();
        let n = object(&s.w, 0, End::Told).unwrap();
        assert_eq!((n.num, n.gen, s.rows[0]), (7, 2, (7, Some(Place::At(100, 2)))));
        let mut refs = Vec::new();
        n.val.refs(&mut |n, g, _| refs.push((n, g)));
        assert_eq!(refs, [(4, 1), (4, 1), (5, 0)]);
    }

    /// A small file, page 3's metadata (object 4) as given; protected if `seal`
    fn small(metadata: &str, seal: bool) -> Vec<u8> {
        let mut s = Sink { w: b"%PDF-1.7\n".to_vec(), at: 9, rows: vec![] };
        let objs = [
            "1 0 obj <</Type/Catalog/Pages 2 0 R>> endobj".to_string(),
            "2 0 obj <</Type/Pages/Kids[3 0 R]/Count 1>> endobj".into(),
            "3 0 obj <</Type/Page/Parent 2 0 R/Metadata 4 0 R>> endobj".into(),
            format!("4 0 obj <</Type/Metadata/Subtype/XML/Length {}>> stream\n{metadata}\nendstream endobj", metadata.len()),
            "5 0 obj <</Filter/Standard/V 5/CF<</StdCF<</CFM/AESV3>>>>/StmF/StdCF/StrF/StdCF>> endobj".into(),
        ];
        for o in &objs {
            s.object(o.as_bytes(), &object(o.as_bytes(), 0, End::Told).unwrap(), 0, &|_| None).unwrap();
        }
        s.finish(if seal { b" /Root 1 0 R /Encrypt 5 0 R" } else { b" /Root 1 0 R" }, 6, false, true).unwrap();
        s.w
    }

    /// As pdfium appends to it: page 3 with a new annotation, and `more`
    fn appended(base: &[u8], more: &str) -> Vec<u8> {
        let mut s = Sink { w: Vec::new(), at: base.len(), rows: vec![] };
        for o in ["3 0 obj <</Type/Page/Parent 2 0 R/Metadata 4 0 R/Annots[6 0 R]>> endobj", "6 0 obj <</Type/Annot>> endobj", more] {
            if !o.is_empty() {
                s.object(o.as_bytes(), &object(o.as_bytes(), 0, End::Told).unwrap(), 0, &|_| None).unwrap();
            }
        }
        let trailer = Xref::read(base).map_or_else(|_| b" /Root 1 0 R".to_vec(), |x| [format!(" /Prev {}", x.at).as_bytes(), &carried(base, &x.last.trailer, None, &|_| None)].concat());
        s.finish(&trailer, 7, false, false).unwrap();
        s.w
    }

    const ON: Made = Made::Appended { repaired: false };
    const OPEN: &str = "<x:xmpmeta>Secret</x:xmpmeta>";
    const SEALED: &str = "0123456789abcdef0123456789abcdef";

    fn updated(base: &[u8]) -> Vec<u8> {
        [base, &update(base, &appended(base, ""), false, false, true).unwrap().0].concat()
    }

    #[test]
    fn an_update_keeps_only_what_changed() {
        let base = small(SEALED, true);
        let theirs = appended(&base, &format!("4 0 obj <</Type/Metadata/Subtype/XML/Length {}>> stream\n{OPEN}\nendstream endobj", OPEN.len()));
        assert!(matches!(check(&[&base[..], &theirs].concat(), &base, ON), Err(Fault::Protection(_))), "open metadata is caught");
        // (nor does a second try, keeping all that pdfium wrote, keep that)
        for all in [false, true] {
            let out = [base.clone(), update(&base, &theirs, false, all, true).unwrap().0].concat();
            assert_eq!(check(&out, &base, ON), Ok(()));
            assert!(!is_xmp(&out));
            let x = Xref::read(&out).unwrap();
            assert_eq!(x.last.rows.iter().map(|r| r.0).collect::<Vec<_>>(), [3, 6]);
            // Cut short, or a byte astray, it isn't a file any more
            for bad in [&out[..out.len() - 20], &out[..base.len() + 30], &[&out[..base.len()], b" ", &out[base.len()..]].concat()] {
                assert!(check(bad, &base, ON).is_err());
            }
        }
    }

    #[test]
    fn metadata_left_open_before_is_no_reason_to_refuse() {
        let base = small(OPEN, true);
        let out = updated(&base);
        assert_eq!(check(&out, &base, ON), Ok(()));
        // What an earlier Folio left open: the encrypted copy it had counts again
        let base = small(SEALED, true);
        let spoiled = [&base[..], &appended(&base, &format!("4 0 obj <</Type/Metadata/Subtype/XML/Length {}>> stream\n{OPEN}\nendstream endobj", OPEN.len()))].concat();
        let theirs = format!("4 0 obj <</Type/Metadata/Subtype/XML/Length {}>> stream\n{OPEN}\nendstream endobj", OPEN.len());
        let out = [&spoiled[..], &update(&spoiled, &appended(&spoiled, &theirs), false, false, true).unwrap().0].concat();
        assert_eq!(check(&out, &spoiled, ON), Ok(()));
        assert_eq!(Xref::read(&out).unwrap().place(4), Xref::read(&base).unwrap().place(4));
        // Written whole it may be as open as it was, and no more
        assert_eq!(check(&small(OPEN, true), &small(OPEN, true), Made::Whole), Ok(()));
        assert!(matches!(check(&small(OPEN, true), &small(SEALED, true), Made::Whole), Err(Fault::Protection(_))));
        assert_eq!(check(&small(SEALED, true), b"", Made::Whole), Ok(()));
        assert_eq!(check(&small(OPEN, false), b"", Made::Whole), Ok(()));
    }

    #[test]
    fn a_guessed_length_proves_nothing() {
        let aes = Seal { own_keys: false, aes: true, metadata: true };
        // (encrypted bytes that end in what looks like a line end)
        let b = b"4 0 obj <</Type/Metadata/Length 9 0 R>>stream\n0123456789abcdef0123456789abcde\r\nendstream endobj 9 0 obj 32 endobj";
        let o = object(b, 0, LOOSE).unwrap();
        assert!(!o.exact && !aes.lies_open(&o, b));
        let o = object(b, 0, End::Loose(&|n| length(b, Some(rfind(b, format!("{n} 0 obj").as_bytes())?)))).unwrap();
        assert!(o.exact && !aes.lies_open(&o, b));
        assert!(b[o.data.unwrap()].ends_with(b"e\r"));
    }

    fn streamed() -> Vec<u8> {
        let mut s = Sink { w: b"%PDF-1.7\n".to_vec(), at: 9, rows: vec![] };
        for o in ["1 0 obj <</Type/Catalog/Pages 2 0 R>> endobj", "2 0 obj <</Type/Pages/Kids[3 0 R]/Count 1>> endobj", "3 0 obj <</Type/Page/Parent 2 0 R>> endobj"] {
            s.object(o.as_bytes(), &object(o.as_bytes(), 0, End::Told).unwrap(), 0, &|_| None).unwrap();
        }
        s.finish(b" /Root 1 0 R", 4, true, true).unwrap();
        s.w
    }

    fn without(b: &[u8], what: &str) -> Vec<u8> {
        let mut b = b.to_vec();
        let at = rfind(&b, what.as_bytes()).unwrap();
        b[at..at + what.len()].fill(b' ');
        b
    }

    #[test]
    fn a_cross_reference_others_stumble_over_is_left_behind() {
        let good = streamed();
        assert_eq!(check(&good, b"", Made::Whole), Ok(()));
        assert!(Xref::read(&updated(&good)).unwrap().last.trailer.get("Prev").is_some());
        for what in ["/Type /XRef", "endobj", "/Size 5"] {
            let bad = without(&good, what);
            assert!(check(&bad, b"", Made::Whole).is_err(), "{what}");
            let out = updated(&bad);
            assert!(out.starts_with(&bad), "every byte stays");
            assert_eq!(check(&out, &bad, ON), Ok(()), "{what}");
            let x = Xref::read(&out).unwrap();
            assert!(x.last.trailer.get("Prev").is_none(), "{what}");
            assert_eq!((1..=6).filter(|n| x.place(*n).is_some()).collect::<Vec<_>>(), [1, 2, 3, 6], "{what}");
        }
    }

    #[test]
    fn a_file_is_read_through_if_its_cross_reference_is_no_use() {
        let base = [&small(SEALED, false)[..], b"startxref\n9\n%%EOF\n"].concat();
        assert!(update(&base, &appended(&base, ""), false, false, true).is_ok());
        let tail = update(&base, &appended(&base, ""), true, false, true).unwrap().0;
        let out = [&base[..], &tail].concat();
        assert_eq!(check(&out, &base, Made::Appended { repaired: true }), Ok(()));
        let x = Xref::read(&out).unwrap();
        assert_eq!((1..=6).filter(|n| x.place(*n).is_some()).count(), 6);
    }

    #[test]
    fn places_outside_the_file_are_nothing() {
        for at in [0, 5, 1 << 20, usize::MAX - 1, usize::MAX] {
            assert!(object(b"1 0 obj 5", at, LOOSE).is_ok_and(|o| o.num == 1) == (at == 0));
            assert!(starts(b"", at, 1).is_none());
            assert!(section(b"xref", at, &mut 9).is_err());
        }
        // In use, but past the end: as nothing, whether or not the file is encrypted
        for seal in [true, false] {
            let good = small(SEALED, seal);
            let x = Xref::read(&good).unwrap();
            let Some(Place::At(at, _)) = x.place(4) else { panic!() };
            let row = rfind(&good, format!("{at:010}").as_bytes()).unwrap();
            let mut stray = good.clone();
            stray[row..row + 10].copy_from_slice(b"0400001444");
            let out = updated(&stray);
            assert_eq!(check(&out, &stray, ON), Ok(()));
        }
    }

    #[test]
    fn what_a_file_says_sizes_nothing() {
        let base = |dict: &str, data: &[u8]| [format!("%PDF-1.5\n1 0 obj<</Type/Catalog>>endobj\n9 0 obj<</Type/XRef/Root 1 0 R {dict}/Length {}>>stream\n", data.len()).as_bytes(), data, b"\nendstream endobj\nstartxref\n40\n%%EOF"].concat();
        assert!(Xref::read(&base("/Size 2/W[1 1 1]", b"\0\0\0\x01\x09\0")).is_ok());
        for bad in ["/Size 5/W[0 0 0]/Index[0 4000000000]", "/Size 5/W[0 0 0]", "/Size 5/W[0 1 0]/Index[0 4000000]", "/Size 5/W[1 1 1]/Index[18446744073709551615 2]", "/Size 5/W[8 8 8]/Index[4194304 2]", "/Size 4194305/W[1 1 1]/Prev 40"] {
            assert!(Xref::read(&base(bad, b"")).is_err(), "{bad}");
        }
        assert!(Lex::new("0 ".repeat(5_000_000).as_bytes(), 0).value(0).is_ok());
        assert!(Lex::new(["[".into(), "0 ".repeat(5_000_000), "]".into()].concat().as_bytes(), 0).value(0).is_err());
        // What unpacks to more than it may
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        z.write_all(&[0; 5000]).unwrap();
        let z = z.finish().unwrap();
        let d = parse("<</Filter/FlateDecode>>");
        assert!(unpack(&d, &z, 4999).is_err());
        assert_eq!(unpack(&d, &z, 5000).unwrap().len(), 5000);
        // Text that only looks like objects, each to be read to the end
        let t = std::time::Instant::now();
        through("1 0 obj (\n".repeat(150_000).as_bytes(), false, &mut |_| {});
        assert!(t.elapsed().as_secs() < 20);
    }

    #[test]
    fn packed_objects_are_found_by_reading_through() {
        let data = "7 0 8 13 <</Old true>><</Title(A) /X[1 0 R]>>";
        let stream = |data: &str| format!("3 0 obj\n<</Type/ObjStm/N 2/First 9/Length {}>>stream\n{data}\nendstream endobj ", data.len());
        let b = format!("%PDF-1.5 junk obj {}5 0 obj 1 endobj 7 1 obj 2 endobj", stream(data));
        let (map, shut) = through(b.as_bytes(), false, &mut |_| {});
        assert!(!shut && through(b.as_bytes(), true, &mut |_| {}).1);
        assert_eq!(map.get(&8), Some(&Place::Packed(3, 1)));
        assert!(matches!(map.get(&7), Some(Place::At(_, 1))), "the last counts");
        let place = |n: u32| map.get(&n).copied();
        assert_eq!(&*fetch(b.as_bytes(), 8, &place, &Cell::new(1000)).unwrap().0, b"8 0 obj\n<</Title(A) /X[1 0 R]>>\nendobj\n");
        assert!(fetch(b.as_bytes(), 9, &place, &Cell::new(1000)).is_none());
        // Its object stream replaced, what was in it is gone
        let b = format!("{b} {}", stream("7 0 6 13 <</Old true>><</Title(B)>>        "));
        let (map, _) = through(b.as_bytes(), false, &mut |_| {});
        assert_eq!((map.get(&8), map.get(&6)), (None, Some(&Place::Packed(3, 1))));
    }
}

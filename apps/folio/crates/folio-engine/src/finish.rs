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
//! A file written whole ([`whole`]) gets the original's metadata back, byte for byte: the key and
//! the object's number are the same, so it's still encrypted as it should be. So does its `/Info`
//! (title, author…), which pdfium leaves out of a file it had to repair.
//!
//! [`check`] then reads the result by its structure alone, knowing nothing of how it was made.

use std::collections::{BTreeSet, HashMap};
use std::io::{Read, Write};
use std::ops::Range;

/// How far values nest before a file is taken for nonsense
const DEPTH: u32 = 200;
/// Cross-reference sections a file may have
const SECTIONS: usize = 20_000;
/// Rows a cross-reference stream may unpack to
const MAX_ROWS: u64 = 256 << 20;

/// Why a file couldn't be finished, or isn't right
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    /// An update can't put it right, but the whole file written anew may
    Update(String),
    /// Not without giving up some of its protection
    Protection(String),
    /// What's written isn't a correct file
    Broken(String),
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
    /// A string, a real number, true, null…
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
}

impl Lex<'_> {
    fn new(b: &[u8], at: usize) -> Lex<'_> {
        Lex { b, at }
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
            return Err(format!("values nested too deep at {}", self.at));
        }
        self.skip();
        let s = self.at;
        let val = match self.peek().ok_or("the file ends inside an object")? {
            b'/' => Val::Name(self.name()),
            b'(' => {
                self.string()?;
                Val::Other
            }
            b'<' if self.b.get(s + 1) == Some(&b'<') => {
                self.at += 2;
                let mut d = Vec::new();
                loop {
                    self.skip();
                    match self.peek() {
                        Some(b'/') => {
                            let k = self.name();
                            d.push((k, self.value(depth + 1)?));
                        }
                        Some(b'>') if self.b.get(self.at + 1) == Some(&b'>') => {
                            self.at += 2;
                            break;
                        }
                        _ => return Err(format!("a broken dictionary at {}", self.at)),
                    }
                }
                Val::Dict(d)
            }
            b'<' => {
                let n = self.b[s..].iter().position(|c| *c == b'>').ok_or("a string without an end")?;
                self.at += n + 1;
                Val::Other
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
                    a.push(self.value(depth + 1)?);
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
                    std::str::from_utf8(w).ok().and_then(|w| w.parse().ok()).map_or(Val::Other, Val::Int)
                }
            },
            _ => return Err(format!("no value at {s}")),
        };
        Ok(Node { val, at: s..self.at })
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
        Err("a string without an end".into())
    }
}

/// Where a stream's data ends, when its `/Length` doesn't say
#[derive(Clone, Copy)]
enum End {
    /// It has to say
    Told,
    /// At the last `endstream` before here
    Before(usize),
    /// At the first `endstream`
    First,
}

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
    /// Just past `endobj`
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
    let mut l = Lex::new(b, at);
    l.skip();
    let at = l.at;
    let bad = || format!("no object at {at}");
    let num = l.uint().and_then(|n| u32::try_from(n).ok()).ok_or_else(bad)?;
    let gen = l.uint().and_then(|n| u32::try_from(n).ok()).ok_or_else(bad)?;
    // (`obj` may touch what follows, as in `obj<<`)
    l.expect("obj")?;
    let val = l.value(0)?;
    let mut data = None;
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
        let told = val.int("Length").and_then(|n| usize::try_from(n).ok()).and_then(|n| s.checked_add(n)).filter(|e| *e <= b.len() && Lex::new(b, *e).is("endstream"));
        let e = match (told, end) {
            (Some(e), _) => e,
            (None, End::Told) => return Err(format!("object {num}'s stream isn't as long as it says")),
            (None, End::Before(z)) => s + trim_line(b.get(s..z).and_then(|d| rfind(d, b"endstream").map(|n| &d[..n])).ok_or_else(|| format!("object {num}'s stream has no end"))?).len(),
            (None, End::First) => s + trim_line(find(&b[s..], b"endstream").map(|n| &b[s..s + n]).ok_or_else(|| format!("object {num}'s stream has no end"))?).len(),
        };
        data = Some(s..e);
        l.at = e;
        l.expect("endstream")?;
    }
    l.expect("endobj").map_err(|_| format!("object {num} has no endobj"))?;
    Ok(Object { num, gen, at, val, data, end: l.at })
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
    /// In an object stream
    Packed,
}

/// One cross-reference section
struct Section {
    /// Each number it lists: None if it's free
    rows: Vec<(u32, Option<Place>)>,
    /// Its trailer (for a stream, the stream's dictionary)
    trailer: Node,
    /// It's a stream, not a table
    stream: bool,
}

fn section(b: &[u8], at: usize, strict: bool) -> Res<Section> {
    let mut l = Lex::new(b, at);
    let mut rows = Vec::new();
    if l.is("xref") {
        while !l.is("trailer") {
            let bad = || format!("a broken cross-reference table at {at}");
            let first = l.uint().ok_or_else(bad)?;
            let count = l.uint().ok_or_else(bad)?;
            for i in 0..count {
                let (offset, gen) = (l.uint().ok_or_else(bad)?, l.uint().ok_or_else(bad)?);
                let num = u32::try_from(first + i).map_err(|_| bad())?;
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
        return Ok(Section { rows, trailer, stream: false });
    }
    let ob = if strict {
        let ob = object(b, at, End::Told)?;
        if !ob.val.named("Type", "XRef") {
            return Err(format!("the cross-reference stream at {at} doesn't say it's one"));
        }
        ob
    } else {
        unended(b, at)?
    };
    let data = ob.data.clone().ok_or_else(|| format!("no cross-reference at {at}"))?;
    let bad = |what: &str| format!("the cross-reference stream at {at} has {what}");
    let ints = |v: &Node| match &v.val {
        Val::Array(a) => a.iter().map(|n| if let Val::Int(i) = n.val { usize::try_from(i).ok() } else { None }).collect::<Option<Vec<usize>>>(),
        _ => None,
    };
    let w = ob.val.get("W").and_then(ints).filter(|w| w.len() == 3 && w.iter().all(|n| *n <= 8)).ok_or_else(|| bad("no widths"))?;
    let size = ob.val.int("Size").and_then(|n| usize::try_from(n).ok()).ok_or_else(|| bad("no size"))?;
    let index = match ob.val.get("Index") {
        Some(v) => ints(v).filter(|v| v.len() % 2 == 0).ok_or_else(|| bad("a broken index"))?,
        None => vec![0, size],
    };
    let data = unpack(&ob.val, &b[data]).map_err(|e| bad(&e))?;
    let mut at = 0;
    for run in index.chunks(2) {
        for i in 0..run[1] {
            let mut field = |n: usize| -> Res<u64> {
                let f = data.get(at..at + n).ok_or_else(|| bad("rows missing"))?;
                at += n;
                Ok(f.iter().fold(0, |v, c| v << 8 | u64::from(*c)))
            };
            let (kind, a, g) = (field(w[0])?, field(w[1])?, field(w[2])?);
            let place = match if w[0] == 0 { 1 } else { kind } {
                1 => Some(Place::At(a as usize, u32::try_from(g).map_err(|_| bad("a broken row"))?)),
                2 => Some(Place::Packed),
                _ => None,
            };
            rows.push((u32::try_from(run[0] + i).map_err(|_| bad("a broken index"))?, place));
        }
    }
    Ok(Section { rows, trailer: ob.val, stream: true })
}

/// pdfium's cross-reference stream: an object without its `endobj`
fn unended(b: &[u8], at: usize) -> Res<Object> {
    let mut l = Lex::new(b, at);
    let (num, gen) = l.uint().zip(l.uint()).ok_or_else(|| format!("no cross-reference at {at}"))?;
    l.expect("obj")?;
    let val = l.value(0)?;
    l.expect("stream")?;
    let s = l.at + usize::from(l.peek() == Some(b'\r')) + 1;
    let e = val.int("Length").and_then(|n| usize::try_from(n).ok()).map(|n| s + n).filter(|e| *e <= b.len()).ok_or("a cross-reference stream without a length")?;
    Ok(Object { num: num as u32, gen: gen as u32, at, val, data: Some(s..e), end: e })
}

/// A cross-reference stream's rows: plain, or deflated, with a PNG predictor or none
fn unpack(dict: &Node, data: &[u8]) -> Res<Vec<u8>> {
    let one = |key: &str| match dict.get(key) {
        Some(Node { val: Val::Array(a), .. }) if a.len() <= 1 => Ok(a.first()),
        Some(Node { val: Val::Array(_), .. }) => Err("more than one filter".to_string()),
        v => Ok(v),
    };
    let Some(filter) = one("Filter")? else { return Ok(data.to_vec()) };
    if !filter.is_name("FlateDecode") {
        return Err("a filter Folio doesn't know".into());
    }
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(data).take(MAX_ROWS).read_to_end(&mut out).map_err(|_| "rows that don't unpack")?;
    let Some(p) = one("DecodeParms")? else { return Ok(out) };
    let int = |key, or| p.int(key).unwrap_or(or);
    match int("Predictor", 1) {
        1 => Ok(out),
        10..=15 => {
            let bits = int("Colors", 1).checked_mul(int("BitsPerComponent", 8)).filter(|b| (1..=1024).contains(b)).ok_or("a broken predictor")? as usize;
            let cols = usize::try_from(int("Columns", 1)).ok().filter(|c| (1..=1 << 20).contains(c)).ok_or("a broken predictor")?;
            Ok(unfilter(&out, (bits * cols).div_ceil(8), bits.div_ceil(8)))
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

/// A file's whole cross-reference, from its last section back to its first
pub(crate) struct Xref {
    /// Where the last section is
    at: usize,
    last: Section,
    map: HashMap<u32, Option<Place>>,
    size: u32,
}

/// Where the file says its last cross-reference is
fn startxref(b: &[u8]) -> Res<usize> {
    let tail = b.len().saturating_sub(2048);
    let at = rfind(&b[tail..], b"startxref").ok_or("no startxref")? + tail;
    let mut l = Lex::new(b, at + 9);
    let to = l.uint().ok_or("startxref says nothing")? as usize;
    if to == 0 || to >= at {
        return Err(format!("startxref says {to}, which isn't in the file"));
    }
    Ok(to)
}

impl Xref {
    /// Every section well formed, or why not
    pub(crate) fn read(b: &[u8]) -> Res<Xref> {
        let at = startxref(b)?;
        let mut map = HashMap::new();
        let mut seen = BTreeSet::new();
        let mut last = None;
        let mut size = 0;
        let mut next = Some(at);
        while let Some(at) = next {
            if !seen.insert(at) || seen.len() > SECTIONS {
                return Err("its cross-reference goes in a circle".into());
            }
            let s = section(b, at, true)?;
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
                for (n, p) in section(b, x, true)?.rows {
                    map.entry(n).or_insert(p);
                }
            }
            for (n, _) in s.rows.iter().filter(|(_, p)| p.is_none()) {
                map.entry(*n).or_insert(None);
            }
            size = size.max(s.trailer.int("Size").and_then(|n| u32::try_from(n).ok()).ok_or_else(|| format!("the section at {at} has no /Size"))?);
            next = prev;
            last.get_or_insert(s);
        }
        let last = last.ok_or("no cross-reference")?;
        if !matches!(last.trailer.get("Root"), Some(Node { val: Val::Ref(..), .. })) {
            return Err("its trailer has no /Root".into());
        }
        Ok(Xref { at, last, map, size })
    }

    fn place(&self, num: u32) -> Option<Place> {
        self.map.get(&num).copied().flatten()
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
    fn of(dict: &Node, b: &[u8]) -> Res<Seal> {
        let v = dict.int("V").unwrap_or(0);
        let open = dict.get("EncryptMetadata").is_some_and(|m| &b[m.at.clone()] == b"false") || dict.get("StmF").is_none_or(|f| f.is_name("Identity"));
        let aes = v >= 4 && dict.get("CF").is_some_and(|cf| matches!(&cf.val, Val::Dict(d) if d.iter().any(|(_, f)| f.named("CFM", "AESV2") || f.named("CFM", "AESV3"))));
        match v {
            1..=5 => Ok(Seal { own_keys: v < 5, aes, metadata: v < 4 || !open }),
            _ => Err("an encryption Folio doesn't know".into()),
        }
    }

    /// From the encryption dictionary the trailer names, `at` finding an object
    fn read(b: &[u8], trailer: &Node, at: impl Fn(u32) -> Option<usize>) -> Res<Option<Seal>> {
        match trailer.get("Encrypt") {
            None => Ok(None),
            Some(Node { val: Val::Ref(n, _), .. }) => {
                let at = at(*n).ok_or("its encryption dictionary is missing")?;
                Seal::of(&object(b, at, End::Told)?.val, b).map(Some)
            }
            Some(d) => Seal::of(d, b).map(Some),
        }
    }

    /// Whether metadata meant to be encrypted lies open. `data` is as stored.
    fn lies_open(self, ob: &Object, b: &[u8]) -> bool {
        let Some(data) = ob.data.as_ref().map(|d| &b[d.clone()]).filter(|_| self.metadata && !ob.val.filtered("Crypt")) else { return false };
        // (AES: a 16-byte start value, then whole blocks)
        (self.aes && (data.len() < 32 || data.len() % 16 != 0)) || is_xmp(data) || inflates(data)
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
    std::io::copy(&mut flate2::read::ZlibDecoder::new(b), &mut std::io::sink()).is_ok_and(|n| n > 0)
}

// --- writing ----------------------------------------------------------------------------------------

/// A PDF being written from the pieces of others, and where each object went
struct Sink<W: Write> {
    w: W,
    at: usize,
    rows: Vec<(u32, u32, usize)>,
}

impl<W: Write> Sink<W> {
    fn put(&mut self, b: &[u8]) -> std::io::Result<()> {
        self.at += b.len();
        self.w.write_all(b)
    }

    /// `ob` from `b`, under generation `gen`, with the generations its references should have
    /// (`gen_of`: None for as it is) and its length told
    fn object(&mut self, b: &[u8], ob: &Object, gen: u32, gen_of: impl Fn(u32) -> Option<u32>) -> std::io::Result<()> {
        let mut fix: Vec<(Range<usize>, String)> = Vec::new();
        ob.val.refs(&mut |n, g, at| {
            if let Some(want) = gen_of(n).filter(|w| *w != g) {
                fix.push((at.clone(), format!("{n} {want} R")));
            }
        });
        if let Some(d) = ob.data.as_ref().filter(|_| !ob.told()) {
            match ob.val.get("Length") {
                Some(l) => {
                    fix.retain(|(at, _)| *at != l.at);
                    fix.push((l.at.clone(), d.len().to_string()));
                }
                None => fix.push((ob.val.at.end - 2..ob.val.at.end - 2, format!("/Length {}", d.len()))),
            }
        }
        if unnamed(ob, b) {
            fix.push((ob.val.at.end - 2..ob.val.at.end - 2, "/Filter /FlateDecode".into()));
        }
        fix.sort_by_key(|(at, _)| at.start);
        self.rows.push((ob.num, gen, self.at));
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

    /// The cross-reference of everything put: a stream (object `size` itself) or a table
    fn finish(&mut self, trailer: &[u8], size: u32, stream: bool, all: bool) -> std::io::Result<()> {
        let at = self.at;
        self.rows.sort_unstable();
        let mut data = Vec::new();
        if stream {
            self.rows.push((size, 0, at));
            let wide = (usize::BITS - at.leading_zeros()).div_ceil(8).max(4) as usize;
            for (_, gen, at) in &self.rows {
                data.push(1);
                data.extend_from_slice(&at.to_be_bytes()[std::mem::size_of::<usize>() - wide..]);
                data.extend_from_slice(&(*gen as u16).to_be_bytes());
            }
            let index: String = runs(&self.rows).iter().map(|r| format!("{} {} ", r[0].0, r.len())).collect();
            self.put(format!("{size} 0 obj\n<< /Type /XRef /W [1 {wide} 2] /Index [{}] /Length {} /Size {}", index.trim_end(), data.len(), size + 1).as_bytes())?;
        } else {
            let mut table = String::from("xref\n");
            let row = |(_, gen, at): &(u32, u32, usize)| format!("{at:010} {gen:05} n \n");
            if all {
                // One run from 0, as a file never updated has; the numbers not used are free
                table += &format!("0 {size}\n");
                let mut rows = self.rows.iter().peekable();
                for n in 0..size {
                    table += &rows.next_if(|r| r.0 == n).map_or_else(|| "0000000000 65535 f \n".into(), row);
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
fn runs(rows: &[(u32, u32, usize)]) -> Vec<&[(u32, u32, usize)]> {
    rows.chunk_by(|a, b| b.0 == a.0 + 1).collect()
}

/// What a trailer says of the document, not of the section it's in (nor the key `but`)
fn carried(b: &[u8], trailer: &Node, but: Option<&str>) -> Vec<u8> {
    // (The last ones are an object stream's: pdfium takes them for a damaged file's trailer)
    const OF_THE_SECTION: [&str; 16] = ["N", "First", "Extends", "Size", "Prev", "XRefStm", "Type", "W", "Index", "Length", "Filter", "DecodeParms", "DL", "F", "FFilter", "FDecodeParms"];
    let Val::Dict(d) = &trailer.val else { return Vec::new() };
    let mut out = Vec::new();
    for (k, v) in d.iter().filter(|(k, _)| !OF_THE_SECTION.iter().copied().chain(but).any(|s| s.as_bytes() == k.as_slice())) {
        out.extend_from_slice(b" /");
        for c in k {
            if regular(*c) && *c != b'#' && c.is_ascii_graphic() {
                out.push(*c);
            } else {
                out.extend_from_slice(format!("#{c:02X}").as_bytes());
            }
        }
        out.push(b' ');
        out.extend_from_slice(&b[v.at.clone()]);
    }
    out
}

/// The objects pdfium wrote from `from` on, in the order they lie
fn written(out: &[u8], from: usize) -> Res<(Section, Vec<Object>)> {
    let x = startxref(out)?;
    let s = section(out, x, false)?;
    let mut at: Vec<(usize, u32)> = s.rows.iter().filter_map(|(n, p)| if let Some(Place::At(a, _)) = p { Some((*a, *n)) } else { None }).filter(|(a, _)| *a >= from && *a < x).collect();
    at.sort_unstable();
    let mut objs = Vec::with_capacity(at.len());
    for (i, (a, n)) in at.iter().enumerate() {
        let next = at.get(i + 1).map_or(x, |n| n.0);
        let ob = object(out, *a, End::Before(next))?;
        if ob.num != *n || ob.end > next || out[ob.end..next].iter().any(|c| !white(*c)) {
            return Err(format!("object {n} isn't written as its place says"));
        }
        objs.push(ob);
    }
    if objs.is_empty() {
        return Err("nothing was written".into());
    }
    Ok((s, objs))
}

/// The file from its header on: what places in it count from
pub(crate) fn from_header(b: &[u8]) -> &[u8] {
    &b[find(&b[..b.len().min(1024)], b"%PDF-").unwrap_or(0)..]
}

/// The update that should follow `base` (the original, from its header on) in place of the one
/// pdfium wrote after it in `out`
pub(crate) fn update(base: &[u8], out: &[u8]) -> Result<Vec<u8>, Fault> {
    let again = |e: String| Fault::Update(e);
    if out.len() <= base.len() || !out.starts_with(base) {
        return Err(again("what was written doesn't start with the original".into()));
    }
    let old = Xref::read(base).map_err(|e| again(format!("the original isn't sound: {e}")))?;
    let (_, objs) = written(out, base.len()).map_err(again)?;
    let find_old = |n| match old.place(n) {
        Some(Place::At(at, _)) => Some(at),
        _ => None,
    };
    let seal = Seal::read(base, &old.last.trailer, find_old).map_err(again)?;
    // What an earlier Folio left open is only gone from a file written anew
    if let Some(s) = seal.filter(|s| s.metadata) {
        for at in old.map.values().filter_map(|p| if let Some(Place::At(at, _)) = p { Some(*at) } else { None }) {
            if let Some(o) = object(base, at, End::First).ok().filter(|o| o.is_metadata() && s.lies_open(o, base)) {
                return Err(again(format!("its metadata (object {}) isn't encrypted, as it should be", o.num)));
            }
        }
    }
    // Folio's work: what's new, and what leads to it
    let is_new = |n: u32| old.place(n).is_none();
    let new: BTreeSet<u32> = objs.iter().map(|o| o.num).filter(|n| is_new(*n)).collect();
    let page = |o: &Object| o.data.is_none() && (o.val.named("Type", "Page") || (o.val.get("Type").is_none() && o.val.get("Parent").is_some() && (o.val.get("Annots").is_some() || o.val.get("MediaBox").is_some())));
    let mut keep: BTreeSet<u32> = new.clone();
    for o in objs.iter().filter(|o| !new.contains(&o.num)) {
        let mut leads = false;
        o.val.refs(&mut |n, _, _| leads |= new.contains(&n));
        if page(o) {
            leads = true;
            if let Some(Node { val: Val::Ref(n, _), .. }) = o.val.get("Annots") {
                keep.insert(*n);
            }
        }
        if leads {
            keep.insert(o.num);
        }
    }
    let gen_of = |n: u32| match old.place(n) {
        Some(Place::At(_, g)) => Some(g),
        // (What's packed has generation 0, and so has what's new)
        Some(Place::Packed) => Some(0),
        None => new.contains(&n).then_some(0),
    };
    let mut sink = Sink { w: Vec::new(), at: base.len(), rows: Vec::new() };
    let io = |e: std::io::Error| Fault::Broken(e.to_string());
    if !base.ends_with(b"\n") && !base.ends_with(b"\r") {
        sink.put(b"\n").map_err(io)?;
    }
    for o in &objs {
        if !keep.contains(&o.num) {
            // Left as it lies in the original, but for metadata an earlier Folio spoiled
            let was = find_old(o.num).filter(|_| seal.is_none() && o.is_metadata()).and_then(|at| object(base, at, End::First).ok());
            if let Some(was) = was.filter(|w| unnamed(w, base)) {
                sink.object(base, &was, was.gen, gen_of).map_err(io)?;
            }
            continue;
        }
        let gen = gen_of(o.num).unwrap_or(0);
        if o.is_metadata() || (gen != 0 && seal.is_some_and(|s| s.own_keys)) {
            // (pdfium encrypts everything as generation 0)
            return Err(again(format!("object {} can't be updated in place", o.num)));
        }
        sink.object(out, o, gen, gen_of).map_err(io)?;
    }
    let size = objs.iter().map(|o| o.num + 1).max().unwrap_or(0).max(old.size);
    let trailer = [format!(" /Prev {}", old.at).into_bytes(), carried(base, &old.last.trailer, None)].concat();
    sink.finish(&trailer, size, old.last.stream, false).map_err(io)?;
    Ok(sink.w)
}

/// The file pdfium wrote whole in `out`, from a damaged `src`, as it should be, into `to`
pub(crate) fn whole(src: &[u8], out: &[u8], to: impl Write) -> Result<(), Fault> {
    let broken = Fault::Broken;
    let (s, objs) = written(out, 0).map_err(broken)?;
    let place = |n: u32| objs.iter().find(|o| o.num == n).map(|o| o.at);
    let seal = Seal::read(out, &s.trailer, place).map_err(Fault::Protection)?;
    let mut sink = Sink { w: to, at: 0, rows: Vec::new() };
    let io = |e: std::io::Error| Fault::Broken(e.to_string());
    sink.put(&out[..objs[0].at]).map_err(io)?;
    // pdfium numbers everything as generation 0
    let gen_of = |_| Some(0);
    let info = if let Some(Node { val: Val::Ref(n, _), .. }) = s.trailer.get("Info") { Some(*n).filter(|n| place(*n).is_none()) } else { None };
    let mut lost = lost_in(src, seal, &objs, info);
    for o in &objs {
        // The damaged file's own cross-reference and packed objects: written one by one now
        if o.data.is_some() && (o.val.named("Type", "XRef") || o.val.named("Type", "ObjStm")) {
            continue;
        }
        if o.is_metadata() {
            let was = lost.remove(&o.num).ok_or_else(|| {
                let why = format!("its metadata (object {}) can't be kept as it was", o.num);
                if seal.is_some() { Fault::Protection(why) } else { Fault::Broken(why) }
            })?;
            sink.object(src, &was, 0, gen_of).map_err(io)?;
            continue;
        }
        if seal.is_some() && o.val.filtered("Crypt") {
            return Err(Fault::Protection(format!("object {} is encrypted in its own way", o.num)));
        }
        sink.object(out, o, 0, gen_of).map_err(io)?;
    }
    let mut gone = None;
    if let Some(n) = info {
        if let Some(o) = lost.remove(&n) {
            sink.object(src, &o, 0, gen_of).map_err(io)?;
        } else if let Some(b) = unpacked(src, n).filter(|_| seal.is_none()) {
            sink.object(&b, &object(&b, 0, End::Told).map_err(broken)?, 0, gen_of).map_err(io)?;
        } else {
            // It pointed at nothing before, too
            log::warn!("the damaged file has no /Info (object {n})");
            gone = Some("Info");
        }
    }
    let size = sink.rows.iter().map(|r| r.0).max().unwrap_or(0) + 1;
    sink.finish(&carried(out, &s.trailer, gone), size, false, true).map_err(io)?;
    sink.w.flush().map_err(io)
}

/// Everything that looks like the start of an object ("12 0 obj"): its number and place
fn headers(b: &[u8]) -> impl Iterator<Item = (u32, usize)> + '_ {
    let mut from = 0;
    std::iter::from_fn(move || loop {
        let i = find(&b[from..], b"obj")? + from;
        from = i + 3;
        let back = |mut i: usize, f: fn(u8) -> bool| {
            while i > 0 && f(b[i - 1]) {
                i -= 1;
            }
            i
        };
        let digit = |c: u8| c.is_ascii_digit();
        let gen = back(back(i, white), digit);
        let at = back(back(gen, white), digit);
        let mut l = Lex::new(b, at);
        if let (Some(n), Some(_), true) = (l.uint().and_then(|n| u32::try_from(n).ok()), l.uint(), l.is("obj")) {
            return Some((n, at));
        }
    })
}

/// The metadata streams among `objs` and the `info` dictionary as `src` holds them: found by reading the file through,
/// since its cross-reference is no use. The last of each number counts, as it does to pdfium,
/// but one an earlier Folio spoiled only if there's no other, and never one that lies open and
/// shouldn't.
fn lost_in(src: &[u8], seal: Option<Seal>, objs: &[Object], info: Option<u32>) -> HashMap<u32, Object> {
    let mut out: HashMap<u32, Object> = HashMap::new();
    let want: BTreeSet<u32> = objs.iter().filter(|o| o.is_metadata()).map(|o| o.num).chain(info).collect();
    for (num, at) in headers(src).filter(|(n, _)| want.contains(n)) {
        if let Ok(o) = object(src, at, End::First) {
            let lost = seal.is_some_and(|s| s.lies_open(&o, src) || (o.gen != 0 && s.own_keys));
            let worse = unnamed(&o, src) && out.get(&num).is_some_and(|was| !unnamed(was, src));
            let kind = if info == Some(num) { o.data.is_none() && matches!(o.val.val, Val::Dict(_)) } else { o.is_metadata() };
            if kind && !lost && !worse {
                out.insert(num, o);
            }
        }
    }
    out
}

/// Object `num` out of the object streams of an unprotected `src`, as an object by itself (the
/// last one counts)
fn unpacked(src: &[u8], num: u32) -> Option<Vec<u8>> {
    let mut out = None;
    for (_, at) in headers(src) {
        let Some(o) = object(src, at, End::First).ok().filter(|o| o.val.named("Type", "ObjStm")) else { continue };
        let Some(data) = o.data.as_ref().and_then(|d| unpack(&o.val, &src[d.clone()]).ok()) else { continue };
        let Some(first) = o.val.int("First").and_then(|n| usize::try_from(n).ok()) else { continue };
        let mut l = Lex::new(&data, 0);
        while let Some((n, at)) = l.uint().zip(l.uint()).filter(|_| l.at <= first) {
            if n == u64::from(num) {
                if let Ok(v) = Lex::new(&data, first.saturating_add(at as usize).min(data.len())).value(0) {
                    out = Some([format!("{num} 0 obj\n").as_bytes(), &data[v.at], b"\nendobj\n"].concat());
                }
            }
        }
    }
    out
}

// --- the check --------------------------------------------------------------------------------------

/// Whether `out` is a correct file that keeps the original's protection. `base`: the original
/// (from its header on) that `out` updates; None if it was written whole.
pub(crate) fn check(out: &[u8], base: Option<&[u8]>) -> Result<(), Fault> {
    let broken = Fault::Broken;
    let x = Xref::read(out).map_err(broken)?;
    let from = base.map_or(0, <[u8]>::len);
    if let Some(base) = base {
        if !out.starts_with(base) {
            return Err(broken("the original's bytes aren't all there".into()));
        }
        let was = startxref(base).map_err(broken)?;
        if x.at < from || x.last.trailer.int("Prev") != Some(was as i64) {
            return Err(broken("the update doesn't lead to what it updates".into()));
        }
    }
    if x.map.keys().any(|n| *n >= x.size) && base.is_none() {
        return Err(broken("/Size is too small".into()));
    }
    let seal = Seal::read(out, &x.last.trailer, |n| if let Some(Place::At(at, _)) = x.place(n) { Some(at) } else { None }).map_err(Fault::Protection)?;
    let encrypt = if let Some(Node { val: Val::Ref(n, _), .. }) = x.last.trailer.get("Encrypt") { Some(*n) } else { None };
    let mut rows: Vec<(usize, u32, u32)> = Vec::with_capacity(x.last.rows.len());
    for (n, p) in &x.last.rows {
        match p {
            Some(Place::At(at, gen)) if *at >= from && *n < x.size => rows.push((*at, *n, *gen)),
            // (Object 0 is always free; freeing any other in an update would take it from the original)
            None if base.is_none() || *n == 0 => {}
            _ => return Err(broken(format!("object {n} isn't among what was written"))),
        }
    }
    rows.sort_unstable();
    let mut last = from;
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
                Some(Place::Packed) => 0,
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
            return Err(Fault::Protection(format!("the metadata in object {n} isn't encrypted")));
        }
        if unnamed(&o, out) {
            return Err(broken(format!("the metadata in object {n} doesn't say how it's packed")));
        }
        if base.is_some() && seal.is_some() && (o.is_metadata() || encrypt == Some(n)) {
            return Err(Fault::Protection(format!("object {n}, which guards the file, was written again")));
        }
    }
    if seal.is_some_and(|s| s.metadata) && is_xmp(&out[from..]) {
        return Err(Fault::Protection("some of the metadata isn't encrypted".into()));
    }
    // Then what the trailer says
    if let Some(base) = base {
        let was = section(base, startxref(base).map_err(broken)?, true).map_err(broken)?;
        for key in ["Root", "Encrypt", "ID", "Info"] {
            let of = |b: &[u8], t: &Node| t.get(key).map(|v| b[v.at.clone()].to_vec());
            if of(out, &x.last.trailer) != of(base, &was.trailer) {
                return Err(Fault::Protection(format!("the update has another /{key}")));
            }
        }
    }
    for key in ["Root", "Info"] {
        if let Some(Node { val: Val::Ref(n, _), .. }) = x.last.trailer.get(key) {
            if base.is_none() && x.place(*n).is_none() {
                return Err(broken(format!("its /{key} is missing")));
            }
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
        s.object(b, &o, 2, |n| Some(u32::from(n == 4))).unwrap();
        let n = object(&s.w, 0, End::Told).unwrap();
        assert_eq!((n.num, n.gen, s.rows[0]), (7, 2, (7, 2, 100)));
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
            s.object(o.as_bytes(), &object(o.as_bytes(), 0, End::Told).unwrap(), 0, |_| None).unwrap();
        }
        s.finish(if seal { b" /Root 1 0 R /Encrypt 5 0 R" } else { b" /Root 1 0 R" }, 6, false, true).unwrap();
        s.w
    }

    /// As pdfium appends to it: page 3 with a new annotation, and `more`
    fn appended(base: &[u8], more: &str) -> Vec<u8> {
        let mut s = Sink { w: base.to_vec(), at: base.len(), rows: vec![] };
        for o in ["3 0 obj <</Type/Page/Parent 2 0 R/Metadata 4 0 R/Annots[6 0 R]>> endobj", "6 0 obj <</Type/Annot>> endobj", more] {
            if !o.is_empty() {
                s.object(o.as_bytes(), &object(o.as_bytes(), 0, End::Told).unwrap(), 0, |_| None).unwrap();
            }
        }
        let prev = startxref(base).unwrap();
        let mut trailer = format!(" /Prev {prev}").into_bytes();
        trailer.extend(carried(base, &section(base, prev, true).unwrap().trailer, None));
        s.finish(&trailer, 7, false, false).unwrap();
        s.w
    }

    const OPEN: &str = "<x:xmpmeta>Secret</x:xmpmeta>";
    const SEALED: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn an_update_keeps_only_what_changed() {
        let base = small(SEALED, true);
        let theirs = appended(&base, &format!("4 0 obj <</Type/Metadata/Subtype/XML/Length {}>> stream\n{OPEN}\nendstream endobj", OPEN.len()));
        assert!(matches!(check(&theirs, Some(&base)), Err(Fault::Protection(_))), "open metadata is caught");
        let out = [base.clone(), update(&base, &theirs).unwrap()].concat();
        assert_eq!(check(&out, Some(&base)), Ok(()));
        assert!(!is_xmp(&out));
        let x = Xref::read(&out).unwrap();
        assert_eq!(x.last.rows.iter().map(|r| r.0).collect::<Vec<_>>(), [3, 6]);
        // Cut short, or a byte astray, it isn't a file any more
        for bad in [&out[..out.len() - 20], &out[..base.len() + 30], &[&out[..base.len()], b" ", &out[base.len()..]].concat()] {
            assert!(check(bad, Some(&base)).is_err());
        }
    }

    #[test]
    fn metadata_left_open_before_cant_stay() {
        let base = small(OPEN, true);
        assert!(matches!(update(&base, &appended(&base, "")), Err(Fault::Update(_))), "though pdfium never read it");
        assert!(matches!(check(&base, None), Err(Fault::Protection(_))));
        assert_eq!(check(&small(SEALED, true), None), Ok(()));
        // An unprotected file's is there for all to read
        let base = small(OPEN, false);
        assert!(update(&base, &appended(&base, "")).is_ok());
        assert_eq!(check(&base, None), Ok(()));
    }

    #[test]
    fn a_cross_reference_stream_is_an_object() {
        let mut s = Sink { w: b"%PDF-1.7\n".to_vec(), at: 9, rows: vec![] };
        let o = b"1 0 obj <</Type/Catalog>> endobj";
        s.object(o, &object(o, 0, End::Told).unwrap(), 0, |_| None).unwrap();
        s.finish(b" /Root 1 0 R", 2, true, true).unwrap();
        assert_eq!(check(&s.w, None), Ok(()));
        let without = |what: &str| {
            let mut b = s.w.clone();
            let at = rfind(&b, what.as_bytes()).unwrap();
            b[at..at + what.len()].fill(b' ');
            b
        };
        assert!(check(&without("/Type /XRef"), None).is_err());
        assert!(check(&without("endobj"), None).is_err());
    }

    #[test]
    fn packed_objects_are_found_by_reading_through() {
        let data = "7 0 8 13 <</Old true>><</Title(A) /X[1 0 R]>>";
        let b = format!("%PDF-1.5 junk obj 3 0 obj\n<</Type/ObjStm/N 2/First 9/Length {}>>stream\n{data}\nendstream endobj 5 0 obj 1 endobj", data.len());
        assert_eq!(headers(b.as_bytes()).map(|h| h.0).collect::<Vec<_>>(), [3, 5]);
        assert_eq!(unpacked(b.as_bytes(), 8).unwrap(), b"8 0 obj\n<</Title(A) /X[1 0 R]>>\nendobj\n");
        assert!(unpacked(b.as_bytes(), 9).is_none());
    }
}

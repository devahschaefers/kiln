//! What the editing keys do to the text: lists that go on at Enter and end on
//! an empty item, Backspace taking a marker off, Tab nesting items; word
//! movement; and undo. All on plain text, no window.

use super::parse::{Container, Doc, Kind, Line};
use std::ops::Range;
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

/// One replacement, and the selection after it
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub range: Range<usize>,
    pub text: String,
    pub select: Range<usize>,
}

impl Change {
    /// Replace `range`, leaving the caret after the new text
    pub fn new(range: Range<usize>, text: impl Into<String>) -> Change {
        let text = text.into();
        let end = range.start + text.len();
        Change { range, text, select: end..end }
    }
}

/// Several small edits, in order and apart, as one change that keeps `selection` on its text
fn combine(md: &str, edits: &[(Range<usize>, String)], selection: &Range<usize>) -> Option<Change> {
    let (first, last) = (edits.first()?, edits.last()?);
    let range = first.0.start..last.0.end;
    let mut text = String::new();
    let mut at = range.start;
    for (r, new) in edits {
        text.push_str(&md[at..r.start]);
        text.push_str(new);
        at = r.end;
    }
    let moved = |p: usize| {
        let mut shift = 0isize;
        for (r, new) in edits {
            if r.end <= p {
                shift += new.len() as isize - r.len() as isize;
            } else if r.start < p {
                // Inside what was replaced: to the end of what replaced it
                return ((r.start + new.len()) as isize + shift) as usize;
            }
        }
        (p as isize + shift) as usize
    };
    Some(Change { select: moved(selection.start)..moved(selection.end), range, text })
}

/// What the line after `line` begins with to stay in the same quotes and
/// lists; `item` starts a new item of the innermost list
fn continuation(doc: &Doc, line: &Line, item: bool) -> String {
    let mut out = String::new();
    let pad = |out: &mut String, col: usize| out.push_str(&" ".repeat(col.saturating_sub(out.len())));
    for (k, c) in line.containers.iter().enumerate() {
        match *c {
            Container::Quote => out.push_str("> "),
            Container::Item(i) => {
                let it = &doc.items[i];
                if item && k + 1 == line.containers.len() {
                    pad(&mut out, it.mark_col);
                    out.push_str(&it.next_marker());
                } else {
                    pad(&mut out, it.text_col);
                }
            }
        }
    }
    out
}

/// Take the innermost quote or list marker off a line. A blank line goes
/// between it and the list or quote above, or it would still belong there.
fn leave_container(md: &str, doc: &Doc, ix: usize, caret: usize) -> Option<Change> {
    let line = &doc.lines[ix];
    let marker = match line.containers.last()? {
        Container::Item(i) => {
            if let Some(change) = shift_items(md, doc, &[*i], true, &(caret..caret)) {
                return Some(change);
            }
            line.range.start + doc.items[*i].mark_col
        }
        Container::Quote => line.range.start + md[line.range.start..line.content].rfind('>')?,
    };
    let outer = if line.containers.len() > 1 { &md[line.range.start..marker] } else { "" };
    let above = ix.checked_sub(1).map(|p| &doc.lines[p]);
    let text = match above {
        Some(p) if !md[p.content..p.range.end].trim().is_empty() => format!("{}\n{outer}", outer.trim_end()),
        _ => outer.to_string(),
    };
    Some(Change::new(line.range.start..line.content, text))
}

/// Enter. `soft` (with Shift) breaks the line inside the item or quote.
pub fn enter(md: &str, doc: &Doc, selection: &Range<usize>, soft: bool) -> Change {
    let ix = doc.line_at(selection.start);
    let line = &doc.lines[ix];
    let plain = |prefix: String| Change::new(selection.clone(), format!("\n{prefix}"));
    if selection.start < line.content {
        return plain(String::new());
    }
    let text = &md[line.content..line.range.end];
    if selection.is_empty() && selection.start == line.range.end {
        if let Some(end) = closed_by_hand(md, doc, ix) {
            let prefix = continuation(doc, line, false);
            return Change::new(line.content..end, format!("{}\n{prefix}", text.trim()));
        }
    }
    match &line.kind {
        Kind::Fence { open: true, closed: false, .. } if selection.is_empty() && selection.start == line.range.end => {
            // Close the block too, so what's below it stays as it was
            let prefix = continuation(doc, line, false);
            let fence = &text[..text.len() - text.trim_start_matches(|c: char| text.starts_with(c)).len()];
            let mut change = plain(prefix.clone());
            change.text.push_str(&format!("\n{prefix}{fence}"));
            return change;
        }
        Kind::Fence { open: true, .. } => return plain(continuation(doc, line, false)),
        Kind::Code { .. } => {
            // As far in as this line is
            let typed = &md[line.content..selection.start];
            let indent = &typed[..typed.len() - typed.trim_start().len()];
            let mut prefix = continuation(doc, line, false);
            if !matches!(doc.lines[doc.line_at(block_start(line))].kind, Kind::Fence { .. }) {
                prefix.push_str("    ");
            }
            return plain(prefix + indent);
        }
        _ => {}
    }
    if line.containers.is_empty() {
        return plain(String::new());
    }
    let marked = line.item.is_some() || matches!(line.containers.last(), Some(Container::Quote));
    if text.trim().is_empty() {
        if !marked || line.content == line.range.start {
            return plain(String::new());
        }
        if !soft && selection.is_empty() {
            if let Some(change) = leave_container(md, doc, ix, selection.start) {
                return change;
            }
        }
    }
    plain(continuation(doc, line, !soft))
}

/// Line `ix` is a closing fence someone typed, perhaps as far in as the code
/// (too far to close it) or over the one Enter put there. Returns the end of
/// what it stands for: itself, or the fence below it too.
fn closed_by_hand(md: &str, doc: &Doc, ix: usize) -> Option<usize> {
    let line = &doc.lines[ix];
    let text = |l: &Line| md[l.content..l.range.end].trim();
    let typed = text(line);
    let bare = |s: &str| s.len() >= 3 && (s.bytes().all(|b| b == b'`') || s.bytes().all(|b| b == b'~'));
    if !bare(typed) {
        return None;
    }
    let next = doc.lines.get(ix + 1);
    match &line.kind {
        Kind::Code { .. } => {
            let first = &doc.lines[doc.line_at(block_start(line))];
            let fence = text(first).trim_end_matches(|c| !typed.starts_with(c));
            let closes = matches!(first.kind, Kind::Fence { .. }) && !fence.is_empty() && typed.starts_with(fence);
            let end = next.filter(|l| matches!(l.kind, Kind::Fence { open: false, .. })).unwrap_or(line);
            closes.then_some(end.range.end)
        }
        // What was the closing fence now opens a block that never ends
        Kind::Fence { open: false, .. } => {
            next.filter(|l| matches!(l.kind, Kind::Fence { open: true, closed: false, .. }) && bare(text(l))).map(|l| l.range.end)
        }
        _ => None,
    }
}

fn block_start(line: &Line) -> usize {
    match &line.kind {
        Kind::Code { block } | Kind::Fence { block, .. } => block.start,
        _ => line.range.start,
    }
}

/// Backspace right after a line's list or quote marker, which is drawn as a
/// bullet or a bar: it takes that off. `None`: an ordinary Backspace.
pub fn backspace(md: &str, doc: &Doc, caret: usize) -> Option<Change> {
    let ix = doc.line_at(caret);
    let line = &doc.lines[ix];
    if caret != line.content || line.content == line.range.start || line.containers.is_empty() {
        return None;
    }
    if line.item.is_some() || matches!(line.containers.last(), Some(Container::Quote)) {
        return leave_container(md, doc, ix, caret);
    }
    // A further line of an item: onto the end of the line above
    let above = doc.lines.get(ix.checked_sub(1)?)?;
    Some(Change::new(above.range.end..caret, ""))
}

/// Put a selection between two markers, or take them off when it already is.
/// Markers don't reach from one line's block to the next, so each line gets its
/// own pair, around its words: `**this **` isn't bold.
pub fn wrap(md: &str, doc: &Doc, selection: &Range<usize>, before: &str, after: &str) -> Change {
    let mut pieces: Vec<Range<usize>> = Vec::new();
    for line in &doc.lines[doc.line_at(selection.start)..=doc.line_at(selection.end)] {
        let text = &md[line.content..line.range.end];
        let hashes = if matches!(line.kind, Kind::Heading(_)) { text.len() - text.trim_start_matches([' ', '#']).len() } else { 0 };
        let (from, to) = (selection.start.max(line.content + hashes), selection.end.min(line.range.end));
        if from < to && matches!(line.kind, Kind::Text | Kind::Heading(_)) {
            let text = &md[from..to];
            let start = from + text.len() - text.trim_start().len();
            pieces.push(start..start + text.trim().len());
        }
    }
    pieces.retain(|p| !p.is_empty());
    if pieces.is_empty() {
        let end = selection.end;
        pieces.push(end..end);
    }
    let (b, a) = (before.len(), after.len());
    // The same markers already within a stretch
    let within = |r: &Range<usize>| -> Vec<Range<usize>> {
        let same = |m: &Range<usize>| r.start <= m.start && m.end <= r.end && [before, after].contains(&&md[m.clone()]);
        doc.marks.iter().map(|m| m.range.clone()).filter(same).collect()
    };
    // Each with its markers, where it has them: just outside it, or its own ends
    let marked: Vec<Option<(Range<usize>, Range<usize>)>> = pieces
        .iter()
        .map(|p| {
            let starts = [p.start.checked_sub(b).map(|s| (s, p.start)), Some((p.start, p.start + b))];
            let ends = [(p.end, p.end + a), (p.end.saturating_sub(a), p.end)];
            let ways = starts.into_iter().flatten().flat_map(|s| ends.map(|e| (s.0..e.1, s.1..e.0)));
            ways.filter(|(_, inner)| inner.start <= inner.end).find(|(outer, inner)| {
                let (Some(open), Some(close)) = (md.get(outer.start..inner.start), md.get(inner.end..outer.end)) else {
                    return false;
                };
                // A `*` of `**` is bold's, not italic's: italic's are odd ones
                let stars = md[..inner.start].bytes().rev().take_while(|b| *b == b'*').count();
                open == before && close == after && (before != "*" || stars % 2 == 1) && within(inner).is_empty()
            })
        })
        .collect();
    let take_off = marked.iter().all(Option::is_some);

    let mut out = String::new();
    let mut range: Option<Range<usize>> = None;
    let mut select = 0..0;
    for (piece, marked) in pieces.iter().zip(marked) {
        let (outer, inner, add) = match marked {
            Some((outer, inner)) if take_off => (outer, inner, false),
            Some((outer, _)) => (outer.clone(), outer, false),
            None => (piece.clone(), piece.clone(), true),
        };
        let done = range.get_or_insert(outer.start..outer.start);
        out.push_str(&md[done.end..outer.start]);
        let at = done.start + out.len() + if add { before.len() } else { 0 };
        if done.start == done.end {
            select.start = at;
        }
        if add {
            out.push_str(before);
        }
        // Bold in what's all to be bold would end it instead
        let mut from = inner.start;
        for m in if add { within(&inner) } else { Vec::new() } {
            out.push_str(&md[from..m.start]);
            from = m.end;
        }
        out.push_str(&md[from..inner.end]);
        select.end = done.start + out.len();
        if add {
            out.push_str(after);
        }
        done.end = outer.end;
    }
    Change { range: range.unwrap_or(selection.clone()), text: out, select }
}

/// What Tab does here
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tab {
    Edit(Change),
    /// In a list, with nowhere further to go
    Nothing,
    /// Not in a list or code: Tab moves the focus
    Leave,
}

pub fn tab(md: &str, doc: &Doc, selection: &Range<usize>, back: bool) -> Tab {
    let first = doc.line_at(selection.start);
    let mut last = doc.line_at(selection.end);
    if last > first && selection.end == doc.lines[last].range.start {
        last -= 1;
    }
    let lines = &doc.lines[first..=last];
    let done = |change: Option<Change>| change.map_or(Tab::Nothing, Tab::Edit);
    if lines.iter().all(|l| matches!(l.kind, Kind::Code { .. })) {
        if !back && selection.is_empty() {
            return Tab::Edit(Change::new(selection.clone(), "  "));
        }
        let edits: Vec<_> = lines
            .iter()
            .filter_map(|l| {
                let spaces = md[l.content..l.range.end].bytes().take(2).take_while(|b| *b == b' ').count();
                match back {
                    true => (spaces > 0).then(|| (l.content..l.content + spaces, String::new())),
                    false => (l.content < l.range.end).then(|| (l.content..l.content, "  ".into())),
                }
            })
            .collect();
        return done(combine(md, &edits, selection));
    }
    let mut items: Vec<usize> = Vec::new();
    for l in lines {
        let innermost = l.containers.iter().rev().find_map(|c| match c {
            Container::Item(i) => Some(*i),
            Container::Quote => None,
        });
        // One inside another already moving goes along with it
        if let Some(i) = l.item.or(innermost) {
            if !items.iter().any(|o| doc.items[*o].lines.contains(&doc.items[i].lines.start)) {
                items.push(i);
            }
        }
    }
    if items.is_empty() {
        return Tab::Leave;
    }
    done(shift_items(md, doc, &items, back, selection))
}

/// Move items (with all they hold) one level in, under the item before, or out
fn shift_items(md: &str, doc: &Doc, items: &[usize], out: bool, selection: &Range<usize>) -> Option<Change> {
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    // The last item moved, and the marker it got: the next one follows on from it
    let mut moved: Option<(usize, String)> = None;
    for &i in items {
        let item = &doc.items[i];
        let first = &doc.lines[item.lines.start];
        let Some(at) = first.containers.iter().position(|c| *c == Container::Item(i)) else { continue };
        let old_marker = &md[first.range.start + item.mark_col..(first.range.start + item.text_col).min(first.range.end)];
        // Columns it moves by, from which column, and the marker it gets
        let (from, by, marker);
        if out {
            let Some(Container::Item(p)) = at.checked_sub(1).map(|k| first.containers[k]) else { continue };
            let parent = &doc.items[p];
            if parent.lines.start == item.lines.start {
                continue; // `- - a`
            }
            from = parent.mark_col;
            by = parent.mark_col as isize - item.mark_col as isize;
            marker = match &moved {
                Some((q, m)) if *q == p => following(m),
                _ => parent.next_marker(),
            };
            moved = Some((p, marker.clone()));
        } else {
            let Some(above) = doc.lines[..item.lines.start].iter().rev().find(|l| !md[l.range.clone()].trim().is_empty()) else {
                continue;
            };
            // The item before it in the same list, unless that one just moved in itself
            let Some(Container::Item(before)) = above.containers.get(at).copied() else { continue };
            if above.containers[..at] != first.containers[..at] {
                continue;
            }
            let (host, last) = match &moved {
                Some((q, m)) if items.contains(&before) => (*q, Some(m.clone())),
                _ if items.contains(&before) => continue,
                _ => (before, None),
            };
            from = item.mark_col;
            by = doc.items[host].text_col as isize - item.mark_col as isize;
            let under = match above.containers.get(at + 1) {
                Some(Container::Item(u)) if last.is_none() => Some(doc.items[*u].next_marker()),
                _ => last.map(|m| following(&m)),
            };
            marker = match (item.number, under) {
                (Some(_), Some(m)) if m.starts_with(|c: char| c.is_ascii_digit()) => m,
                // A numbered list starts over a level in
                (Some(_), _) => format!("1{} ", item.mark),
                (None, _) => old_marker.to_string(),
            };
            moved = Some((host, marker.clone()));
        }
        let start = first.range.start;
        let was = start + from..(start + item.text_col).min(first.range.end);
        if out && !md[was.start..start + item.mark_col].bytes().all(|b| b == b' ') {
            continue;
        }
        let indent = " ".repeat(by.max(0) as usize);
        edits.push((was, format!("{indent}{marker}")));
        // Its other lines follow its text
        let shift = by + marker.len() as isize - (item.text_col - item.mark_col) as isize;
        for l in &doc.lines[item.lines.start + 1..item.lines.end] {
            let at = l.range.start + from;
            let room = md.get(at..l.range.end).map_or(0, |s| s.bytes().take_while(|b| *b == b' ').count());
            // (A line that relies on the paragraph above has no indent to move)
            if room == 0 || room == l.range.end - at {
                continue;
            }
            match shift {
                1.. => edits.push((at..at, " ".repeat(shift as usize))),
                _ => edits.push((at..at + room.min(-shift as usize), String::new())),
            }
        }
    }
    edits.retain(|(r, new)| !(r.is_empty() && new.is_empty()));
    combine(md, &edits, selection)
}

/// The marker after `marker` in its list
fn following(marker: &str) -> String {
    let digits = marker.bytes().take_while(u8::is_ascii_digit).count();
    match marker[..digits].parse::<u64>() {
        Ok(n) => format!("{}{}", n + 1, &marker[digits..]),
        Err(_) => marker.to_string(),
    }
}

// ---------- moving ----------

/// The previous or next place a caret can be, by whole characters as seen
pub fn step(md: &str, at: usize, forward: bool) -> usize {
    let mut cursor = GraphemeCursor::new(at, md.len(), true);
    let next = if forward { cursor.next_boundary(md, 0) } else { cursor.prev_boundary(md, 0) };
    next.ok().flatten().unwrap_or(if forward { md.len() } else { 0 })
}

/// `at`, or the nearest place before it a caret can be
pub fn settle(md: &str, at: usize) -> usize {
    let mut at = at.min(md.len());
    while !md.is_char_boundary(at) {
        at -= 1;
    }
    match GraphemeCursor::new(at, md.len(), true).is_boundary(md, 0) {
        Ok(false) => step(md, at, false),
        _ => at,
    }
}

/// How far either way the word functions look
const REACH: usize = 4000;

fn is_word(piece: &str) -> bool {
    piece.chars().any(|c| c.is_alphanumeric() || (!c.is_ascii() && !c.is_whitespace()))
}

/// The start of the word before, or the end of the word after
pub fn step_word(md: &str, at: usize, forward: bool) -> usize {
    if forward {
        let end = settle(md, at + REACH);
        let found = md[at..end].split_word_bound_indices().find(|(_, w)| is_word(w));
        found.map_or(end, |(i, w)| at + i + w.len())
    } else {
        let start = settle(md, at.saturating_sub(REACH));
        let found = md[start..at].split_word_bound_indices().rev().find(|(_, w)| is_word(w));
        found.map_or(start, |(i, _)| start + i)
    }
}

/// The word (or run of spaces, or sign) at a place
pub fn word_at(md: &str, line: &Range<usize>, at: usize) -> Range<usize> {
    let mut last = at..at;
    for (i, w) in md[line.clone()].split_word_bound_indices() {
        let range = line.start + i..line.start + i + w.len();
        if at < range.end {
            // Just after a word counts as on it
            return if at == range.start && !is_word(w) && !last.is_empty() && is_word(&md[last.clone()]) { last } else { range };
        }
        last = range;
    }
    last
}

// ---------- UTF-16, for the system's text input ----------

pub fn to_utf16(md: &str, at: usize) -> usize {
    md[..at].encode_utf16().count()
}

pub fn from_utf16(md: &str, at: usize) -> usize {
    let mut units = 0;
    for (i, c) in md.char_indices() {
        if units >= at {
            return i;
        }
        units += c.len_utf16();
    }
    md.len()
}

// ---------- undo ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    Typing,
    Backspace,
    Delete,
    /// Text the input method is still working on
    Composing,
    /// Stands on its own: a paste, Enter, a toolbar button
    Whole,
}

#[derive(Debug)]
struct Step {
    at: usize,
    old: String,
    new: String,
    before: Range<usize>,
    after: Range<usize>,
    intent: Intent,
}

/// Selections are anchor..caret, so the caret can come first
#[derive(Debug, Default)]
pub struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// The next edit starts a step of its own (the caret moved)
    apart: bool,
}

const MOST_STEPS: usize = 1000;

impl History {
    pub fn record(&mut self, at: usize, old: &str, new: &str, before: Range<usize>, after: Range<usize>, intent: Intent) {
        self.redo.clear();
        let apart = std::mem::take(&mut self.apart);
        if let Some(last) = self.undo.last_mut() {
            let joins = match (last.intent, intent) {
                // The input method replaces what it put there until it settles
                (Intent::Composing, _) if at == last.at && old == last.new => {
                    last.new = new.to_string();
                    (last.after, last.intent) = (after, if intent == Intent::Composing { intent } else { Intent::Typing });
                    return;
                }
                _ if apart => false,
                // One word at a time
                (Intent::Typing, Intent::Typing | Intent::Composing) => {
                    let new_word = last.new.ends_with(char::is_whitespace) && !new.starts_with(char::is_whitespace);
                    old.is_empty() && at == last.at + last.new.len() && !new_word && intent == Intent::Typing
                }
                (Intent::Backspace, Intent::Backspace) => at + old.len() == last.at,
                (Intent::Delete, Intent::Delete) => at == last.at,
                _ => false,
            };
            if joins {
                match intent {
                    Intent::Backspace => {
                        last.old.insert_str(0, old);
                        last.at = at;
                    }
                    Intent::Delete => last.old.push_str(old),
                    _ => last.new.push_str(new),
                }
                last.after = after;
                return;
            }
        }
        self.undo.push(Step { at, old: old.to_string(), new: new.to_string(), before, after, intent });
        if self.undo.len() > MOST_STEPS {
            self.undo.remove(0);
        }
    }

    pub fn set_apart(&mut self) {
        self.apart = true;
    }

    pub fn clear(&mut self) {
        *self = History::default();
    }

    /// Undo or redo one step on `text`; the selection to show after
    pub fn go(&mut self, text: &mut String, redo: bool) -> Option<Range<usize>> {
        let step = if redo { self.redo.pop()? } else { self.undo.pop()? };
        let (from, to) = if redo { (&step.old, &step.new) } else { (&step.new, &step.old) };
        text.replace_range(step.at..step.at + from.len(), to);
        self.apart = true;
        let select = if redo { step.after.clone() } else { step.before.clone() };
        if redo {
            self.undo.push(step);
        } else {
            self.redo.push(step);
        }
        Some(select)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `md` with `|` for the caret, or two for a selection
    fn read(md: &str) -> (String, Range<usize>) {
        let start = md.find('|').expect("a caret");
        let rest = md[start + 1..].find('|').map(|i| start + i);
        (md.replace('|', ""), start..rest.unwrap_or(start))
    }

    fn write(md: &str, change: &Change) -> String {
        let mut out = md.to_string();
        out.replace_range(change.range.clone(), &change.text);
        if !change.select.is_empty() {
            out.insert(change.select.end, '|');
        }
        out.insert(change.select.start, '|');
        out
    }

    fn after_enter(md: &str) -> String {
        let (md, sel) = read(md);
        write(&md, &enter(&md, &Doc::parse(&md), &sel, false))
    }

    fn after_soft_enter(md: &str) -> String {
        let (md, sel) = read(md);
        write(&md, &enter(&md, &Doc::parse(&md), &sel, true))
    }

    fn after_backspace(md: &str) -> Option<String> {
        let (md, sel) = read(md);
        backspace(&md, &Doc::parse(&md), sel.start).map(|c| write(&md, &c))
    }

    fn after_tab(md: &str, back: bool) -> Option<String> {
        let (md, sel) = read(md);
        match tab(&md, &Doc::parse(&md), &sel, back) {
            Tab::Edit(c) => Some(write(&md, &c)),
            Tab::Nothing => Some("nothing".into()),
            Tab::Leave => None,
        }
    }

    #[test]
    fn enter_goes_on_with_a_list() {
        assert_eq!(after_enter("- a|"), "- a\n- |");
        assert_eq!(after_enter("* a|b"), "* a\n* |b");
        assert_eq!(after_enter("- é🙂|"), "- é🙂\n- |");
        assert_eq!(after_enter("1. a|"), "1. a\n2. |");
        assert_eq!(after_enter("9) a|"), "9) a\n10) |");
        // Counted as shown, whatever the source says
        assert_eq!(after_enter("1. a\n1. b|"), "1. a\n1. b\n3. |");
        assert_eq!(after_enter("1. a\n   - b|"), "1. a\n   - b\n   - |");
        assert_eq!(after_enter("> - a|"), "> - a\n> - |");
        assert_eq!(after_enter("- a\n  more|"), "- a\n  more\n- |");
        assert_eq!(after_enter("- a|bc|d"), "- a\n- |d");
    }

    #[test]
    fn enter_on_an_empty_item_ends_the_list() {
        // With a blank line, or what's typed next would still be in the list
        assert_eq!(after_enter("- a\n- |"), "- a\n\n|");
        assert_eq!(after_enter("1. a\n2. |\n\nb"), "1. a\n\n|\n\nb");
        assert_eq!(after_enter("- |"), "|");
        assert_eq!(after_enter("> - a\n> - |"), "> - a\n>\n> |");
        // A nested one steps out first
        assert_eq!(after_enter("1. a\n   - b\n   - |"), "1. a\n   - b\n2. |");
        let ended = after_enter("- a\n- |").replace('|', "x");
        assert_eq!(Doc::parse(&ended).lines.last().map(Line::depth), Some(0));
    }

    #[test]
    fn enter_in_quotes_and_plain_text() {
        assert_eq!(after_enter("> a|"), "> a\n> |");
        assert_eq!(after_enter("> a\n> |"), "> a\n\n|");
        assert_eq!(after_enter("> > a\n> > |"), "> > a\n>\n> |");
        assert_eq!(after_enter("a|b"), "a\n|b");
        assert_eq!(after_enter("# T|"), "# T\n|");
        assert_eq!(after_enter("|- a"), "\n|- a");
        assert_eq!(after_soft_enter("- a|"), "- a\n  |");
        assert_eq!(after_soft_enter("> a|"), "> a\n> |");
    }

    #[test]
    fn enter_in_code() {
        assert_eq!(after_enter("```rust|\nbelow"), "```rust\n|\n```\nbelow");
        assert_eq!(after_enter("```\n  a|\n```"), "```\n  a\n  |\n```");
        assert_eq!(after_enter("```\n- a|\n```"), "```\n- a\n|\n```");
        assert_eq!(after_enter("```\na\n```|"), "```\na\n```\n|");
        assert_eq!(after_enter("- ```|"), "- ```\n  |\n  ```");
        assert_eq!(after_enter("a\n\n    b|"), "a\n\n    b\n    |");
    }

    #[test]
    fn a_fence_typed_by_hand_ends_the_block() {
        // Over the one Enter put there, at the edge or as far in as the code
        assert_eq!(after_enter("```rust\na\n```|\n```\nbelow"), "```rust\na\n```\n|\nbelow");
        assert_eq!(after_enter("```\n    a\n    ```|\n```"), "```\n    a\n```\n|");
        assert_eq!(after_enter("```\n    a\n    ```|"), "```\n    a\n```\n|");
        assert_eq!(after_enter("- ```\n  a\n  ```|\n  ```"), "- ```\n  a\n  ```\n  |");
        // Not a fence of this block's, and two blocks in a row
        assert_eq!(after_enter("````\n    ```|\n````"), "````\n    ```\n    |\n````");
        assert_eq!(after_enter("```\na\n```|\n```\nb\n```"), "```\na\n```\n|\n```\nb\n```");
    }

    #[test]
    fn backspace_takes_the_marker_off() {
        assert_eq!(after_backspace("- |a").as_deref(), Some("|a"));
        assert_eq!(after_backspace("- a\n- |b").as_deref(), Some("- a\n\n|b"));
        assert_eq!(after_backspace("1. a\n   - |b").as_deref(), Some("1. a\n2. |b"));
        assert_eq!(after_backspace("> |a").as_deref(), Some("|a"));
        assert_eq!(after_backspace("- a\n  |b").as_deref(), Some("- a|b"));
        // Elsewhere it's a plain Backspace
        for md in ["- a|", "a|", "# |a", "-| a", "|- a", "a\n|b"] {
            assert_eq!(after_backspace(md), None, "{md}");
        }
    }

    fn wrapped(md: &str, with: &str) -> String {
        let (md, sel) = read(md);
        write(&md, &wrap(&md, &Doc::parse(&md), &sel, with, with))
    }

    #[test]
    fn markers_go_around_the_words_of_each_line() {
        assert_eq!(wrapped("a |b| c", "**"), "a **|b|** c");
        assert_eq!(wrapped("a **|b|** c", "**"), "a |b| c");
        assert_eq!(wrapped("a |**b**| c", "**"), "a |b| c");
        assert_eq!(wrapped("a |b |c", "**"), "a **|b|** c");
        assert_eq!(wrapped("a |c", "**"), "a **|**c");
        assert_eq!(wrapped("a **|**c", "**"), "a |c");
        // Bold's stars aren't italic's
        assert_eq!(wrapped("**|b|**", "*"), "***|b|***");
        assert_eq!(wrapped("***|b|***", "*"), "**|b|**");
        assert_eq!(wrapped("***|b|***", "**"), "*|b|*");
        // Over several lines, markers and code stay out of it
        assert_eq!(wrapped("a |b\n\n- c\n> # d| e", "*"), "a *|b*\n\n- *c*\n> # *d|* e");
        assert_eq!(wrapped("a *|b*\n\n- *c*\n> # *d|* e", "*"), "a |b\n\n- c\n> # d| e");
        assert_eq!(wrapped("|é\n```\nx\n```\n🙂|", "**"), "**|é**\n```\nx\n```\n**🙂|**");
        // Some of it already: the rest too
        assert_eq!(wrapped("|**a** and **b**|", "**"), "**|a and b|**");
        assert_eq!(wrapped("|*a* 2 * 3|", "*"), "*|a 2 * 3|*");
        assert_eq!(wrapped("|**a**\nb|", "**"), "|**a**\n**b|**");
    }

    #[test]
    fn tab_nests_and_unnests() {
        assert_eq!(after_tab("- a\n- b|", false).as_deref(), Some("- a\n  - b|"));
        assert_eq!(after_tab("- a\n  - b|", true).as_deref(), Some("- a\n- b|"));
        assert_eq!(after_tab("1. a\n2. |b\n3. c", false).as_deref(), Some("1. a\n   1. |b\n3. c"));
        assert_eq!(after_tab("1. a\n   1. x\n2. b|", false).as_deref(), Some("1. a\n   1. x\n   2. b|"));
        assert_eq!(after_tab("1. a\n   - b|", true).as_deref(), Some("1. a\n2. b|"));
        // What an item holds goes along
        assert_eq!(after_tab("- a\n- b|\n  more\n  - c", false).as_deref(), Some("- a\n  - b|\n    more\n    - c"));
        assert_eq!(after_tab("- a\n  - b|\n    more\n    - c", true).as_deref(), Some("- a\n- b|\n  more\n  - c"));
        // Several at once keep to one level
        assert_eq!(after_tab("- a\n- |b\n- c|", false).as_deref(), Some("- a\n  - |b\n  - c|"));
        assert_eq!(after_tab("1. a\n2. |b\n3. c|", false).as_deref(), Some("1. a\n   1. |b\n   2. c|"));
        assert_eq!(after_tab("1. a\n   1. |b\n   2. c|", true).as_deref(), Some("1. a\n2. |b\n3. c|"));
        assert_eq!(after_tab("> - a\n> - b|", false).as_deref(), Some("> - a\n>   - b|"));
        // Nowhere to go
        assert_eq!(after_tab("- a|", false).as_deref(), Some("nothing"));
        assert_eq!(after_tab("- a|", true).as_deref(), Some("nothing"));
        // Not a list: the focus moves
        assert_eq!(after_tab("a|", false), None);
        assert_eq!(after_tab("> a|", true), None);
        // Code
        assert_eq!(after_tab("```\na|\n```", false).as_deref(), Some("```\na  |\n```"));
        assert_eq!(after_tab("```\n  a|\n```", true).as_deref(), Some("```\na|\n```"));
    }

    #[test]
    fn nested_by_tab_reads_as_nested() {
        for md in ["- a\n- b|", "1. a\n2. b|", "10. a\n11. b|", "> 1. a\n> 2. b|"] {
            let nested = after_tab(md, false).unwrap_or_default().replace('|', "");
            assert_eq!(Doc::parse(&nested).lines[1].depth(), 2, "{nested:?}");
            let back = after_tab(&format!("{nested}|"), true).unwrap_or_default();
            assert_eq!(back, md);
        }
    }

    #[test]
    fn steps_by_character_and_word() {
        let md = "é👩‍👩‍👧 wörd, two";
        assert_eq!(step(md, 0, true), 2);
        let family = 2 + "👩‍👩‍👧".len();
        assert_eq!(step(md, 2, true), family);
        assert_eq!(step(md, family, false), 2);
        assert_eq!(settle(md, 5), 2);
        let word = md.find("wörd").unwrap_or_default();
        assert_eq!(step_word(md, md.len(), false), md.find("two").unwrap_or_default());
        assert_eq!(step_word(md, md.find("two").unwrap_or_default(), false), word);
        assert_eq!(step_word(md, family, true), word + "wörd".len());
        assert_eq!(word_at(md, &(0..md.len()), word + 1), word..word + 5);
        assert_eq!(word_at(md, &(0..md.len()), word + 5), word..word + 5);
        assert_eq!(word_at("", &(0..0), 0), 0..0);
        assert_eq!(step("a", 1, true), 1);
        assert_eq!(step("a", 0, false), 0);
    }

    #[test]
    fn utf16_offsets() {
        let md = "é🙂x";
        assert_eq!([0, 2, 6, 7].map(|i| to_utf16(md, i)), [0, 1, 3, 4]);
        assert_eq!([0, 1, 3, 4, 9].map(|i| from_utf16(md, i)), [0, 2, 6, 7, 7]);
    }

    fn type_in(h: &mut History, text: &mut String, s: &str) {
        for c in s.chars() {
            let at = text.len();
            text.push(c);
            h.record(at, "", &c.to_string(), at..at, text.len()..text.len(), Intent::Typing);
        }
    }

    #[test]
    fn undo_goes_word_by_word_and_back() {
        let (mut h, mut text) = (History::default(), String::new());
        type_in(&mut h, &mut text, "one two");
        assert_eq!(h.go(&mut text, false), Some(4..4));
        assert_eq!(text, "one ");
        assert_eq!(h.go(&mut text, true), Some(7..7));
        assert_eq!(text, "one two");
        h.go(&mut text, false);
        h.go(&mut text, false);
        assert_eq!(text, "");
        assert_eq!(h.go(&mut text, false), None);
        h.go(&mut text, true);
        type_in(&mut h, &mut text, "x");
        assert_eq!(h.go(&mut text, true), None, "typing drops what could be redone");
        // Undone, the word typed after an undo goes alone
        h.go(&mut text, false);
        assert_eq!(text, "one ");
    }

    #[test]
    fn undo_joins_backspaces_and_compositions() {
        let (mut h, mut text) = (History::default(), String::from("abc"));
        for at in [2, 1] {
            let old = text.split_off(at);
            h.record(at, &old, "", at + 1..at + 1, at..at, Intent::Backspace);
        }
        assert_eq!(h.go(&mut text, false), Some(3..3));
        assert_eq!(text, "abc");
        // に → にほ → 日本
        let mut old = String::new();
        for (new, intent) in [("に", Intent::Composing), ("にほ", Intent::Composing), ("日本", Intent::Typing)] {
            text.replace_range(3.., new);
            h.record(3, &old, new, 3..3, text.len()..text.len(), intent);
            old = new.to_string();
        }
        assert_eq!(text, "abc日本");
        assert_eq!(h.go(&mut text, false), Some(3..3));
        assert_eq!(text, "abc");
    }
}

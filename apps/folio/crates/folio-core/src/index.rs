//! The document's text for find, read in the background: chunks of pages go to a couple of
//! workers, starting where the reader is and wrapping around, and each page's text is kept as a
//! plain string (a few KB a page; huge.pdf's 5,364 pages are 13 MB).

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

/// Pages per request (~1 ms a page in a worker, which reads one page between other jobs)
pub const CHUNK: u32 = 32;
/// The first chunk from the reader's page (they double up to CHUNK)
pub const FIRST_CHUNK: u32 = 4;
/// Workers reading at once (the rest keep rendering)
pub const READERS: usize = 2;

#[derive(Default)]
pub struct TextIndex {
    pub pages: Vec<Option<Arc<str>>>,
    /// How many pages are in
    pub done: usize,
    /// Chunks still to ask for, in order
    queue: VecDeque<(u32, u32)>,
    /// Chunks asked for: (worker, start, end)
    out: Vec<(usize, u32, u32)>,
    pub started: Option<Instant>,
    pub finished_ms: Option<f64>,
    /// Pages that came in since the app last looked (find searches them)
    pub fresh: Vec<u32>,
    /// Ask for no more chunks (a dev step, to picture find part way through)
    pub paused: bool,
}

impl TextIndex {
    pub fn is_started(&self) -> bool {
        self.started.is_some()
    }

    pub fn is_complete(&self) -> bool {
        !self.pages.is_empty() && self.done == self.pages.len()
    }

    /// Start reading a document of `pages` pages, from page `from` on, then from the start
    pub fn start(&mut self, pages: usize, from: usize) {
        if self.started.is_some() || pages == 0 {
            return;
        }
        if self.pages.len() != pages {
            self.pages = vec![None; pages];
            self.done = 0;
        }
        let (pages, from) = (pages as u32, (from as u32).min(pages as u32 - 1));
        // Small chunks first, growing: both readers work near the reader, where find's first
        // match is looked for
        let (mut s, mut size) = (from, FIRST_CHUNK);
        while s < pages {
            self.queue.push_back((s, (s + size).min(pages)));
            s += size;
            size = (size * 2).min(CHUNK);
        }
        let mut s = 0;
        while s < from {
            self.queue.push_back((s, (s + CHUNK).min(from)));
            s += CHUNK;
        }
        self.started = Some(Instant::now());
        if self.is_complete() {
            self.queue.clear();
            self.finished_ms = Some(0.);
        }
    }

    /// The chunks to ask for now, given the workers that could read (least busy first)
    pub fn next(&mut self, workers: &[usize]) -> Vec<(usize, u32, u32)> {
        let mut sent = Vec::new();
        if self.paused {
            return sent;
        }
        for &w in workers {
            if self.out.len() >= READERS {
                break;
            }
            if self.out.iter().any(|o| o.0 == w) {
                continue;
            }
            // Skip chunks that have come in already (a page asked for in view, say)
            while let Some(&(s, e)) = self.queue.front() {
                if (s..e).all(|p| self.pages[p as usize].is_some()) {
                    self.queue.pop_front();
                } else {
                    break;
                }
            }
            let Some((s, e)) = self.queue.pop_front() else { break };
            self.out.push((w, s, e));
            sent.push((w, s, e));
        }
        sent
    }

    /// A page's text came (from the index or from a page in view); true if it's new
    pub fn put(&mut self, page: u32, text: Arc<str>) -> bool {
        let Some(slot) = self.pages.get_mut(page as usize) else { return false };
        if slot.is_some() {
            return false;
        }
        *slot = Some(text);
        self.done += 1;
        self.fresh.push(page);
        // A chunk whose last page is in is finished (a worker reads its pages in order)
        let pages = &self.pages;
        self.out.retain(|&(_, s, e)| !(s..e).all(|p| pages[p as usize].is_some()));
        if self.is_complete() && self.finished_ms.is_none() {
            self.finished_ms = self.started.map(|t| t.elapsed().as_secs_f64() * 1000.);
            self.queue.clear();
            self.out.clear();
        }
        true
    }

    /// A worker died: what it was reading goes back to the front of the queue
    pub fn died(&mut self, worker: usize) {
        let lost: Vec<(u32, u32)> = self.out.iter().filter(|o| o.0 == worker).map(|o| (o.1, o.2)).collect();
        self.out.retain(|o| o.0 != worker);
        for c in lost.into_iter().rev() {
            self.queue.push_front(c);
        }
    }

    /// How far along, 0 to 1
    pub fn progress(&self) -> f64 {
        if self.pages.is_empty() { 0. } else { self.done as f64 / self.pages.len() as f64 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(p: u32) -> Arc<str> {
        Arc::from(format!("page {p}"))
    }

    #[test]
    fn chunks_start_where_the_reader_is_and_wrap_around() {
        let mut ix = TextIndex::default();
        ix.start(100, 50);
        let sent = ix.next(&[3, 1, 2]);
        assert_eq!(sent, vec![(3, 50, 54), (1, 54, 62)], "two readers at a time, from page 50, small chunks first");
        assert!(ix.next(&[2]).is_empty(), "no third reader");
        for p in 50..54 {
            ix.put(p, s(p));
        }
        assert_eq!(ix.next(&[3]), vec![(3, 62, 78)]);
        for p in 54..78 {
            ix.put(p, s(p));
        }
        assert_eq!(ix.next(&[3, 1]), vec![(3, 78, 100), (1, 0, 32)], "then from the start");
        assert_eq!(ix.done, 28);
    }

    #[test]
    fn a_dead_reader_s_chunk_is_asked_for_again_and_pages_already_in_are_skipped() {
        let mut ix = TextIndex::default();
        ix.start(64, 0);
        ix.next(&[0, 1]);
        ix.died(0);
        assert_eq!(ix.next(&[2]), vec![(2, 0, 4)]);
        // Pages 32..64 come in through pages in view; a chunk of them isn't asked for again
        let mut ix = TextIndex::default();
        ix.start(64, 0);
        for p in 32..64 {
            ix.put(p, s(p));
        }
        assert_eq!(ix.next(&[0, 1]), vec![(0, 0, 4), (1, 4, 12)]);
        assert!(!ix.put(40, s(40)), "a page twice counts once");
        for p in 0..32 {
            ix.put(p, s(p));
        }
        assert!(ix.is_complete());
        assert!(ix.finished_ms.is_some());
        assert_eq!(ix.fresh.len(), 64);
    }
}

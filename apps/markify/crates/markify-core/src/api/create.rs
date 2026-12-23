//! Making a playlist, which takes Spotify two steps: it's made, then put in
//! the owner's library. When the second fails there's a playlist nobody
//! sees. It's kept in mind, and making a playlist again puts that one in the
//! library instead of making another. If it can't be given another name,
//! it's let go.

use super::RateLimited;
use crate::deadline;
use crate::source::PlaylistEdit;
use anyhow::Result;
use std::sync::Mutex;
use std::time::Duration;

/// The waits before the second step is tried again
const WAITS: [Duration; 2] = [Duration::from_millis(500), Duration::from_millis(1500)];

/// What's asked of Spotify
pub(super) trait Maker {
    /// A new playlist, in nobody's library: its URI
    fn make(&self, name: &str, description: &str) -> Result<String>;
    fn describe(&self, uri: &str, edit: &PlaylistEdit) -> Result<()>;
    /// Put it first in the owner's library
    fn list(&self, uri: &str) -> Result<()>;
    fn is_listed(&self, uri: &str) -> Result<bool>;
    fn wait(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Made {
    uri: String,
    name: String,
    description: String,
}

/// The playlist that was made and isn't in the library, if there is one
#[derive(Default)]
pub(super) struct Unlisted(Mutex<Option<Made>>);

impl Unlisted {
    fn made(&self) -> std::sync::MutexGuard<'_, Option<Made>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The library was read, with these playlists in it: one that's there
    /// after all isn't made again, nor put back once the owner deletes it
    pub fn seen<'a>(&self, mut listed: impl Iterator<Item = &'a str>) {
        let mut made = self.made();
        if made.as_ref().is_some_and(|m| listed.any(|uri| uri == m.uri)) {
            *made = None;
        }
    }

    /// A playlist called `name`, first in the library: its URI
    pub fn create(&self, spotify: &dyn Maker, name: &str, description: &str) -> Result<String> {
        let new = || -> Result<Made> { Ok(Made { uri: spotify.make(name, description)?, name: name.into(), description: description.into() }) };
        let left = self.made().take();
        let made = match left {
            Some(made) => match self.take_up(spotify, &made, name, description) {
                Ok(Some(made)) => made,
                Ok(None) => return Ok(made.uri),
                // The same one again: made anew, there could be two
                Err(e) if made.name == name => {
                    *self.made() = Some(made);
                    return Err(e);
                }
                Err(e) => {
                    log::warn!("[write] a playlist that isn't in the library is left there: {e:#}");
                    new()?
                }
            },
            None => new()?,
        };
        match list(spotify, &made.uri) {
            Ok(()) => Ok(made.uri),
            Err(e) => {
                log::warn!("[write] a playlist was made but isn't in the library yet: {e:#}");
                *self.made() = Some(made);
                Err(e)
            }
        }
    }

    /// The one that's left, or a new one, still to be put in the library.
    /// None: the one that's left is this one, and is there after all.
    fn take_up(&self, spotify: &dyn Maker, left: &Made, name: &str, description: &str) -> Result<Option<Made>> {
        let wanted = Made { uri: left.uri.clone(), name: name.into(), description: description.into() };
        if spotify.is_listed(&left.uri)? {
            if wanted == *left {
                return Ok(None);
            }
            return Ok(Some(Made { uri: spotify.make(name, description)?, ..wanted }));
        }
        if wanted != *left {
            spotify.describe(&left.uri, &PlaylistEdit { name: Some(name.into()), description: Some(description.into()) })?;
        }
        Ok(Some(wanted))
    }
}

/// Put `uri` in the library, and again if that fails; never twice
fn list(spotify: &dyn Maker, uri: &str) -> Result<()> {
    let mut answer = spotify.list(uri);
    for wait in WAITS {
        match &answer {
            Ok(()) => break,
            // Spotify said when; or there's no time left
            Err(e) if e.is::<RateLimited>() || deadline::is_over() => break,
            Err(_) => {}
        }
        spotify.wait(wait);
        match spotify.is_listed(uri) {
            Ok(true) => return Ok(()),
            Ok(false) => answer = spotify.list(uri),
            // Not known: added again it could be there twice
            Err(_) => break,
        }
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deadline::NoAnswer;
    use anyhow::anyhow;
    use std::cell::{Cell, RefCell};

    /// Spotify, whose next `fails` tries to list a playlist fail
    #[derive(Default)]
    struct Fake {
        made: RefCell<Vec<(String, String)>>,
        library: RefCell<Vec<String>>,
        fails: Cell<usize>,
        /// They land all the same
        lands: Cell<bool>,
        error: Cell<Option<fn() -> anyhow::Error>>,
        blind: Cell<bool>,
        /// No playlist can be renamed
        fixed: Cell<bool>,
    }

    impl Maker for Fake {
        fn make(&self, name: &str, description: &str) -> Result<String> {
            let mut made = self.made.borrow_mut();
            made.push((name.into(), description.into()));
            Ok(format!("p{}", made.len()))
        }
        fn describe(&self, uri: &str, edit: &PlaylistEdit) -> Result<()> {
            if self.fixed.get() {
                return Err(anyhow!("HTTP 400"));
            }
            let n: usize = uri[1..].parse().unwrap();
            self.made.borrow_mut()[n - 1] = (edit.name.clone().unwrap(), edit.description.clone().unwrap());
            Ok(())
        }
        fn list(&self, uri: &str) -> Result<()> {
            let fails = self.fails.get();
            if fails == 0 || self.lands.get() {
                self.library.borrow_mut().insert(0, uri.into());
            }
            if fails > 0 {
                self.fails.set(fails - 1);
                return Err(self.error.get().map_or_else(|| anyhow!("HTTP 500"), |e| e()));
            }
            Ok(())
        }
        fn is_listed(&self, uri: &str) -> Result<bool> {
            if self.blind.get() {
                return Err(anyhow!("no route to host"));
            }
            Ok(self.library.borrow().iter().any(|u| u == uri))
        }
        fn wait(&self, _: Duration) {}
    }

    fn named(name: &str) -> (String, String) {
        (name.into(), String::new())
    }

    #[test]
    fn a_failed_second_step_is_tried_again_by_itself() {
        let (s, left) = (Fake::default(), Unlisted::default());
        s.fails.set(2);
        assert_eq!(left.create(&s, "Mix", "").unwrap(), "p1");
        assert_eq!((s.made.borrow().len(), s.library.borrow().clone()), (1, vec!["p1".to_string()]));
        // One whose answer was lost isn't added a second time
        s.fails.set(1);
        s.lands.set(true);
        assert_eq!(left.create(&s, "Other", "").unwrap(), "p2");
        assert_eq!(s.library.borrow().clone(), ["p2", "p1"]);
        assert!(left.made().is_none());
    }

    #[test]
    fn trying_again_adds_the_playlist_that_exists() {
        let (s, left) = (Fake::default(), Unlisted::default());
        s.fails.set(3);
        assert!(left.create(&s, "Mix", "").is_err());
        assert_eq!(left.create(&s, "Mix", "").unwrap(), "p1");
        assert_eq!((s.made.borrow().clone(), s.library.borrow().clone()), (vec![named("Mix")], vec!["p1".to_string()]));
        // The next one is a new one, of the same name too
        assert_eq!(left.create(&s, "Mix", "").unwrap(), "p2");

        // Under another name: the same playlist, renamed
        s.fails.set(3);
        assert!(left.create(&s, "Tpyo", "x").is_err());
        assert_eq!(left.create(&s, "Typo", "").unwrap(), "p3");
        assert_eq!(s.made.borrow().last(), Some(&named("Typo")));
        assert_eq!(s.library.borrow().clone(), ["p3", "p2", "p1"]);
    }

    #[test]
    fn one_that_landed_without_an_answer_is_found() {
        let (s, left) = (Fake::default(), Unlisted::default());
        s.error.set(Some(|| NoAnswer.into()));
        s.lands.set(true);
        s.fails.set(1);
        let late = deadline::within(Duration::ZERO, || left.create(&s, "Mix", ""));
        assert!(late.unwrap_err().is::<NoAnswer>(), "no time to look");
        s.blind.set(true);
        assert!(left.create(&s, "Mix", "").is_err(), "nor known now: nothing is made or added");
        s.blind.set(false);
        assert_eq!(left.create(&s, "Mix", "").unwrap(), "p1");
        assert_eq!((s.made.borrow().len(), s.library.borrow().len()), (1, 1));

        // Another name while the first is in the library: another playlist
        s.fails.set(1);
        assert!(deadline::within(Duration::ZERO, || left.create(&s, "One", "")).is_err());
        assert_eq!(left.create(&s, "Two", "").unwrap(), "p3");
        // With time left it's found at once
        s.fails.set(1);
        assert_eq!(left.create(&s, "Four", "").unwrap(), "p4");
        assert_eq!(s.library.borrow().clone(), ["p4", "p3", "p2", "p1"]);
        assert_eq!(s.made.borrow()[1..], [named("One"), named("Two"), named("Four")]);
    }

    #[test]
    fn one_that_cannot_be_renamed_is_let_go() {
        let (s, left) = (Fake::default(), Unlisted::default());
        s.fails.set(3);
        s.fixed.set(true);
        assert!(left.create(&s, "One", "").is_err());
        assert_eq!(left.create(&s, "Two", "").unwrap(), "p2");
        assert_eq!(left.create(&s, "Three", "").unwrap(), "p3");
        assert_eq!(s.library.borrow().clone(), ["p3", "p2"]);
        assert_eq!(s.made.borrow().clone(), [named("One"), named("Two"), named("Three")]);
    }

    #[test]
    fn one_seen_in_the_library_is_done_with() {
        let (s, left) = (Fake::default(), Unlisted::default());
        s.fails.set(3);
        assert!(left.create(&s, "Mix", "").is_err());
        left.seen(["p7"].into_iter());
        assert!(left.made().is_some());
        left.seen(["p7", "p1"].into_iter());
        assert!(left.made().is_none(), "deleted later, it isn't put back");
    }
}

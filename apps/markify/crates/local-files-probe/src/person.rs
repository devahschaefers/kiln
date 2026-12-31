//! The person at the terminal: what they type, and whether they want to stop.
//!
//! Everything that touches a Spotify account takes a [`Person`], and outside
//! the tests [`Person::at_terminal`] is the only way to get one. A script or
//! an agent without a terminal has none.

use anyhow::{bail, Result};
use std::io::{IsTerminal, Write};
use tokio::signal::unix::{signal, SignalKind};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Line(String),
    /// Control-C, the terminal closed, or `kill`
    Stop,
}

pub struct Person {
    inputs: UnboundedReceiver<Input>,
}

impl Person {
    pub fn at_terminal() -> Result<Person> {
        if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
            bail!("this touches a real Spotify account, so only a person at a terminal can run it");
        }
        let (tx, inputs) = unbounded_channel();
        let lines = tx.clone();
        std::thread::spawn(move || {
            let stdin = std::io::stdin();
            let mut line = String::new();
            while matches!(stdin.read_line(&mut line), Ok(n) if n > 0) {
                if lines.send(Input::Line(line.trim().to_string())).is_err() {
                    return;
                }
                line.clear();
            }
            let _ = lines.send(Input::Stop);
        });
        // One listener for the whole program: tokio never gives a signal it
        // has taken back, so a listener that came and went with each run
        // would leave Control-C dead at the questions in between
        std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async {
                let on = |kind| signal(kind).ok();
                let (Some(mut int), Some(mut hup), Some(mut term)) =
                    (on(SignalKind::interrupt()), on(SignalKind::hangup()), on(SignalKind::terminate()))
                else {
                    return;
                };
                for asked in 1.. {
                    tokio::select! { _ = int.recv() => {}, _ = hup.recv() => {}, _ = term.recv() => {} }
                    // Taking the device off the account may be stuck
                    if asked == 3 {
                        std::process::exit(130);
                    }
                    let _ = tx.send(Input::Stop);
                }
            });
        });
        Ok(Person { inputs })
    }

    #[cfg(test)]
    pub fn scripted(lines: &[&str]) -> Person {
        let (tx, inputs) = unbounded_channel();
        for line in lines {
            tx.send(Input::Line(line.to_string())).unwrap();
        }
        Person { inputs }
    }

    pub async fn next(&mut self) -> Input {
        self.inputs.recv().await.unwrap_or(Input::Stop)
    }

    /// Not from inside a runtime
    pub fn ask(&mut self, question: &str) -> Result<String> {
        say(question);
        match self.inputs.blocking_recv() {
            Some(Input::Line(line)) => Ok(line),
            _ => bail!("stopped"),
        }
    }

    /// Asks until the answer is one of `answers`
    pub fn choose(&mut self, question: &str, answers: &[&str]) -> Result<String> {
        loop {
            let answer = self.ask(question)?.to_lowercase();
            if answers.contains(&answer.as_str()) {
                return Ok(answer);
            }
            say(&format!("Please type one of: {}", answers.iter().map(|a| if a.is_empty() { "Return" } else { a }).collect::<Vec<_>>().join(", ")));
        }
    }

    /// Goes on only if they type `word`
    pub fn consent(&mut self, to: &str, word: &str) -> Result<()> {
        if self.ask(&format!("{to}\n\nType {word} to go on:"))? != word {
            bail!("nothing was done");
        }
        Ok(())
    }
}

/// `println!` panics once the terminal is gone, which would leave the
/// device on the account
pub fn say(text: &str) {
    let _ = writeln!(std::io::stdout(), "{text}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_word_itself_is_consent() {
        assert!(Person::scripted(&["register"]).consent("…", "register").is_ok());
        for other in ["", "y", "Register now"] {
            assert!(Person::scripted(&[other]).consent("…", "register").is_err(), "{other:?}");
        }
        assert!(Person::scripted(&[]).consent("…", "register").is_err(), "the terminal closed");
    }
}

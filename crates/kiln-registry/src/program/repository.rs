//! What git says about the commit that is checked out: what changed in it since
//! an app's release.

use kiln_registry::Release;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// Never a reason for a release: they aren't part of any app
const NOT_IN_APPS: [&str; 2] = [":(exclude,glob)**/*.md", ":(exclude,glob)**/docs/**"];

/// Longest list of what's new
const MOST_NOTES: usize = 20;

pub struct Repository {
    folder: PathBuf,
}

impl Repository {
    /// `folder` is anywhere in it
    pub fn open(folder: &Path) -> Result<Repository, String> {
        let mut repository = Repository { folder: folder.into() };
        repository.folder = repository.git(&["rev-parse", "--show-toplevel"])?.into();
        // Build numbers count commits, so all of them have to be there
        if repository.git(&["rev-parse", "--is-shallow-repository"])? != "false" {
            return Err("this checkout lacks the older commits (git fetch --unshallow)".into());
        }
        Ok(repository)
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn commit(&self) -> Result<String, String> {
        self.git(&["rev-parse", "HEAD"])
    }

    /// The number a build of this commit has: how many commits led to it
    pub fn build_number(&self) -> Result<u64, String> {
        self.git(&["rev-list", "--count", "HEAD"])?.parse().map_err(|_| "git counted no commits".to_string())
    }

    /// Is this commit to be released, for an app made of these `paths` whose
    /// release so far is `released`?
    pub fn is_to_be_released(&self, released: Option<&Release>, paths: &[String]) -> Result<bool, String> {
        let Some(commit) = released.map(|release| release.commit.as_str()).filter(|commit| self.has(commit)) else {
            return Ok(true);
        };
        // It is the released one, or older: this is a run that was started again
        if self.is_same_or_before("HEAD", commit)? {
            return Ok(false);
        }
        // The history was rewritten, so there is no telling what changed
        if !self.is_same_or_before(commit, "HEAD")? {
            return Ok(true);
        }
        let differs = with_paths(&["diff", "--quiet", commit, "HEAD"], paths);
        self.yes_or_no(&differs).map(|same| !same)
    }

    /// What's new for an app since `released`: its commits' subjects, newest first
    pub fn notes_since(&self, released: Option<&Release>, paths: &[String]) -> Result<Vec<String>, String> {
        let Some(released) = released else {
            return Ok(vec!["First release".into()]);
        };
        let mut notes = Vec::new();
        if self.has(&released.commit) && self.is_same_or_before(&released.commit, "HEAD")? {
            let since = format!("{}..HEAD", released.commit);
            let log = self.git(&with_paths(&["log", "--no-merges", "--format=%s", &since], paths))?;
            notes.extend(log.lines().filter(|subject| !subject.is_empty()).map(String::from));
        }
        if notes.is_empty() {
            notes.push("A new build".into());
        }
        if notes.len() > MOST_NOTES {
            let more = notes.len() - MOST_NOTES;
            notes.truncate(MOST_NOTES);
            notes.push(format!("And {more} more"));
        }
        Ok(notes)
    }

    fn has(&self, commit: &str) -> bool {
        // It comes from a file: nothing but a hash may become an argument
        let is_hash = commit.len() >= 7 && commit.bytes().all(|b| b.is_ascii_hexdigit());
        is_hash && self.yes_or_no(&["cat-file", "-e", &format!("{commit}^{{commit}}")]).unwrap_or(false)
    }

    fn is_same_or_before(&self, commit: &str, other: &str) -> Result<bool, String> {
        self.yes_or_no(&["merge-base", "--is-ancestor", commit, other])
    }

    /// For commands that answer with their status: 0 or 1
    fn yes_or_no(&self, args: &[&str]) -> Result<bool, String> {
        let output = self.run(args)?;
        match output.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(complaint(args, &output)),
        }
    }

    fn git(&self, args: &[&str]) -> Result<String, String> {
        let output = self.run(args)?;
        if !output.status.success() {
            return Err(complaint(args, &output));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim_end().to_string())
    }

    fn run(&self, args: &[&str]) -> Result<Output, String> {
        Command::new("git").arg("-C").arg(&self.folder).args(args).output().map_err(|err| format!("git: {err}"))
    }
}

fn with_paths<'a>(command: &[&'a str], paths: &'a [String]) -> Vec<&'a str> {
    let paths = paths.iter().map(String::as_str);
    command.iter().copied().chain(["--"]).chain(paths).chain(NOT_IN_APPS).collect()
}

fn complaint(args: &[&str], output: &Output) -> String {
    format!("git {}: {}", args[0], String::from_utf8_lossy(&output.stderr).trim())
}

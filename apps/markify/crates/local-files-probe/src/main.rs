use anyhow::{anyhow, bail, Result};
use local_files_probe::announcement::Variant;
use local_files_probe::findings::{conclusions, Ended};
use local_files_probe::guide;
use local_files_probe::live::{self, ListenOptions};
use local_files_probe::person::Person;
use local_files_probe::{simulation, verification};
use markify_local_files::music_folder::{FileMatch, MusicFolder};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

const USAGE: &str = "\
local-files-probe: can Spotify hand a local file to a Connect device? (README.md)

Offline, with nobody at the keyboard:
  simulate                         the whole handoff against a pretend Spotify, on made-up music (10 s)
  verify <folder>                  decode every song in a folder, silently; prints counts, no names
  files <folder>                   each song's name and URI, and what's left out
  find <folder> <spotify:local:…>  the file a URI means

On your Spotify account (asks first):
  guide                            the whole experiment, step by step
  sign-in                          the probe's own sign-in, in a browser
  listen [--music <folder>] [--control] [--minutes <n>]
                                   be a silent Connect device; --control leaves out audio/local
  forget                           remove the sign-in";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        // Not `eprintln!`: it panics when the terminal has been closed
        let _ = writeln!(std::io::stderr(), "{e:#}");
        std::process::exit(1);
    }
}

fn run(args: &[String]) -> Result<()> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["simulate"] => simulate(),
        ["verify", folder] => {
            if !verification::verify_folder(Path::new(folder))? {
                bail!("not every song works");
            }
            Ok(())
        }
        ["files", folder] => files(Path::new(folder)),
        ["find", folder, uri] => find(Path::new(folder), uri),
        ["guide"] => guide::guide(&mut Person::at_terminal()?),
        ["sign-in"] => live::sign_in(&mut Person::at_terminal()?),
        ["listen", options @ ..] => listen(options),
        ["forget"] => live::forget(),
        [] | ["help" | "--help" | "-h"] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => bail!("{USAGE}"),
    }
}

fn listen(args: &[&str]) -> Result<()> {
    let (options, music_root) = listen_options(args)?;
    let mut person = Person::at_terminal()?;
    let music = music_root.as_deref().map(MusicFolder::read).transpose()?;
    if let Some(music) = &music {
        println!("{} local files read, {} left out (`local-files-probe files` lists them).\n", music.files.len(), music.left_out.len());
    }
    let (mut findings, failed) = live::listen(&mut person, &options, music.as_ref())?;
    guide::save_report(std::slice::from_ref(&findings), None)?;
    if let Some(failure) = failed {
        return Err(failure.into());
    }
    if findings.ended != Ended::Interrupted {
        let mut markify_id = None;
        guide::ask_about_rows(&mut person, &mut findings, &mut markify_id)?;
        guide::save_report(std::slice::from_ref(&findings), markify_id.as_deref())?;
    }
    println!();
    conclusions(&[findings]).iter().for_each(|line| println!("{line}"));
    println!("\nThe report, with no names in it: {}", guide::report_path().display());
    Ok(())
}

fn listen_options(args: &[&str]) -> Result<(ListenOptions, Option<PathBuf>)> {
    let mut options = ListenOptions { variant: Variant::TakesLocalFiles, at_most: Duration::from_secs(15 * 60), steps: String::new() };
    let mut music_root = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| anyhow!("{arg} needs a value"));
        match *arg {
            "--control" => options.variant = Variant::StreamsOnly,
            "--music" => music_root = Some(PathBuf::from(value()?)),
            "--minutes" => {
                let minutes: u64 = value()?.parse()?;
                if !(1..=60).contains(&minutes) {
                    bail!("--minutes takes 1 to 60");
                }
                options.at_most = Duration::from_secs(minutes * 60);
            }
            other => bail!("{other}?\n\n{USAGE}"),
        }
    }
    options.steps = guide::steps(options.variant, "wherever you started it");
    Ok((options, music_root))
}

fn simulate() -> Result<()> {
    println!("SIMULATED: a pretend Spotify, made-up music. No account, network or sound.\n");
    let checks = simulation::simulate()?;
    for check in &checks {
        println!("{}  {}", if check.passed { "ok    " } else { "FAILED" }, check.what);
    }
    let failed = checks.iter().filter(|c| !c.passed).count();
    println!("\n{} of {} checks passed.", checks.len() - failed, checks.len());
    println!("This shows that the probe's half works. Whether the real Spotify app offers the row and sends the song");
    println!("is still open: here, the row's rule and the commands are guesses. Only the live run settles that.");
    if failed > 0 {
        bail!("{failed} checks failed");
    }
    Ok(())
}

fn files(folder: &Path) -> Result<()> {
    let music = MusicFolder::read(folder)?;
    for (i, file) in music.files.iter().enumerate() {
        let of = |text: &str, none: &str| if text.is_empty() { none.to_string() } else { text.to_string() };
        let seconds = file.length.as_secs();
        println!("{}. {} – {} – {} ({}:{:02})", i + 1, file.title, of(&file.artist, "no artist"), of(&file.album, "no album"), seconds / 60, seconds % 60);
        println!("    {}\n    {}", file.path.display(), file.uri);
    }
    for (path, why) in &music.left_out {
        println!("{}\n    left out: {why}", path.display());
    }
    println!("{} files, {} left out", music.files.len(), music.left_out.len());
    Ok(())
}

fn find(folder: &Path, uri: &str) -> Result<()> {
    match MusicFolder::read(folder)?.find(uri) {
        FileMatch::Exact(file) => println!("{} (to the letter)", file.path.display()),
        FileMatch::ByTags { file, differences } => println!("{} (by tags: {})", file.path.display(), differences.iter().map(|d| d.detail.as_str()).collect::<Vec<_>>().join("; ")),
        FileMatch::Ambiguous(files) => {
            println!("{} files fit:", files.len());
            files.iter().for_each(|f| println!("  {}", f.path.display()));
        }
        FileMatch::Missing => println!("no file fits"),
        FileMatch::NotALocalUri => bail!("{uri} isn't a spotify:local: URI"),
    }
    Ok(())
}

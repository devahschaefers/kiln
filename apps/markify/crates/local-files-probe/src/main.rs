use anyhow::{anyhow, bail, Result};
use local_files_probe::announcement::Variant;
use local_files_probe::live::{self, ListenOptions};
use local_files_probe::music_folder::{FileMatch, MusicFolder};
use std::path::{Path, PathBuf};
use std::time::Duration;

const USAGE: &str = "\
local-files-probe: can Spotify hand a local file to a Connect device? (README.md)

Offline:
  files <folder>                   the URI each file would have, and what's left out
  find <folder> <spotify:local:…>  the file a URI means

On your Spotify account (asks first):
  sign-in                          the probe's own sign-in, in a browser
  listen [--music <folder>] [--control] [--minutes <n>]
                                   be a silent Connect device; --control leaves out audio/local
  forget                           remove the sign-in";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        eprintln!("{e:#}");
        std::process::exit(1);
    }
}

fn run(args: &[String]) -> Result<()> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["files", folder] => files(Path::new(folder)),
        ["find", folder, uri] => find(Path::new(folder), uri),
        ["sign-in"] => live::sign_in(),
        ["listen", options @ ..] => live::listen(listen_options(options)?),
        ["forget"] => live::forget(),
        [] | ["help" | "--help" | "-h"] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => bail!("{USAGE}"),
    }
}

fn listen_options(args: &[&str]) -> Result<ListenOptions> {
    let mut options = ListenOptions { variant: Variant::TakesLocalFiles, music_root: None, at_most: Duration::from_secs(15 * 60) };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| anyhow!("{arg} needs a value"));
        match *arg {
            "--control" => options.variant = Variant::StreamsOnly,
            "--music" => options.music_root = Some(PathBuf::from(value()?)),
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
    Ok(options)
}

fn files(folder: &Path) -> Result<()> {
    let music = MusicFolder::read(folder)?;
    for file in &music.files {
        println!("{}\n    {}", file.path.display(), file.librespot_uri);
        if let Some(why) = &file.unplayable {
            println!("    can't be played: {why}");
        }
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
        FileMatch::ByTags { file, differences } => println!("{} (by tags: {})", file.path.display(), differences.join("; ")),
        FileMatch::Ambiguous(files) => {
            println!("{} files fit:", files.len());
            files.iter().for_each(|f| println!("  {}", f.path.display()));
        }
        FileMatch::Missing => println!("no file fits"),
        FileMatch::NotALocalUri => bail!("{uri} isn't a spotify:local: URI"),
    }
    Ok(())
}

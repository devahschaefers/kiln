//! `guide`: the whole experiment as one sitting. Two runs, the control and
//! the probe that takes local files, with what to do in Spotify at each
//! step, and one report at the end that's safe to show to others.

use crate::announcement::Variant;
use crate::findings::{conclusions, report, Ended, Findings, RowSeen};
use crate::live::{self, ListenOptions, DIRS};
use crate::person::{say, Person};
use anyhow::{Context, Result};
use markify_local_files::music_folder::MusicFolder;
use std::path::{Path, PathBuf};
use std::time::Duration;

const RUN_AT_MOST: Duration = Duration::from_secs(15 * 60);

pub fn guide(person: &mut Person) -> Result<()> {
    say("Can Spotify hand a local file to another device? Two short runs, about ten minutes.\n\
         Nothing here makes a sound or changes your playlists. Control-C stops at any point.\n");
    let music = choose_music(person)?;
    if live::has_sign_in() {
        say("\nThe probe is signed in already.");
    } else {
        say("");
        live::sign_in(person)?;
    }
    person.ask(
        "\nIn Spotify on this Mac:\n\
         \x20 1. Open an ordinary playlist that has your local song in it (not the Local Files list).\n\
         \x20 2. Play the local song from there. Turn on repeat for that song.\n\
         \x20 3. If you want Markify's own row compared, have Markify open too.\n\
         Leave the song playing and press Return.",
    )?;

    let mut sitting = Sitting::default();
    say("\n=== Run 1 of 2: the control ===\n");
    if sitting.run(person, Variant::StreamsOnly, "the playlist", None)? {
        say("\n=== Run 2 of 2: local files ===\nThe local song should still be playing from the playlist.\n");
        if sitting.run(person, Variant::TakesLocalFiles, "the playlist", music.as_ref())? && sitting.received_a_local_song() {
            let more = person.choose("\nThat worked from a playlist. Try once more from Spotify's own Local Files list? (y/n)", &["y", "n"])?;
            if more == "y" {
                person.ask("Play the same song from Spotify's Local Files list, on this computer, and press Return.")?;
                sitting.run(person, Variant::TakesLocalFiles, "the Local Files list", music.as_ref())?;
            }
        }
    }

    say("\n=== What this shows ===\n");
    conclusions(&sitting.runs).iter().for_each(|line| say(line));
    say(&format!("\nThe report, with no names in it: {}", report_path().display()));
    Ok(())
}

/// The runs so far, and which device the person said is Markify
#[derive(Default)]
struct Sitting {
    runs: Vec<Findings>,
    markify_id: Option<String>,
}

impl Sitting {
    /// Runs one probe, again if it failed and the person wants to. `false`:
    /// they've had enough.
    fn run(&mut self, person: &mut Person, variant: Variant, from: &str, music: Option<&MusicFolder>) -> Result<bool> {
        loop {
            let options = ListenOptions { variant, at_most: RUN_AT_MOST, steps: steps(variant, from) };
            let (mut findings, failed) = live::listen(person, &options, music)?;
            // Saved before the questions: the person may leave at any of them
            self.runs.push(findings.clone());
            self.save()?;
            let Some(failure) = failed else {
                if findings.ended == Ended::Interrupted {
                    return Ok(false);
                }
                ask_about_rows(person, &mut findings, &mut self.markify_id)?;
                *self.runs.last_mut().expect("just pushed") = findings;
                self.save()?;
                return Ok(true);
            };
            if failure.sign_in_refused {
                say("\nSpotify refused the probe's sign-in, so it needs a new one.");
                live::sign_in(person)?;
            } else if person.choose("\nTry this run again? (y/n)", &["y", "n"])? == "n" {
                return Ok(false);
            }
        }
    }

    fn received_a_local_song(&self) -> bool {
        self.runs.iter().flat_map(|r| &r.songs).any(|s| s.handoff.is_local_file())
    }

    fn save(&self) -> Result<()> {
        save_report(&self.runs, self.markify_id.as_deref())
    }
}

/// One per start of the program, so a later try never replaces an earlier
/// result. Outside the folder with the sign-in, so whoever reads it needn't
/// go there.
pub fn report_path() -> PathBuf {
    static STARTED: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    DIRS.log_dir().join(format!("report-{}.json", STARTED.get_or_init(crate::evidence::now_ms)))
}

pub fn save_report(runs: &[Findings], markify_id: Option<&str>) -> Result<()> {
    let path = report_path();
    let save = || {
        std::fs::create_dir_all(DIRS.log_dir())?;
        kiln_core::fs::write_atomic(&path, format!("{:#}\n", report(runs, markify_id)).as_bytes())
    };
    save().with_context(|| format!("writing {}", path.display()))
}

pub fn steps(variant: Variant, from: &str) -> String {
    let name = variant.device_name();
    match variant {
        Variant::StreamsOnly => format!(
            "In Spotify, click \"Connect to a device\" (bottom right) while the local song plays from {from}.\n\
             \x20 1. Look at the row {name:?}, and at Markify's if it's there. Don't choose either.\n\
             \x20 2. Come back here, type q and press Return."
        ),
        Variant::TakesLocalFiles => format!(
            "In Spotify, click \"Connect to a device\" (bottom right) while the local song plays from {from}.\n\
             \x20 1. Look at the row {name:?}. If you can choose it, do. The music goes silent: the probe makes no sound.\n\
             \x20 2. Give it ten seconds, then pause, resume and seek once each in Spotify.\n\
             \x20 3. Choose \"This computer\" in the same list to take the music back.\n\
             \x20 4. Come back here, type q and press Return."
        ),
    }
}

pub fn ask_about_rows(person: &mut Person, findings: &mut Findings, markify_id: &mut Option<String>) -> Result<()> {
    if !findings.registered {
        return Ok(());
    }
    findings.row = if findings.songs.iter().any(|s| s.handoff.is_local_file()) {
        // It was chosen: Spotify sent the song here
        RowSeen::Selectable
    } else {
        ask_about_row(person, findings.variant.device_name())?
    };
    let others: Vec<(String, String)> = findings.other_devices().map(|d| (d.id.clone(), d.name().to_string())).collect();
    let known = markify_id.as_ref().and_then(|id| others.iter().find(|(other, _)| other == id));
    let markify = match known {
        Some(device) => Some(device.clone()),
        None if others.is_empty() => None,
        // Markify's speaker is named after its computer, or as its owner
        // likes, so only a person can say which one it is
        None => {
            let mut question = "\nWhich of these is Markify?".to_string();
            for (i, (_, name)) in others.iter().enumerate() {
                question += &format!("\n  {}  {name}", i + 1);
            }
            question += "\n  Return  none of them, or not sure";
            let numbers: Vec<String> = (1..=others.len()).map(|n| n.to_string()).chain([String::new()]).collect();
            let answer = person.choose(&question, &numbers.iter().map(String::as_str).collect::<Vec<_>>())?;
            answer.parse::<usize>().ok().map(|n| others[n - 1].clone())
        }
    };
    if let Some((id, name)) = markify {
        findings.markify_row = ask_about_row(person, &name)?;
        *markify_id = Some(id);
    }
    Ok(())
}

fn ask_about_row(person: &mut Person, name: &str) -> Result<RowSeen> {
    let question = format!(
        "\nWhile the local song played on this Mac, how did the row {name:?} look in Spotify's list?\n\
         \x20 s  selectable\n  g  greyed out\n  n  not in the list\n  Return  didn't look"
    );
    Ok(match person.choose(&question, &["s", "g", "n", ""])?.as_str() {
        "s" => RowSeen::Selectable,
        "g" => RowSeen::GreyedOut,
        "n" => RowSeen::NotListed,
        _ => RowSeen::NotSaid,
    })
}

/// `None`: they go on without files, which still shows what Spotify sends
fn choose_music(person: &mut Person) -> Result<Option<MusicFolder>> {
    loop {
        let answer = person.ask(
            "Which folder has the local song? Press Return to choose it in a window,\n\
             drag the folder here and press Return, or type skip. The smaller the folder, the better.",
        )?;
        let folder = match answer.as_str() {
            "skip" => return Ok(None),
            "" => match choose_folder_in_a_window() {
                Some(folder) => folder,
                None => {
                    say("No folder was chosen.\n");
                    continue;
                }
            },
            typed => typed_path(typed),
        };
        match MusicFolder::read(&folder) {
            Ok(music) => {
                say(&format!("{} songs here can be played by the probe; {} can't.", music.files.len(), music.left_out.len()));
                for file in music.files.iter().take(3) {
                    say(&format!("  {} – {}", file.title, if file.artist.is_empty() { "no artist" } else { &file.artist }));
                }
                if music.files.len() > 3 {
                    say(&format!("  … and {} more", music.files.len() - 3));
                }
                for (path, why) in music.left_out.iter().take(5) {
                    say(&format!("  {}: {why}", path.display()));
                }
                if !music.files.is_empty() || person.choose("Go on anyway? What Spotify sends will show, but no file can be decoded. (y/n)", &["y", "n"])? == "y" {
                    return Ok(Some(music));
                }
            }
            Err(e) => say(&format!("{e:#}\n")),
        }
    }
}

/// macOS's own folder window. It only gives a path back.
fn choose_folder_in_a_window() -> Option<PathBuf> {
    let script = r#"POSIX path of (choose folder with prompt "Choose the folder with your local song")"#;
    let chosen = std::process::Command::new("/usr/bin/osascript").args(["-e", script]).stderr(std::process::Stdio::null()).output().ok()?;
    let path = String::from_utf8(chosen.stdout).ok()?;
    let path = path.strip_suffix('\n').unwrap_or(&path);
    (chosen.status.success() && !path.is_empty()).then(|| PathBuf::from(path))
}

/// A path as typed, or as Terminal writes one that's dragged in
/// (`/My\ Music/a\ \&\ b`)
fn typed_path(typed: &str) -> PathBuf {
    let typed = typed.trim();
    for quote in ['\'', '"'] {
        if let Some(inside) = typed.strip_prefix(quote).and_then(|t| t.strip_suffix(quote)) {
            return PathBuf::from(inside);
        }
    }
    let mut path = String::new();
    let mut letters = typed.chars();
    while let Some(letter) = letters.next() {
        path.extend(if letter == '\\' { letters.next() } else { Some(letter) });
    }
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => Path::new(&home).join(rest),
        _ => PathBuf::from(path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use librespot_protocol::connect::{Capabilities, Cluster, DeviceInfo};
    use protobuf::MessageField;

    #[test]
    fn dragged_and_typed_paths_are_read() {
        for (typed, path) in [
            (r"/Users/me/My\ Music/a\ \&\ b ", "/Users/me/My Music/a & b"),
            ("'/Users/me/My Music'", "/Users/me/My Music"),
            ("/plain", "/plain"),
        ] {
            assert_eq!(typed_path(typed), PathBuf::from(path));
        }
        assert_eq!(typed_path("~/Music"), Path::new(&std::env::var("HOME").unwrap()).join("Music"));
    }

    fn cluster(devices: &[(&str, &str)]) -> Cluster {
        let device = |(id, name): &(&str, &str)| {
            let capabilities = MessageField::some(Capabilities { can_be_player: true, ..Default::default() });
            (id.to_string(), DeviceInfo { device_id: id.to_string(), name: name.to_string(), can_play: true, capabilities, ..Default::default() })
        };
        Cluster { device: devices.iter().map(device).collect(), ..Default::default() }
    }

    fn run_with(variant: Variant, devices: &[(&str, &str)]) -> Findings {
        let mut findings = Findings { own_id: "own".into(), registered: true, ..Findings::new(variant) };
        findings.see(&cluster(devices));
        findings
    }

    /// The speaker is named after its computer and can be renamed at any time
    #[test]
    fn markify_is_the_device_the_person_picks_whatever_its_called() {
        let mut markify = None;
        let mut control = run_with(Variant::StreamsOnly, &[("own", "Probe: control"), ("m", "Kitchen iMac"), ("s", "Zoe's MacBook")]);
        // Greyed-out probe, device 1 is Markify, greyed out as well
        ask_about_rows(&mut Person::scripted(&["g", "7", "1", "g"]), &mut control, &mut markify).unwrap();
        assert_eq!((control.row, control.markify_row, markify.as_deref()), (RowSeen::GreyedOut, RowSeen::GreyedOut, Some("m")));

        // Renamed before the second run: the same device, so it isn't asked again
        let mut local = run_with(Variant::TakesLocalFiles, &[("own", "Probe: local files"), ("m", "Attic"), ("s", "Zoe's MacBook")]);
        ask_about_rows(&mut Person::scripted(&["s", "g"]), &mut local, &mut markify).unwrap();
        assert_eq!(local.markify_row, RowSeen::GreyedOut);

        let told = report(&[control, local], markify.as_deref());
        for run in 0..2 {
            let devices = told["runs"][run]["devices"].as_array().unwrap();
            let is_markify: Vec<_> = devices.iter().filter(|d| d["device"] == "markify").collect();
            assert_eq!(is_markify.len(), 1);
            assert_eq!(is_markify[0]["was_renamed"], true);
            assert!(devices.iter().any(|d| d["device"] == "device-1" && d["was_renamed"] == false));
        }
        assert!(told["conclusions"][0].as_str().unwrap().contains("listing audio/local is what makes a device selectable"));
        let text = told.to_string();
        for name in ["Kitchen", "Attic", "Zoe"] {
            assert!(!text.contains(name), "{name} is in the report");
        }
    }

    #[test]
    fn a_device_nobody_picks_isnt_called_markify() {
        let mut markify = None;
        let mut run = run_with(Variant::StreamsOnly, &[("own", "Probe: control"), ("x", "Markify")]);
        ask_about_rows(&mut Person::scripted(&["", ""]), &mut run, &mut markify).unwrap();
        assert_eq!((markify, run.markify_row), (None, RowSeen::NotSaid));
    }

    #[test]
    fn leaving_at_a_question_is_an_error_not_an_answer() {
        let mut run = run_with(Variant::StreamsOnly, &[("own", "Probe: control")]);
        assert!(ask_about_rows(&mut Person::scripted(&[]), &mut run, &mut None).is_err());
        assert_eq!(run.row, RowSeen::NotSaid);
    }
}

//! `markify-cli playback <setup | status | update>`: Spotify Soloist as the
//! playback engine.
//!
//! `setup` is for the owner, once, at the Mac:
//!
//! 1. gets Soloist from Spotify (unless it's already here) and checks the
//!    build hasn't expired;
//! 2. asks for the Soloist API key (typed hidden) and keeps it in the
//!    Keychain;
//! 3. starts Soloist at volume 0, under this Mac's speaker name;
//! 4. waits while the owner picks that name in a Spotify app's device
//!    picker (the one-time pairing);
//! 5. plays 5 seconds at volume 0 and checks the position moved;
//! 6. says how to hear it.
//!
//! The macOS system volume and output device are never changed; step 5
//! checks the system volume before and after and says if Soloist touched it.

use anyhow::{bail, Result};
use markify_core::engine::{self, SoloistSetup};
use markify_core::player::{BackendEvent, Command, Player};
use markify_core::soloist::backend::{Endpoint, SoloistBackend, SoloistOptions};
use markify_core::soloist::process::{self, Health, ProcessConfig, Supervisor};
use markify_core::soloist::protocol::{Cmd, Event};
use markify_core::soloist::{self as so, keychain, SpeakerName};
use std::io::Write;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A catalog track for the check (Radiohead, "Creep")
const CHECK_TRACK: &str = "spotify:track:70LcF31zb1H0PyJoS1Sx1r";
const PAIR_WAIT: Duration = Duration::from_secs(300);

pub fn run(args: &[String]) -> Result<()> {
    match args.first().map(String::as_str) {
        Some("setup") => setup(args.iter().any(|a| a == "--new-key")),
        Some("status") => status(),
        Some("update") => update(),
        Some("forget-key") => {
            keychain::delete()?;
            println!("Removed the Soloist API key from the Keychain.");
            Ok(())
        }
        _ => bail!("usage: markify-cli playback <setup [--new-key] | status | update | forget-key>"),
    }
}

fn step(n: usize, what: &str) {
    println!("\n{n}. {what}");
}

/// Read a line without echoing it (for the API key)
fn read_hidden(prompt: &str) -> Result<String> {
    print!("{prompt}");
    std::io::stdout().flush()?;
    let fd = libc::STDIN_FILENO;
    let mut term: libc::termios = unsafe { std::mem::zeroed() };
    let tty = unsafe { libc::tcgetattr(fd, &mut term) } == 0;
    let original = term;
    if tty {
        term.c_lflag &= !libc::ECHO;
        term.c_lflag |= libc::ECHONL;
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &term) };
    }
    let mut line = String::new();
    let read = std::io::stdin().read_line(&mut line);
    if tty {
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &original) };
    }
    read?;
    Ok(line.trim().to_string())
}

fn ask_key() -> Result<()> {
    println!("   Generate a key at {} (sign in with your Premium account),", so::KEY_PAGE);
    println!("   then paste it here. It's typed hidden and kept in your Keychain only.");
    for _ in 0..3 {
        let key = read_hidden("   API key: ")?;
        if key.is_empty() {
            println!("   Nothing pasted; try again.");
            continue;
        }
        match keychain::set(&key) {
            Ok(()) => {
                println!("   Saved to the Keychain ({}).", keychain::SERVICE);
                return Ok(());
            }
            Err(e) => println!("   {e}"),
        }
    }
    bail!("no API key saved")
}

/// The macOS output volume (0-100), read only
fn system_volume() -> Option<u32> {
    let out =
        std::process::Command::new("osascript").args(["-e", "output volume of (get volume settings)"]).output().ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

fn binary_or_download() -> Result<std::path::PathBuf> {
    if let Some(bin) = so::find_binary() {
        return Ok(bin);
    }
    println!("   Downloading Spotify Soloist from Spotify ({})...", so::DOWNLOAD_URL);
    let bin = process::install_official(&so::home())?;
    println!("   Installed at {}", bin.display());
    Ok(bin)
}

fn check_version(bin: &std::path::Path) -> Result<()> {
    process::verify_signature(bin)?;
    println!("   Signed by Spotify (team {}).", process::SPOTIFY_TEAM);
    let v = process::version(bin)?;
    let left = v.days_left(process::today());
    println!("   {}", v.text);
    match left {
        Some(d) if d <= 0 => bail!("this build has expired; run `markify-cli playback update`"),
        Some(d) if d < 14 => println!("   It expires in {d} days: `markify-cli playback update` gets the new one."),
        Some(d) => println!("   Good for {d} more days."),
        None => {}
    }
    Ok(())
}

/// Watch Soloist's events on our own connection while pairing
fn watch(port: u16) -> (Receiver<Event>, std::sync::mpsc::Sender<Cmd>, Arc<AtomicBool>) {
    let (etx, erx) = channel();
    let (ctx, crx) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    std::thread::spawn(move || {
        let _ = so::client::run(port, &crx, &s, &mut |e| drop(etx.send(e)));
    });
    (erx, ctx, stop)
}

fn setup(new_key: bool) -> Result<()> {
    println!("Setting up playback through Spotify Soloist (Spotify's official player).");

    step(1, "Spotify Soloist");
    let bin = binary_or_download()?;
    check_version(&bin)?;

    step(2, "API key");
    if new_key || keychain::get().is_none() {
        ask_key()?;
    } else {
        println!("   Using the key already in your Keychain (`--new-key` replaces it).");
    }

    step(3, "Starting Soloist at volume 0");
    let volume_before = system_volume();
    let sup = Supervisor::start(ProcessConfig::markify(bin));
    let mut health = sup.wait_ready(Duration::from_secs(30));
    if let Health::NeedsKey(why) = &health {
        println!("   {why}");
        ask_key()?;
        sup.retry();
        health = sup.wait_ready(Duration::from_secs(30));
    }
    let Health::Running { port, .. } = health else {
        for line in sup.recent_log().iter().rev().take(8).rev() {
            println!("   soloist: {line}");
        }
        bail!("{}", health.message());
    };
    if let Some(days) = sup.expires_in_days() {
        println!("   Running (this build expires in {days} days).");
    } else {
        println!("   Running.");
    }

    step(4, "Pairing");
    let (events, cmds, stop) = watch(port);
    let _ = cmds.send(Cmd::GetAuthState);
    let _ = cmds.send(Cmd::SetVolume { volume: 0 });
    let mut logged_in = false;
    let mut told = false;
    let until = Instant::now() + PAIR_WAIT;
    while Instant::now() < until && !logged_in {
        match events.recv_timeout(Duration::from_millis(500)) {
            Ok(Event::AuthState { logged_in: true, .. }) => logged_in = true,
            Ok(Event::AuthState { logged_in: false, .. }) | Err(_) if !told => {
                told = true;
                println!("   In the Spotify app (phone or this Mac, same network), open the device picker");
                println!("   (\"Connect to a device\") and choose \"{}\". Only needed once.", sup.speaker_name());
                println!("   Choosing it moves what's playing to Markify, at volume 0. Waiting up to 5 minutes...");
            }
            _ => {}
        }
    }
    if !logged_in {
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        sup.shutdown();
        bail!("\"{}\" wasn't chosen in the Spotify app within 5 minutes; run setup again when ready", sup.speaker_name());
    }
    let _ = cmds.send(Cmd::SetVolume { volume: 0 });
    let _ = cmds.send(Cmd::Pause);
    let _ = std::fs::write(engine::paired_marker(), b"");
    println!("   Paired. Soloist keeps the session in its own data folder from now on.");
    stop.store(true, std::sync::atomic::Ordering::Relaxed);

    step(5, "Playing 5 seconds at volume 0");
    let started = Instant::now();
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let tap_log = log.clone();
    let player_sup = sup.clone();
    let player = Player::start(
        move |sink| {
            let options = SoloistOptions {
                endpoint: Endpoint::Supervised(player_sup),
                silent: true,
                volume: 0.0,
                tap: Some(Arc::new(move |e: &BackendEvent| {
                    println!("   [{:>5.2}s] {e:?}", started.elapsed().as_secs_f32());
                    tap_log.lock().unwrap().push(e.clone());
                })),
                sign_in_grace_ms: markify_core::soloist::tracker::SIGN_IN_GRACE_MS,
                device_id: None,
            };
            Box::new(SoloistBackend::new(options, sink))
        },
        || {},
    );
    let track = markify_core::Track {
        uri: CHECK_TRACK.into(),
        name: "Creep".into(),
        artists: vec![],
        album: markify_core::AlbumRef { uri: String::new(), name: String::new(), art: markify_core::Art::None, artists: Vec::new() },
        duration_ms: 238_000,
        explicit: false,
        track_number: 2,
        disc_number: 1,
        playable: true,
    };
    player.send(Command::Volume(0.0));
    player.send(Command::PlayContext { context_uri: None, tracks: vec![track], index: 0 });
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut playing_since = None;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        let s = player.state();
        if let Some(e) = &s.error {
            player.send(Command::Shutdown);
            std::thread::sleep(Duration::from_millis(300));
            sup.shutdown();
            bail!("playback failed: {e}");
        }
        if s.playing && log.lock().unwrap().iter().any(|e| matches!(e, BackendEvent::Playing { .. })) {
            let since = *playing_since.get_or_insert_with(|| (Instant::now(), s.position_ms()));
            if since.0.elapsed() >= Duration::from_secs(5) {
                break;
            }
        }
    }
    let s = player.state();
    let moved = playing_since.map(|(_, at)| s.position_ms().saturating_sub(at)).unwrap_or(0);
    player.send(Command::Pause);
    std::thread::sleep(Duration::from_millis(500));
    player.send(Command::Shutdown);
    std::thread::sleep(Duration::from_millis(500));
    sup.shutdown();
    let volume_after = system_volume();
    if volume_before != volume_after {
        println!("   Note: the macOS output volume went from {volume_before:?} to {volume_after:?} during the check.");
        println!("   Soloist may set the system volume; Markify won't send it volume changes until that's clear.");
    }
    if moved < 3_000 {
        bail!("Soloist didn't play: the position moved {moved} ms in 5 s");
    }
    println!("   Played: the position moved {:.1} s in 5 s, at volume 0.", moved as f64 / 1000.);

    step(6, "Done");
    println!("   Playback is set up. To hear it:");
    println!("     MARKIFY_AUDIO=1 cargo run -p markify-cli -- play {CHECK_TRACK} --seconds 15 --volume 40");
    Ok(())
}

fn status() -> Result<()> {
    let setup = SoloistSetup::read();
    match &setup.binary {
        Some(bin) => {
            println!("soloist:  {}", bin.display());
            // The signature first: nothing unsigned is ever run, not even --version
            match process::verify_signature(bin) {
                Ok(()) => {
                    println!("signed:   by Spotify (team {})", process::SPOTIFY_TEAM);
                    match process::version(bin) {
                        Ok(v) => {
                            let left =
                                v.days_left(process::today()).map(|d| format!(", {d} days left")).unwrap_or_default();
                            println!("version:  {}{left}", v.text);
                        }
                        Err(e) => println!("version:  {e:#}"),
                    }
                }
                Err(e) => println!("signed:   NO, so it isn't run: {e:#}"),
            }
        }
        None => println!("soloist:  not installed (`markify-cli playback setup` gets it)"),
    }
    println!("api key:  {}", if setup.has_key { "in the Keychain" } else { "not set" });
    println!("speaker:  {}", describe_speaker_name(&setup.speaker_name));
    println!("paired:   {}", if setup.paired { "yes" } else { "not yet" });
    for (i, s) in setup.steps().iter().enumerate() {
        println!("  {} {}. {}", if s.done { "✓" } else { "·" }, i + 1, s.title);
    }
    Ok(())
}

/// `name` is the one kept for the speaker. A Soloist that's running may still
/// have another: it takes a new name only as it starts, and this can't ask it.
fn describe_speaker_name(name: &SpeakerName) -> String {
    format!("\"{name}\", from Soloist's next start if it was just renamed")
}

fn update() -> Result<()> {
    println!("Downloading the current Soloist build from Spotify...");
    let bin = process::install_official(&so::home())?;
    check_version(&bin)?;
    println!("Installed at {}. Markify uses it from the next start.", bin.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kept name, not said to be the one Spotify shows already
    #[test]
    fn a_kept_name_isnt_called_the_one_spotify_shows() {
        let said = describe_speaker_name(&SpeakerName::new("Den").unwrap());
        assert!(said.starts_with("\"Den\"") && said.contains("next start") && !said.contains("Spotify"), "{said}");
    }
}

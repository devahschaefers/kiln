//! `markify-cli play <uri> [--seconds N] [--volume 0-100] [--exercise] [--force]`
//!
//! Plays a track, album, playlist or Liked Songs through the live player
//! and logs every player event. Silent (the null sink) unless
//! `MARKIFY_AUDIO=1`; then the real output device plays at `--volume`
//! (0 unless given). `--exercise` pauses, resumes, seeks and skips on a
//! fixed schedule to show each produces the right events.
//!
//! It won't start if the owner played something in the last few minutes
//! (they may be listening on another device) unless `--force`.

use crate::mmss;
use anyhow::{anyhow, bail, Result};
use markify_core::api::Live;
use markify_core::live_player::{self, LiveConfig, Output};
use markify_core::player::{BackendEvent, Command};
use markify_core::{uri_kind, Source, Track, UriKind};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// Don't play if the owner played anything this recently
const OWNER_ACTIVE_WITHIN: Duration = Duration::from_secs(10 * 60);

struct Args {
    uri: String,
    seconds: f64,
    volume: Option<f32>,
    exercise: bool,
    force: bool,
}

fn parse(args: &[String]) -> Result<Args> {
    let mut out = Args { uri: String::new(), seconds: 10., volume: None, exercise: false, force: false };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--seconds" => out.seconds = it.next().ok_or_else(|| anyhow!("--seconds needs a number"))?.parse()?,
            "--volume" => {
                let v: f32 = it.next().ok_or_else(|| anyhow!("--volume needs 0-100"))?.parse()?;
                out.volume = Some((v / 100.).clamp(0., 1.));
            }
            "--exercise" => out.exercise = true,
            "--force" => out.force = true,
            other if other.starts_with("spotify:") => out.uri = other.to_string(),
            other => bail!("unexpected argument {other}"),
        }
    }
    if out.uri.is_empty() {
        bail!("play needs a spotify: URI");
    }
    if out.exercise && out.seconds < 10. {
        out.seconds = 10.;
    }
    Ok(out)
}

/// What to play for a URI
fn tracks_for(live: &Live, uri: &str) -> Result<(Option<String>, Vec<Track>)> {
    Ok(match uri_kind(uri) {
        UriKind::Track => (None, live.metadata().tracks(&[uri.to_string()])?),
        UriKind::Album => (Some(uri.to_string()), live.album(uri)?.tracks),
        UriKind::Playlist | UriKind::Collection => (Some(uri.to_string()), live.playlist(uri)?.tracks),
        _ => bail!("can't play {uri}"),
    })
}

/// How long ago the owner last played anything (per Spotify's history)
fn owner_last_played(live: &Live) -> Result<Option<Duration>> {
    let now_ms = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?.as_millis() as i64;
    Ok(live
        .recent_contexts()?
        .iter()
        .map(|c| c.played_at_ms)
        .max()
        .map(|at| Duration::from_millis(now_ms.saturating_sub(at).max(0) as u64)))
}

fn describe(e: &BackendEvent) -> String {
    match e {
        BackendEvent::Loading { uri } => format!("loading      {uri}"),
        BackendEvent::Playing { uri, position_ms } => format!("playing      {uri} at {}", mmss(*position_ms as u64)),
        BackendEvent::Paused { uri, position_ms } => format!("paused       {uri} at {}", mmss(*position_ms as u64)),
        BackendEvent::Position { uri, position_ms } => format!("position     {uri} {}", mmss(*position_ms as u64)),
        BackendEvent::EndingSoon { uri } => format!("ending soon  {uri} (preloading the next)"),
        BackendEvent::EndOfTrack { uri } => format!("ended        {uri}"),
        BackendEvent::Unavailable { uri } => format!("unavailable  {uri}"),
        BackendEvent::Error(e) => format!("error        {e}"),
    }
}

pub fn run(live: &Live, args: &[String]) -> Result<()> {
    let args = parse(args)?;
    if !live.session().is_premium() {
        bail!("streaming needs Premium");
    }
    if let Some(ago) = owner_last_played(live)? {
        if ago < OWNER_ACTIVE_WITHIN && !args.force {
            bail!(
                "the owner played something {} min ago and may be listening; not starting (pass --force to play anyway)",
                ago.as_secs() / 60
            );
        }
    }
    let (context, tracks) = tracks_for(live, &args.uri)?;
    if tracks.is_empty() {
        bail!("nothing playable in {}", args.uri);
    }
    let output = Output::from_env();
    // Real audio starts at 0 unless asked for; the null sink doesn't care
    let volume = match output {
        Output::Device => args.volume.unwrap_or(0.),
        Output::Null => args.volume.unwrap_or(0.7),
    };
    println!(
        "output: {}  volume: {:.0}%  tracks: {}  for {:.0}s{}",
        if output == Output::Device { "default device (MARKIFY_AUDIO=1)" } else { "null sink (silent)" },
        volume * 100.,
        tracks.len(),
        args.seconds,
        if args.exercise { "  (exercise: pause, resume, seek, next)" } else { "" }
    );
    let started = Instant::now();
    let tap: live_player::EventTap = Arc::new(move |e: &BackendEvent| {
        println!("[{:>6.2}s] {}", started.elapsed().as_secs_f32(), describe(e));
    });
    let config = LiveConfig { output, volume, tap: Some(tap), ..Default::default() };
    let (player, stats) = live_player::start(live.session(), config, || {});
    player.send(Command::Volume(volume));
    player.send(Command::PlayContext { context_uri: context, tracks, index: 0 });

    let say = |what: &str| println!("[{:>6.2}s] > {what}", started.elapsed().as_secs_f32());
    let mut script: Vec<(f64, &str, Command)> = if args.exercise {
        vec![
            (3.0, "pause", Command::Pause),
            (4.5, "play", Command::Play),
            (6.0, "seek to 1:00", Command::Seek(60_000)),
            (8.0, "next", Command::Next),
        ]
    } else {
        Vec::new()
    };
    script.reverse();
    while started.elapsed().as_secs_f64() < args.seconds {
        std::thread::sleep(Duration::from_millis(50));
        // A failed play won't recover by waiting: stop now
        if let Some(e) = player.state().error {
            say(&format!("stopping early: {}", e.split('.').next().unwrap_or(&e)));
            break;
        }
        if script.last().is_some_and(|(at, _, _)| started.elapsed().as_secs_f64() >= *at) {
            let (_, what, cmd) = script.pop().expect("checked");
            say(what);
            player.send(cmd);
        }
    }
    let s = player.state();
    player.send(Command::Stop);
    player.send(Command::Shutdown);
    std::thread::sleep(Duration::from_millis(300));

    println!("---");
    match &s.track {
        Some(t) => println!(
            "now: {} — {}  at {} of {}",
            t.name,
            t.artist_names(),
            mmss(s.position_ms() as u64),
            mmss(t.duration_ms)
        ),
        None => println!("now: nothing"),
    }
    if let Some(e) = &s.error {
        println!("player error: {e}");
    }
    let kind = *stats.kind.lock().unwrap_or_else(|e| e.into_inner());
    let (audio, running) = (stats.audio_seconds(), stats.running_seconds());
    println!(
        "sink: {kind}, opened: {}, starts: {}, audio taken: {audio:.2}s over {running:.2}s running ({:.0}% of real time), peak sample: {:.4}",
        stats.opened.load(Ordering::Relaxed),
        stats.starts.load(Ordering::Relaxed),
        if running > 0. { 100. * audio / running } else { 0. },
        stats.peak(),
    );
    if let Some(e) = stats.open_error.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        println!("device: {e}");
    }
    match s.error {
        Some(e) => bail!("playback failed: {e}"),
        None if stats.frames.load(Ordering::Relaxed) == 0 => bail!("no audio reached the sink"),
        None => Ok(()),
    }
}

//! The live half: puts the probe on the owner's Spotify account as a
//! Connect device and records what Spotify does with it. **Never run by an
//! agent**: every entry point needs a [`Person`] at a terminal, and asks
//! them to type a word first.
//!
//! It keeps its own sign-in, in its own folder. It never reads Markify's
//! credentials, writes to a playlist or library, starts or moves playback
//! on another device, or makes a sound.

use crate::announcement::{self, Variant};
use crate::cluster_facts;
use crate::evidence::{now_ms, EvidenceLog};
use crate::findings::{Ended, Findings, ReceivedSong};
use crate::music_folder::MusicFolder;
use crate::person::{say, Input, Person};
use crate::receiver::{PlayerAction, Receiver};
use crate::silent_player::SilentPlayer;
use anyhow::{anyhow, bail, Context, Result};
use futures_util::StreamExt;
use kiln_core::dirs::AppDirs;
use librespot_core::authentication::Credentials;
use librespot_core::cache::Cache;
use librespot_core::config::SessionConfig;
use librespot_core::dealer::manager::Reply;
use librespot_core::dealer::protocol::{Message as DealerMessage, PayloadValue};
use librespot_core::error::ErrorKind;
use librespot_core::Session;
use librespot_playback::player::{PlayerEvent, PlayerEventChannel};
use librespot_protocol::connect as pb;
use protobuf::Message;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

pub const DIRS: AppDirs = AppDirs::new("local-files-probe");
/// Where Spotify's sign-in page returns to; the one librespot's own
/// sign-in uses for this client
const SIGN_IN_RETURNS_TO: &str = "http://127.0.0.1:5588/login";
/// How long the browser half of a sign-in may take
const SIGN_IN_PATIENCE: Duration = Duration::from_secs(5 * 60);
/// librespot's requests have no time limit of their own
const REQUEST_PATIENCE: Duration = Duration::from_secs(30);

/// Commands librespot's dealer couldn't parse. It only logs them, so
/// [`Logger`] counts the log lines.
static UNREADABLE_COMMANDS: AtomicUsize = AtomicUsize::new(0);

struct Logger(env_logger::Logger);

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        self.0.enabled(metadata)
    }

    fn log(&self, record: &log::Record) {
        if record.target().starts_with("librespot_core::dealer") && record.args().to_string().starts_with("request payload handling failed") {
            UNREADABLE_COMMANDS.fetch_add(1, Ordering::Relaxed);
        }
        self.0.log(record);
    }

    fn flush(&self) {
        self.0.flush();
    }
}

/// Warnings only, whatever `RUST_LOG` says: librespot's trace log prints
/// tokens
fn start_logging() {
    let logger = env_logger::Builder::new().filter_level(log::LevelFilter::Warn).build();
    if log::set_boxed_logger(Box::new(Logger(logger))).is_ok() {
        log::set_max_level(log::LevelFilter::Warn);
    }
}

/// Something Spotify was asked for and didn't give
#[derive(Debug)]
pub struct Failure {
    /// What was being done: in the shared report, so it names nothing
    pub doing: &'static str,
    /// Spotify said no to the kept sign-in
    pub sign_in_refused: bool,
    detail: String,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} failed: {}", self.doing, self.detail)
    }
}

impl std::error::Error for Failure {}

fn failure(doing: &'static str, detail: impl ToString) -> Failure {
    Failure { doing, sign_in_refused: false, detail: detail.to_string() }
}

async fn ask_spotify<T>(doing: &'static str, request: impl Future<Output = Result<T, librespot_core::Error>>) -> Result<T, Failure> {
    match tokio::time::timeout(REQUEST_PATIENCE, request).await {
        Ok(Ok(answer)) => Ok(answer),
        Ok(Err(e)) => Err(failure(doing, e)),
        Err(_) => Err(failure(doing, format!("no answer in {} s", REQUEST_PATIENCE.as_secs()))),
    }
}

fn private_home() -> Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let home = DIRS.data_dir();
    std::fs::create_dir_all(&home).with_context(|| format!("creating {}", home.display()))?;
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700))?;
    Ok(home)
}

/// Random, made once: the device ids come from it
fn install_seed(home: &Path) -> Result<String> {
    let file = home.join("install-seed");
    if let Ok(seed) = std::fs::read_to_string(&file) {
        if !seed.trim().is_empty() {
            return Ok(seed.trim().to_string());
        }
    }
    // librespot's default device id is a fresh random UUID
    let seed = SessionConfig::default().device_id;
    std::fs::write(&file, &seed)?;
    Ok(seed)
}

fn open_session(home: &Path, variant: Variant) -> Result<(Session, Cache)> {
    let cache = Cache::new(Some(home), None, None, None).map_err(|e| anyhow!("opening {}: {e}", home.display()))?;
    let config = SessionConfig { device_id: announcement::device_id(&install_seed(home)?, variant), ..Default::default() };
    Ok((Session::new(config, Some(cache.clone())), cache))
}

/// There is a kept sign-in; Spotify may still refuse it
pub fn has_sign_in() -> bool {
    DIRS.data_dir().join("credentials.json").is_file()
}

pub fn sign_in(person: &mut Person) -> Result<()> {
    person.consent(
        "This opens Spotify's sign-in page in your browser and keeps the probe's own sign-in, apart from Markify's.\n\
         Use the same account as your Spotify app. The page names the client librespot uses (Spotify's own desktop app), not the probe.",
        "sign in",
    )?;
    start_logging();
    let home = private_home()?;
    let runtime = runtime()?;
    let signed_in = runtime.block_on(async {
        let (session, cache) = open_session(&home, Variant::TakesLocalFiles)?;
        let client = librespot_oauth::OAuthClientBuilder::new(&session.client_id(), SIGN_IN_RETURNS_TO, vec!["streaming"])
            .open_in_browser()
            .with_custom_message("Signed in. Go back to the terminal.")
            .build()
            .map_err(|e| anyhow!("preparing the sign-in: {e}"))?;
        // It waits for the browser on a thread
        let browser = tokio::task::spawn_blocking(move || client.get_access_token());
        let token = tokio::select! {
            token = browser => token?.map_err(|e| anyhow!("signing in: {e}"))?,
            _ = stop_asked(person) => bail!("stopped"),
            _ = tokio::time::sleep(SIGN_IN_PATIENCE) => bail!("nothing came back from the browser in {} min", SIGN_IN_PATIENCE.as_secs() / 60),
        };
        let credentials = Credentials::with_access_token(token.access_token);
        ask_spotify("signing in", session.connect(credentials, true)).await?;
        session.shutdown();
        if cache.credentials().is_none() {
            bail!("Spotify accepted the sign-in, but it couldn't be kept in {}", home.display());
        }
        say("Signed in. `local-files-probe forget` removes it.");
        Ok(())
    });
    // The browser thread may still be waiting; don't wait for it
    runtime.shutdown_background();
    signed_in
}

async fn stop_asked(person: &mut Person) {
    while person.next().await != Input::Stop {}
}

/// Deletes the sign-in and the device ids; the evidence stays
pub fn forget() -> Result<()> {
    let home = DIRS.data_dir();
    for name in ["credentials.json", "install-seed"] {
        match std::fs::remove_file(home.join(name)) {
            Ok(()) => println!("removed {}", home.join(name).display()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("removing {name}")),
        }
    }
    println!("Evidence logs, if any, are still in {}", home.display());
    Ok(())
}

pub struct ListenOptions {
    pub variant: Variant,
    pub at_most: Duration,
    /// What to do in Spotify, shown once the device is there
    pub steps: String,
}

/// One run, until the person ends it. `Err`: it never started. What went
/// wrong after that is in the findings and the second value.
pub fn listen(person: &mut Person, options: &ListenOptions, music: Option<&MusicFolder>) -> Result<(Findings, Option<Failure>)> {
    person.consent(
        &format!(
            "This adds a device named {:?} to your Spotify account until you stop it (at most {} min).\n\
             It is silent. If you choose it in Spotify, playback moves to it, so your music stops on the other device.",
            options.variant.device_name(),
            options.at_most.as_secs() / 60
        ),
        "register",
    )?;
    start_logging();
    let home = private_home()?;
    let mut log = EvidenceLog::create(&home)?;
    let mut findings = Findings::new(options.variant);
    let unreadable_before = UNREADABLE_COMMANDS.load(Ordering::Relaxed);
    let runtime = runtime()?;
    let ended = runtime.block_on(run(&home, options, music, person, &mut log, &mut findings));
    runtime.shutdown_background();
    findings.unreadable_commands = UNREADABLE_COMMANDS.load(Ordering::Relaxed) - unreadable_before;
    let failed = match ended {
        Ok(ended) => {
            findings.ended = ended;
            None
        }
        Err(e) => {
            findings.ended = Ended::Failed(e.doing);
            log.note(format!("stopped by an error: {e}"));
            Some(e)
        }
    };
    say(&format!("The private log, with names, is {}", log.path.display()));
    Ok((findings, failed))
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?)
}

/// The file decoding now, and which of the received songs it is
struct NowDecoding {
    song: usize,
    player: SilentPlayer,
    events: PlayerEventChannel,
}

async fn run(
    home: &Path,
    options: &ListenOptions,
    music: Option<&MusicFolder>,
    person: &mut Person,
    log: &mut EvidenceLog,
    findings: &mut Findings,
) -> Result<Ended, Failure> {
    let (session, cache) = open_session(home, options.variant).map_err(|e| failure("opening the probe's folder", format!("{e:#}")))?;
    let Some(credentials) = cache.credentials() else {
        return Err(Failure { sign_in_refused: true, ..failure("signing in", "there's no sign-in; run `local-files-probe sign-in` first") });
    };
    findings.own_id = session.device_id().to_string();

    // Everything listens before the session connects (as librespot-connect does)
    let listening = |e: librespot_core::Error| failure("listening for Spotify's messages", e);
    let dealer = session.dealer();
    let mut connection_ids = dealer
        .listen_for("hm://pusher/v1/connections/", |m: DealerMessage| {
            m.headers.get("Spotify-Connection-Id").cloned().ok_or_else(|| librespot_core::Error::invalid_argument("no connection id"))
        })
        .map_err(listening)?;
    let mut clusters = dealer
        .listen_for("hm://connect-state/v1/cluster", |m: DealerMessage| match m.payload {
            PayloadValue::Raw(bytes) => pb::ClusterUpdate::parse_from_bytes(&bytes).map_err(librespot_core::Error::invalid_argument),
            _ => Err(librespot_core::Error::invalid_argument("a cluster update that isn't protobuf")),
        })
        .map_err(listening)?;
    let mut commands = dealer.handle_for("hm://connect-state/v1/player/command").map_err(listening)?;

    let connecting = async {
        ask_spotify("getting a client token", session.spclient().client_token()).await?;
        match tokio::time::timeout(REQUEST_PATIENCE, session.connect(credentials, true)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(Failure { sign_in_refused: e.kind == ErrorKind::PermissionDenied, ..failure("signing in", e) }),
            Err(_) => return Err(failure("signing in", "no answer")),
        }
        ask_spotify("getting an access token", session.login5().auth_token()).await?;
        ask_spotify("opening the push channel", dealer.start()).await
    };
    say("Connecting…");
    tokio::select! {
        connected = connecting => connected?,
        _ = stop_asked(person) => {
            session.shutdown();
            return Ok(Ended::Interrupted);
        }
    }

    let device = announcement::device_info(options.variant, session.device_id(), &session.client_id());
    let mut receiver = Receiver::new(device, session.session_id(), music.cloned());
    let mut decoding: Option<NowDecoding> = None;
    // Spotify has shown this device as the active one since the last handoff.
    // Until then, "another device is active" is only old news.
    let mut shown_active = false;
    let mut last_facts = Vec::new();

    let deadline = tokio::time::sleep(options.at_most);
    let first_connection = tokio::time::sleep(REQUEST_PATIENCE);
    tokio::pin!(deadline, first_connection);
    let mut check = tokio::time::interval(Duration::from_secs(1));

    let ended: Result<Ended, Failure> = loop {
        let mut news = News::Nothing;
        let mut seen: Option<pb::Cluster> = None;
        tokio::select! {
            id = connection_ids.next() => match id {
                Some(Ok(id)) => {
                    session.set_connection_id(&id);
                    let request = receiver.put_state(pb::PutStateReason::NEW_DEVICE, now_ms());
                    match ask_spotify("registering the device", session.spclient().put_connect_state_request(&request)).await {
                        Ok(answer) => {
                            log.note(format!("registered as {:?}", options.variant.device_name()));
                            seen = pb::Cluster::parse_from_bytes(&answer).ok();
                            // Again after every reconnection, but shown once
                            if !findings.registered {
                                findings.registered = true;
                                say(&format!("\n{}\n\nAnything else you type is logged as your note.\n", options.steps));
                            }
                        }
                        Err(e) => break Err(e),
                    }
                }
                Some(Err(e)) => log.note(format!("a connection message couldn't be read: {e}")),
                None => break Err(failure("listening for Spotify's messages", "the push channel closed")),
            },
            _ = &mut first_connection, if !findings.registered => break Err(failure("registering the device", "Spotify sent no connection id")),
            update = clusters.next() => match update {
                Some(Ok(update)) => seen = update.cluster.into_option(),
                Some(Err(e)) => log.note(format!("a cluster update couldn't be read: {e}")),
                None => break Err(failure("listening for Spotify's messages", "the push channel closed")),
            },
            command = commands.next() => match command {
                Some((request, reply)) => {
                    let was_active = receiver.is_active();
                    let mut outcome = receiver.receive(request, now_ms());
                    if let Some(h) = &outcome.handoff {
                        log.note(format!("RECEIVED {} from {} (named by {:?}, at {} ms, {})", h.song_uri, h.played_from.kind(), h.named_by, h.position_ms, if h.paused { "paused" } else { "playing" }));
                        findings.songs.push(ReceivedSong::new(h.clone(), outcome.file.clone()));
                    }
                    match outcome.action.take() {
                        Some(PlayerAction::Load { file, position_ms, paused }) => {
                            shown_active = false;
                            // The old one stops before the new one starts
                            settle(&mut decoding, findings);
                            match SilentPlayer::start(session.clone(), &file, position_ms, paused) {
                                Ok(player) => decoding = Some(NowDecoding { song: findings.songs.len() - 1, events: player.events(), player }),
                                Err(e) => {
                                    receiver.stop();
                                    outcome.accepted = false;
                                    outcome.account += &format!("; it can't be played: {e:#}");
                                    if let Some(song) = findings.songs.last_mut() { song.player_failed = true }
                                    if was_active { news = News::Stopped }
                                }
                            }
                        }
                        Some(PlayerAction::Pause) => if let Some(d) = &decoding { d.player.pause() },
                        Some(PlayerAction::Resume) => if let Some(d) = &decoding { d.player.resume() },
                        Some(PlayerAction::Seek(to)) => if let Some(d) = &decoding { d.player.seek(to) },
                        None => {}
                    }
                    log.note(format!("{} -> {}", outcome.account, if outcome.accepted { "accepted" } else { "refused" }));
                    let _ = reply.send(if outcome.accepted { Reply::Success } else { Reply::Failure });
                    if outcome.accepted { news = News::StateChanged }
                }
                None => break Err(failure("listening for Spotify's messages", "the push channel closed")),
            },
            event = next_event(&mut decoding) => match event {
                Some(PlayerEvent::Playing { position_ms, .. }) => log.note(format!("the player has the file open, at {position_ms} ms")),
                Some(PlayerEvent::EndOfTrack { .. }) => {
                    log.note("the file played to its end");
                    if let Some(d) = &decoding { findings.songs[d.song].played_to_end = true }
                    news = News::Stopped;
                }
                // `None`: the player crashed
                Some(PlayerEvent::Unavailable { .. }) | None => {
                    log.note("librespot's player couldn't play the file");
                    if let Some(d) = &decoding { findings.songs[d.song].player_failed = true }
                    news = News::Stopped;
                }
                Some(_) => {}
            },
            input = person.next() => match input {
                Input::Stop => break Ok(Ended::Interrupted),
                Input::Line(line) if line.eq_ignore_ascii_case("q") => break Ok(Ended::ByThePerson),
                Input::Line(line) if line.is_empty() => {}
                Input::Line(line) => log.note(format!("YOU: {line}")),
            },
            _ = &mut deadline => {
                log.note("time is up");
                break Ok(Ended::TimeUp);
            }
            _ = check.tick() => {
                if session.is_invalid() {
                    break Err(failure("staying connected", "the connection to Spotify dropped"));
                }
                if let Some(d) = &decoding {
                    let song = &mut findings.songs[d.song];
                    let before = song.was_decoded();
                    song.decoded_seconds = d.player.decoded_seconds();
                    if song.was_decoded() && !before {
                        log.note("DECODED: sound is coming out of the file (and is dropped)");
                    }
                }
            }
        }
        if let Some(cluster) = seen {
            findings.see(&cluster);
            let facts = cluster_facts::describe(&cluster, &findings.own_id);
            if facts != last_facts {
                facts.iter().for_each(|fact| log.note(fact));
                if findings.other_devices().next().is_none() {
                    log.note("Spotify lists no other device. If your Spotify app is open, the browser signed in to another account: stop, run `local-files-probe forget`, and start again");
                }
                last_facts = facts;
            }
            if cluster.active_device_id == findings.own_id {
                shown_active = true;
            } else if shown_active && receiver.is_active() {
                log.note("playback has left the probe");
                news = News::Stopped;
            }
        }
        let told = match news {
            News::Nothing => Ok(()),
            News::StateChanged => {
                let request = receiver.put_state(pb::PutStateReason::PLAYER_STATE_CHANGED, now_ms());
                ask_spotify("publishing the player state", session.spclient().put_connect_state_request(&request)).await.map(drop)
            }
            News::Stopped => {
                receiver.stop();
                settle(&mut decoding, findings);
                ask_spotify("saying that nothing plays here", session.spclient().put_connect_state_inactive(false)).await.map(drop)
            }
        };
        if let Err(e) = told {
            log.note(e.to_string());
        }
    };

    settle(&mut decoding, findings);
    if findings.registered {
        if receiver.is_active() {
            let _ = ask_spotify("saying that nothing plays here", session.spclient().put_connect_state_inactive(false)).await;
        }
        match ask_spotify("taking the device off the account", session.spclient().delete_connect_state_request()).await {
            Ok(_) => log.note("the probe is off the account"),
            Err(e) => log.note(format!("{e}. Spotify drops the device by itself once it's gone quiet")),
        }
    }
    session.shutdown();
    ended
}

/// Ends the decoding, and keeps how much there was
fn settle(decoding: &mut Option<NowDecoding>, findings: &mut Findings) {
    if let Some(d) = decoding.take() {
        findings.songs[d.song].decoded_seconds = d.player.decoded_seconds();
    }
}

/// What Spotify has to be told after an event
enum News {
    Nothing,
    StateChanged,
    /// Nothing plays here any more
    Stopped,
}

async fn next_event(decoding: &mut Option<NowDecoding>) -> Option<PlayerEvent> {
    match decoding {
        Some(d) => d.events.recv().await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::IsTerminal;

    /// `cargo test` has no terminal on stdin here, and neither has an agent
    #[test]
    fn without_a_terminal_there_is_no_person() {
        if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
            assert!(Person::at_terminal().err().unwrap().to_string().contains("only a person"));
        }
    }

    #[test]
    fn a_person_who_doesnt_agree_starts_nothing() {
        let options = ListenOptions { variant: Variant::TakesLocalFiles, at_most: Duration::from_secs(60), steps: String::new() };
        assert!(listen(&mut Person::scripted(&["no"]), &options, None).is_err());
        assert!(sign_in(&mut Person::scripted(&["yes"])).is_err());
    }

    #[test]
    fn its_folders_arent_markifys() {
        assert_ne!(DIRS.data_dir(), markify_core::session::support_dir());
        assert_ne!(DIRS.log_dir(), markify_core::session::DIRS.log_dir());
    }
}

//! The live half: puts the probe on the owner's Spotify account as a
//! Connect device and records what Spotify does with it. **Never run by an
//! agent**: every entry point refuses unless a person types a word at a
//! terminal.
//!
//! It keeps its own sign-in, in its own folder. It never reads Markify's
//! credentials, writes to a playlist or library, starts or moves playback
//! on another device, or makes a sound.

use crate::announcement::{self, Variant};
use crate::cluster_facts;
use crate::evidence::{now_ms, EvidenceLog, Findings, RowSeen};
use crate::music_folder::MusicFolder;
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
use librespot_core::Session;
use librespot_playback::player::PlayerEvent;
use librespot_protocol::connect as pb;
use protobuf::Message;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

const DIRS: AppDirs = AppDirs::new("local-files-probe");
/// Where Spotify's sign-in page returns to; the one librespot's own
/// sign-in uses for this client
const SIGN_IN_RETURNS_TO: &str = "http://127.0.0.1:5588/login";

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

/// Goes on only if a person at a terminal types `word`
fn ask_a_person(what: &str, word: &str) -> Result<()> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        bail!("this touches a real Spotify account, so only a person at a terminal can run it");
    }
    println!("{what}\n");
    print!("Type {word} to go on: ");
    std::io::stdout().flush()?;
    let mut typed = String::new();
    std::io::stdin().read_line(&mut typed)?;
    if typed.trim() != word {
        bail!("nothing was done");
    }
    Ok(())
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

pub fn sign_in() -> Result<()> {
    ask_a_person(
        "This opens Spotify's sign-in page in your browser and keeps the probe's own sign-in, apart from Markify's.\n\
         Spotify's page names the client librespot uses (Spotify's own desktop app), not the probe.",
        "sign in",
    )?;
    start_logging();
    let home = private_home()?;
    runtime()?.block_on(async {
        let (session, cache) = open_session(&home, Variant::TakesLocalFiles)?;
        let client = librespot_oauth::OAuthClientBuilder::new(&session.client_id(), SIGN_IN_RETURNS_TO, vec!["streaming"])
            .open_in_browser()
            .with_custom_message("Signed in. Go back to the terminal.")
            .build()
            .map_err(|e| anyhow!("preparing the sign-in: {e}"))?;
        // It waits for the browser on this thread
        let token = tokio::task::spawn_blocking(move || client.get_access_token()).await?.map_err(|e| anyhow!("signing in: {e}"))?;
        session.connect(Credentials::with_access_token(token.access_token), true).await.map_err(|e| anyhow!("signing in: {e}"))?;
        session.shutdown();
        if cache.credentials().is_none() {
            bail!("Spotify accepted the sign-in, but it couldn't be kept in {}", home.display());
        }
        println!("Signed in. `local-files-probe forget` removes it.");
        Ok(())
    })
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
    pub music_root: Option<PathBuf>,
    pub at_most: Duration,
}

pub fn listen(options: ListenOptions) -> Result<()> {
    // Before the question: a wrong folder shouldn't cost a run
    let music = options.music_root.as_deref().map(MusicFolder::read).transpose()?;
    if let Some(music) = &music {
        println!("{} local files read, {} left out (`local-files-probe files` lists them).\n", music.files.len(), music.left_out.len());
    }
    ask_a_person(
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
    let mut findings = Findings::default();
    let mut typed = typed_lines();
    let result = runtime()?.block_on(run(&home, &options, music, &mut log, &mut findings, &mut typed));
    findings.unreadable_commands = UNREADABLE_COMMANDS.load(Ordering::Relaxed);
    if let Err(e) = &result {
        log.note(format!("stopped by an error: {e:#}"));
    } else {
        findings.row = ask_about_the_row(options.variant, &mut typed);
    }
    log.note("--- what this run shows ---");
    for line in findings.summary(options.variant) {
        log.note(line);
    }
    println!("\nKept in {}", log.path.display());
    result
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?)
}

/// One reader of the terminal for the whole run
fn typed_lines() -> UnboundedReceiver<String> {
    let (tx, rx) = unbounded_channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines() {
            let Ok(line) = line else { return };
            if tx.send(line.trim().to_string()).is_err() {
                return;
            }
        }
    });
    rx
}

fn ask_about_the_row(variant: Variant, typed: &mut UnboundedReceiver<String>) -> RowSeen {
    println!("\nWhile the local song played on Spotify, how did {:?} look in its device list?", variant.device_name());
    println!("  s  selectable\n  g  greyed out\n  n  not listed\n  Return  didn't look");
    match typed.blocking_recv().as_deref() {
        Some("s") => RowSeen::Selectable,
        Some("g") => RowSeen::GreyedOut,
        Some("n") => RowSeen::NotListed,
        _ => RowSeen::NotSaid,
    }
}

async fn run(
    home: &Path,
    options: &ListenOptions,
    music: Option<MusicFolder>,
    log: &mut EvidenceLog,
    findings: &mut Findings,
    typed: &mut UnboundedReceiver<String>,
) -> Result<()> {
    let spotify = |what: &'static str| move |e: librespot_core::Error| anyhow!("{what}: {e}");
    let (session, cache) = open_session(home, options.variant)?;
    let credentials = cache.credentials().ok_or_else(|| anyhow!("not signed in; run `local-files-probe sign-in` first"))?;

    // Everything listens before the session connects (as librespot-connect does)
    let dealer = session.dealer();
    let mut connection_ids = dealer
        .listen_for("hm://pusher/v1/connections/", |m: DealerMessage| {
            m.headers.get("Spotify-Connection-Id").cloned().ok_or_else(|| librespot_core::Error::invalid_argument("no connection id"))
        })
        .map_err(spotify("listening for the connection"))?;
    let mut clusters = dealer
        .listen_for("hm://connect-state/v1/cluster", |m: DealerMessage| match m.payload {
            PayloadValue::Raw(bytes) => pb::ClusterUpdate::parse_from_bytes(&bytes).map_err(librespot_core::Error::invalid_argument),
            _ => Err(librespot_core::Error::invalid_argument("a cluster update that isn't protobuf")),
        })
        .map_err(spotify("listening for the cluster"))?;
    let mut commands = dealer.handle_for("hm://connect-state/v1/player/command").map_err(spotify("listening for commands"))?;

    session.spclient().client_token().await.map_err(spotify("getting a client token"))?;
    session.connect(credentials, true).await.map_err(spotify("signing in"))?;
    session.login5().auth_token().await.map_err(spotify("getting an access token"))?;

    let device = announcement::device_info(options.variant, session.device_id(), &session.client_id());
    let player = music.as_ref().map(|m| SilentPlayer::new(session.clone(), &m.root));
    let mut player_events = player.as_ref().map(SilentPlayer::events);
    let mut receiver = Receiver::new(device, session.session_id(), music);
    dealer.start().await.map_err(spotify("starting the push channel"))?;

    let deadline = tokio::time::sleep(options.at_most);
    tokio::pin!(deadline);
    let mut check = tokio::time::interval(Duration::from_secs(1));
    let mut last_facts = Vec::new();
    let mut registered = false;

    let ended: Result<()> = loop {
        let mut news = News::Nothing;
        tokio::select! {
            id = connection_ids.next() => match id {
                Some(Ok(id)) => {
                    session.set_connection_id(&id);
                    let request = receiver.put_state(pb::PutStateReason::NEW_DEVICE, now_ms());
                    match session.spclient().put_connect_state_request(&request).await {
                        Ok(answer) => {
                            registered = true;
                            log.note(format!("registered as {:?}. Type a note and Return to log it, q to stop", options.variant.device_name()));
                            if let Ok(cluster) = pb::Cluster::parse_from_bytes(&answer) {
                                look_at(&cluster, session.device_id(), log, findings, &mut last_facts);
                            }
                        }
                        Err(e) => break Err(anyhow!("Spotify refused to register the device: {e}")),
                    }
                }
                Some(Err(e)) => log.note(format!("a connection message couldn't be read: {e}")),
                None => break Err(anyhow!("the push channel closed")),
            },
            update = clusters.next() => match update {
                Some(Ok(update)) => if let Some(cluster) = update.cluster.as_ref() {
                    look_at(cluster, session.device_id(), log, findings, &mut last_facts);
                    let taken = !cluster.active_device_id.is_empty() && cluster.active_device_id != session.device_id();
                    // Its own state may still be on the way; only a move the
                    // servers made after it counts
                    if taken && receiver.active_since_ms().is_some_and(|since| cluster.changed_timestamp_ms > since) {
                        log.note("another device took playback back");
                        if let Some(p) = &player { p.stop() }
                        news = News::Stopped;
                    }
                },
                Some(Err(e)) => log.note(format!("a cluster update couldn't be read: {e}")),
                None => break Err(anyhow!("the push channel closed")),
            },
            command = commands.next() => match command {
                Some((request, reply)) => {
                    let mut outcome = receiver.receive(request, now_ms());
                    if let Some(h) = &outcome.handoff {
                        log.note(format!("HANDOFF {} from {} (named by {:?}, at {} ms, {})", h.song_uri, h.played_from.kind(), h.named_by, h.position_ms, if h.paused { "paused" } else { "playing" }));
                        if h.is_local_file() && !findings.local_handoffs.iter().any(|seen| seen.song_uri == h.song_uri && seen.played_from == h.played_from) {
                            findings.local_handoffs.push(h.clone());
                        }
                    }
                    if let (Some(player), Some(action)) = (&player, outcome.action.take()) {
                        match action {
                            PlayerAction::Load { file, position_ms, paused } => match player.load(&file, position_ms, paused) {
                                Ok(()) => findings.file_found = true,
                                Err(e) => {
                                    receiver.stop();
                                    outcome.accepted = false;
                                    outcome.account += &format!("; it can't be played: {e}");
                                }
                            },
                            PlayerAction::Pause => player.pause(),
                            PlayerAction::Resume => player.resume(),
                            PlayerAction::Seek(to) => player.seek(to),
                        }
                    }
                    log.note(format!("{} -> {}", outcome.account, if outcome.accepted { "accepted" } else { "refused" }));
                    let _ = reply.send(if outcome.accepted { Reply::Success } else { Reply::Failure });
                    if outcome.accepted { news = News::StateChanged }
                }
                None => break Err(anyhow!("the push channel closed")),
            },
            event = next_event(&mut player_events) => match event {
                Some(PlayerEvent::Playing { position_ms, .. }) => log.note(format!("decoding silently from {position_ms} ms")),
                Some(PlayerEvent::EndOfTrack { .. }) => {
                    log.note("the file played to its end");
                    news = News::Stopped;
                }
                Some(PlayerEvent::Unavailable { .. }) => {
                    log.note("librespot's player couldn't open the file");
                    findings.file_found = false;
                    news = News::Stopped;
                }
                Some(_) => {}
                None => player_events = None,
            },
            line = typed.recv() => match line.as_deref() {
                Some("q") | None => break Ok(()),
                Some("") => {}
                Some(note) => log.note(format!("YOU: {note}")),
            },
            _ = tokio::signal::ctrl_c() => break Ok(()),
            _ = &mut deadline => {
                log.note("time is up");
                break Ok(());
            }
            _ = check.tick() => {
                if session.is_invalid() {
                    break Err(anyhow!("the connection to Spotify dropped"));
                }
                if let Some(p) = &player { findings.decoded_seconds = p.decoded_seconds() }
            }
        }
        let told = match news {
            News::Nothing => Ok(()),
            News::StateChanged => {
                let request = receiver.put_state(pb::PutStateReason::PLAYER_STATE_CHANGED, now_ms());
                session.spclient().put_connect_state_request(&request).await.map(drop)
            }
            News::Stopped => {
                receiver.stop();
                session.spclient().put_connect_state_inactive(false).await.map(drop)
            }
        };
        if let Err(e) = told {
            log.note(format!("Spotify didn't take the player state: {e}"));
        }
    };

    if let Some(p) = &player {
        findings.decoded_seconds = p.decoded_seconds();
        p.stop();
    }
    if registered {
        if receiver.is_active() {
            let _ = session.spclient().put_connect_state_inactive(false).await;
        }
        match session.spclient().delete_connect_state_request().await {
            Ok(_) => log.note("the probe is off the account"),
            Err(e) => log.note(format!("taking the probe off the account failed ({e}); Spotify drops it once it's gone quiet")),
        }
    }
    session.shutdown();
    ended
}

/// What Spotify has to be told after an event
enum News {
    Nothing,
    StateChanged,
    /// Nothing plays here any more
    Stopped,
}

/// Logs the cluster's facts when they change, and keeps what they settle
fn look_at(cluster: &pb::Cluster, own_id: &str, log: &mut EvidenceLog, findings: &mut Findings, last_facts: &mut Vec<String>) {
    if let Some(types) = cluster_facts::supported_types(cluster, own_id) {
        findings.listed_types = Some(types.to_vec());
    }
    findings.local_song_was_playing_elsewhere |= cluster_facts::local_song_elsewhere(cluster, own_id).is_some();
    let facts = cluster_facts::describe(cluster, own_id);
    if facts != *last_facts {
        for fact in &facts {
            log.note(fact);
        }
        *last_facts = facts;
    }
}

async fn next_event(events: &mut Option<UnboundedReceiver<PlayerEvent>>) -> Option<PlayerEvent> {
    match events {
        Some(events) => events.recv().await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `cargo test` has no terminal on stdout, and neither has an agent
    #[test]
    fn nothing_live_starts_without_a_person_at_a_terminal() {
        if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
            return;
        }
        let options = ListenOptions { variant: Variant::TakesLocalFiles, music_root: None, at_most: Duration::from_secs(60) };
        assert!(listen(options).unwrap_err().to_string().contains("only a person"));
        assert!(sign_in().unwrap_err().to_string().contains("only a person"));
    }

    #[test]
    fn its_folder_isnt_markifys() {
        assert_ne!(DIRS.data_dir(), markify_core::session::support_dir());
    }
}

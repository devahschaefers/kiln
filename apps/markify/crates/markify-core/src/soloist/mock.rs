//! A stand-in Soloist for offline tests: a loopback WebSocket server that
//! speaks the documented protocol and plays tracks on a fast clock.
//!
//! It keeps Soloist's behaviour where it matters: `play` with a URI starts
//! it; `add_to_queue` appends; at the end of a track it plays the next
//! queued one or goes idle; commands before login get
//! `"command requires authentication"`; every event Soloist documents is
//! sent when its state changes.
//!
//! Spotify's repeat starts on (left on from earlier, as it may be for the
//! owner): `play` with a URI makes that one track the context, so at the end
//! of it, with nothing queued, it starts again. Repeat track replays the
//! current track ahead of the queue. `set_repeat_*` and `set_shuffle` change
//! the options and announce them with `options_changed`.

use super::protocol::Status;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

#[derive(Default)]
struct Playing {
    uri: Option<String>,
    status: Status,
    /// Position when `since` was taken (ms)
    position: f64,
    since: Option<Instant>,
}

struct State {
    logged_in: bool,
    active: bool,
    volume: u8,
    playing: Playing,
    queue: VecDeque<String>,
    durations: HashMap<String, u64>,
    /// URIs that fail to play
    bad: Vec<String>,
    /// Every command received, as (name, the full message)
    log: Vec<(String, Value)>,
    /// Waiting to go to each client
    outbox: Vec<Vec<String>>,
    /// Every playback start, in order (a repeat of the same track counts)
    starts: Vec<String>,
    /// Don't announce queue changes (a Soloist whose queue_changed is late)
    quiet_queue: bool,
    /// Send the queue as it was just before each add_to_queue, ahead of its
    /// answer (a snapshot Soloist built before it handled the add)
    stale_queue: bool,
    /// What the last `play` with a URI started: Spotify's context
    context: Option<String>,
    repeat_context: bool,
    repeat_track: bool,
    shuffle: bool,
}

pub struct MockSoloist {
    pub port: u16,
    state: Arc<Mutex<State>>,
    /// Answer nothing on a new connection for this long (a slow start)
    slow: Arc<Mutex<Duration>>,
    stop: Arc<AtomicBool>,
    kick: Arc<AtomicBool>,
}

/// Unix epoch ms
fn epoch_ms() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64() * 1000.
}

fn entity(uri: &str, duration: u64) -> Value {
    json!({"uri": uri, "entity_type": "track", "decorations": {"identity": {"name": uri}, "playback": {"duration_ms": duration, "content_ratings": []}}})
}

impl State {
    fn position(&self) -> f64 {
        let p = &self.playing;
        match (p.status, p.since) {
            (Status::Playing, Some(since)) => p.position + since.elapsed().as_secs_f64() * 1000.,
            _ => p.position,
        }
    }

    fn duration(&self, uri: &str) -> u64 {
        self.durations.get(uri).copied().unwrap_or(2_000)
    }

    fn broadcast(&mut self, v: Value) {
        let text = v.to_string();
        for q in &mut self.outbox {
            q.push(text.clone());
        }
    }

    fn position_json(&self) -> Value {
        let speed = if self.playing.status == Status::Playing { 1.0 } else { 0.0 };
        json!({"position_ms": self.position().round(), "timestamp_ms": epoch_ms().round(), "speed": speed})
    }

    fn status_name(&self) -> &'static str {
        match self.playing.status {
            Status::Playing => "playing",
            Status::Paused => "paused",
            Status::Buffering => "buffering",
            _ => "idle",
        }
    }

    fn snapshot(&self) -> Value {
        let item = self.playing.uri.as_ref().map(|u| entity(u, self.duration(u)));
        let context = self.context.as_ref().map(|u| entity(u, self.duration(u)));
        json!({"type": "playback_state", "status": self.status_name(), "item": item, "context": context,
               "position": self.position_json(), "volume": self.volume, "is_active": self.active,
               "options": self.options_json(), "available_actions": {}})
    }

    fn options_json(&self) -> Value {
        let repeat = if self.repeat_track {
            "track"
        } else if self.repeat_context {
            "context"
        } else {
            "off"
        };
        json!({"shuffle": self.shuffle, "repeat": repeat, "playback_speed": 1.0, "modes": {}})
    }

    fn broadcast_options(&mut self) {
        let o = self.options_json();
        self.broadcast(json!({"type": "options_changed", "options": o}));
    }

    fn queue_json(&self) -> Value {
        let up: Vec<Value> = self
            .queue
            .iter()
            .map(|u| json!({"uid": u, "source": "queue", "item": entity(u, self.duration(u))}))
            .collect();
        json!({"type": "queue_changed", "previous": [], "upcoming": up})
    }

    fn broadcast_queue(&mut self) {
        if !self.quiet_queue {
            let q = self.queue_json();
            self.broadcast(q);
        }
    }

    fn set_status(&mut self, status: Status) {
        self.playing.position = self.position();
        self.playing.since = Some(Instant::now());
        self.playing.status = status;
        let name = self.status_name();
        self.broadcast(json!({"type": "playback_changed", "status": name}));
        let p = self.position_json();
        self.broadcast(json!({"type": "position_sync", "position": p}));
    }

    fn start(&mut self, uri: &str) {
        if !self.active {
            self.active = true;
            self.broadcast(json!({"type": "device_changed", "is_active": true, "device_name": "Markify"}));
        }
        self.playing =
            Playing { uri: Some(uri.into()), status: Status::Playing, position: 0., since: Some(Instant::now()) };
        self.starts.push(uri.into());
        let d = self.duration(uri);
        self.broadcast(json!({"type": "track_changed", "item": entity(uri, d)}));
        self.broadcast(json!({"type": "playback_changed", "status": "playing"}));
        let p = self.position_json();
        self.broadcast(json!({"type": "position_sync", "position": p}));
    }

    fn tick(&mut self) {
        let Some(uri) = self.playing.uri.clone() else { return };
        if self.playing.status != Status::Playing || self.position() < self.duration(&uri) as f64 {
            return;
        }
        if self.repeat_track {
            return self.start(&uri);
        }
        match self.queue.pop_front() {
            Some(next) => {
                self.start(&next);
                self.broadcast_queue();
            }
            // The context (one track) is over: with repeat, from the top
            None if self.repeat_context && self.context.is_some() => {
                let c = self.context.clone().expect("checked");
                self.start(&c);
            }
            None => {
                self.playing.position = self.duration(&uri) as f64;
                self.set_status(Status::Idle);
            }
        }
    }

    /// Handle one message from a client; replies go to `reply`
    fn handle(&mut self, text: &str, reply: &mut Vec<String>) {
        let err = |m: &str| json!({"type": "error", "message": m}).to_string();
        let Ok(v) = serde_json::from_str::<Value>(text) else { return reply.push(err("malformed JSON")) };
        if v["type"] != "command" {
            return reply.push(err("unknown message type"));
        }
        let name = v["command"].as_str().unwrap_or("").to_string();
        self.log.push((name.clone(), v.clone()));
        let needs_login = !matches!(name.as_str(), "get_auth_state");
        if needs_login && !self.logged_in {
            return reply.push(err("command requires authentication"));
        }
        let ok = json!({"type": "command_result", "command": name}).to_string();
        match name.as_str() {
            "get_auth_state" => reply.push(self.auth().to_string()),
            "get_state" => reply.push(self.snapshot().to_string()),
            "get_queue" => reply.push(self.queue_json().to_string()),
            "play" => match v["uri"].as_str() {
                Some(uri) if self.bad.iter().any(|b| b == uri) => reply.push(err("playback failed: track unavailable")),
                Some(uri) => {
                    reply.push(ok);
                    self.context = Some(uri.into());
                    self.start(uri);
                }
                None => {
                    reply.push(ok);
                    if self.playing.uri.is_some() {
                        self.set_status(Status::Playing);
                    }
                }
            },
            "pause" => {
                reply.push(ok);
                self.set_status(Status::Paused);
            }
            "seek" => {
                reply.push(ok);
                self.playing.position = v["position_ms"].as_f64().unwrap_or(0.);
                self.playing.since = Some(Instant::now());
                let p = self.position_json();
                self.broadcast(json!({"type": "position_sync", "position": p}));
            }
            "skip_next" => {
                reply.push(ok);
                if let Some(next) = self.queue.pop_front() {
                    self.start(&next);
                    self.broadcast_queue();
                }
            }
            "set_volume" => match v["volume"].as_u64() {
                Some(vol) if vol <= 100 => {
                    reply.push(ok);
                    self.volume = vol as u8;
                    self.broadcast(json!({"type": "volume_changed", "volume": vol}));
                }
                _ => reply.push(err("invalid volume")),
            },
            "add_to_queue" => match v["uri"].as_str() {
                Some(uri) if uri.starts_with("spotify:track:") => {
                    if self.stale_queue {
                        reply.push(self.queue_json().to_string());
                    }
                    reply.push(ok);
                    self.queue.push_back(uri.into());
                    self.broadcast_queue();
                }
                _ => reply.push(err("add_to_queue accepts only a Spotify track URI")),
            },
            "set_shuffle" | "set_repeat_context" | "set_repeat_track" => match v["enabled"].as_bool() {
                Some(on) => {
                    reply.push(ok);
                    match name.as_str() {
                        "set_shuffle" => self.shuffle = on,
                        "set_repeat_context" => self.repeat_context = on,
                        _ => self.repeat_track = on,
                    }
                    self.broadcast_options();
                }
                None => reply.push(err("enabled must be a boolean")),
            },
            "activate" | "deactivate" | "skip_prev" => reply.push(ok),
            _ => reply.push(err("unknown command")),
        }
    }

    fn auth(&self) -> Value {
        json!({"type": "auth_state", "logged_in": self.logged_in, "is_active": self.active, "device_name": "Markify"})
    }
}

impl MockSoloist {
    pub fn start(logged_in: bool) -> MockSoloist {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let state = Arc::new(Mutex::new(State {
            logged_in,
            active: false,
            volume: 40,
            playing: Playing::default(),
            queue: VecDeque::new(),
            durations: HashMap::new(),
            bad: Vec::new(),
            log: Vec::new(),
            outbox: Vec::new(),
            starts: Vec::new(),
            quiet_queue: false,
            stale_queue: false,
            context: None,
            repeat_context: true,
            repeat_track: false,
            shuffle: false,
        }));
        let (stop, kick) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let slow = Arc::new(Mutex::new(Duration::ZERO));
        let (s, st, k, sl) = (state.clone(), stop.clone(), kick.clone(), slow.clone());
        std::thread::spawn(move || {
            let mut clients: Vec<(usize, Instant, WebSocket<TcpStream>)> = Vec::new();
            while !st.load(Ordering::Relaxed) {
                if k.swap(false, Ordering::Relaxed) {
                    for (_, _, mut ws) in clients.drain(..) {
                        let _ = ws.close(None);
                        let _ = ws.flush();
                    }
                    s.lock().unwrap().outbox.clear();
                }
                if let Ok((stream, _)) = listener.accept() {
                    stream.set_nonblocking(false).unwrap();
                    if let Ok(ws) = tungstenite::accept(stream) {
                        ws.get_ref().set_read_timeout(Some(Duration::from_millis(5))).unwrap();
                        let mut g = s.lock().unwrap();
                        let idx = g.outbox.len();
                        g.outbox.push(Vec::new());
                        // On connect: auth_state, and the state when logged in
                        let mut hello = vec![g.auth().to_string()];
                        if g.logged_in {
                            hello.push(g.snapshot().to_string());
                        }
                        g.outbox[idx].extend(hello);
                        clients.push((idx, Instant::now(), ws));
                    }
                }
                s.lock().unwrap().tick();
                let delay = *sl.lock().unwrap();
                clients.retain_mut(|(idx, since, ws)| {
                    if since.elapsed() < delay {
                        // Slow to start: not reading or answering yet
                        return true;
                    }
                    let mut reply = Vec::new();
                    loop {
                        match ws.read() {
                            Ok(Message::Text(t)) => s.lock().unwrap().handle(t.as_str(), &mut reply),
                            Ok(Message::Close(_)) => return false,
                            Ok(_) => {}
                            Err(tungstenite::Error::Io(e))
                                if matches!(
                                    e.kind(),
                                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                                ) =>
                            {
                                break
                            }
                            Err(_) => return false,
                        }
                    }
                    let mut out = std::mem::take(&mut reply);
                    out.extend(std::mem::take(&mut s.lock().unwrap().outbox[*idx]));
                    for m in out {
                        if ws.send(Message::text(m)).is_err() {
                            return false;
                        }
                    }
                    true
                });
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        MockSoloist { port, state, slow, stop, kick }
    }

    /// Answer a new connection only after `d` (Soloist still starting up)
    pub fn answer_after(&self, d: Duration) {
        *self.slow.lock().unwrap() = d;
    }

    /// Stop announcing queue changes (they're late, or lost)
    pub fn quiet_queue(&self) {
        self.state.lock().unwrap().quiet_queue = true;
    }

    /// Answer each add_to_queue with the queue from before it first
    pub fn stale_queue(&self) {
        self.state.lock().unwrap().stale_queue = true;
    }

    /// Every playback start so far
    pub fn starts(&self) -> Vec<String> {
        self.state.lock().unwrap().starts.clone()
    }

    /// Soloist crashed and came back: nothing playing, not the active
    /// device, an empty queue, every connection dropped
    pub fn restart(&self) {
        {
            let mut s = self.state.lock().unwrap();
            s.playing = Playing::default();
            s.context = None;
            s.active = false;
            s.queue.clear();
        }
        self.kick();
    }

    /// The volume changed from another Spotify app
    pub fn volume_from_elsewhere(&self, volume: u8) {
        let mut s = self.state.lock().unwrap();
        s.volume = volume;
        s.broadcast(json!({"type": "volume_changed", "volume": volume}));
    }

    pub fn set_duration(&self, uri: &str, ms: u64) {
        self.state.lock().unwrap().durations.insert(uri.into(), ms);
    }

    pub fn fail_on(&self, uri: &str) {
        self.state.lock().unwrap().bad.push(uri.into());
    }

    /// Someone picks "Markify" in the Spotify app
    pub fn log_in(&self) {
        let mut s = self.state.lock().unwrap();
        s.logged_in = true;
        let a = s.auth();
        s.broadcast(a);
    }

    /// Another Spotify app plays something on this device
    pub fn play_from_elsewhere(&self, uri: &str) {
        let mut s = self.state.lock().unwrap();
        s.context = Some(uri.into());
        s.start(uri);
    }

    /// Another Spotify app (the owner's phone) sets repeat
    pub fn repeat_from_elsewhere(&self, context: bool, track: bool) {
        let mut s = self.state.lock().unwrap();
        s.repeat_context = context;
        s.repeat_track = track;
        s.broadcast_options();
    }

    /// Spotify's repeat now: (context, track)
    pub fn repeat(&self) -> (bool, bool) {
        let s = self.state.lock().unwrap();
        (s.repeat_context, s.repeat_track)
    }

    /// Another device takes over
    pub fn deactivate(&self) {
        let mut s = self.state.lock().unwrap();
        s.active = false;
        s.set_status(Status::Paused);
        s.broadcast(json!({"type": "device_changed", "is_active": false, "device_name": "Markify"}));
    }

    /// Drop every connection (as a restart would)
    pub fn kick(&self) {
        self.kick.store(true, Ordering::Relaxed);
    }

    /// Commands received so far, by name
    pub fn commands(&self) -> Vec<String> {
        self.state.lock().unwrap().log.iter().map(|(n, _)| n.clone()).collect()
    }

    /// Commands received with their fields
    pub fn messages(&self) -> Vec<Value> {
        self.state.lock().unwrap().log.iter().map(|(_, v)| v.clone()).collect()
    }

    pub fn volume(&self) -> u8 {
        self.state.lock().unwrap().volume
    }

    pub fn now_playing(&self) -> (Option<String>, Status, f64) {
        let s = self.state.lock().unwrap();
        (s.playing.uri.clone(), s.playing.status, s.position())
    }
}

impl Drop for MockSoloist {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

//! `markify-cli connect watch [--seconds N]`: Spotify Connect's cluster as
//! Markify's hidden controller sees it, printed on every push. Read-only:
//! it registers the hidden observer (it can't play and isn't offered in
//! device pickers) and sends no player commands. Return (or `--seconds`)
//! stops it and takes the observer off the account.

use anyhow::{anyhow, Result};
use markify_core::api::Live;
use markify_core::connect::cluster::{Cluster, Provider};
use markify_core::connect::{link, Connect, Options, Snapshot};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub fn run(live: &Live, args: &[String]) -> Result<()> {
    match args.first().map(String::as_str) {
        Some("watch") => watch(live, &args[1..]),
        _ => Err(anyhow!("usage: markify-cli connect watch [--seconds N]")),
    }
}

fn watch(live: &Live, args: &[String]) -> Result<()> {
    let seconds: Option<u64> = match args {
        [flag, n] if flag == "--seconds" => Some(n.parse()?),
        [] => None,
        _ => return Err(anyhow!("usage: markify-cli connect watch [--seconds N]")),
    };
    let link = link::LiveLink::new(live.session().clone());
    let meta = live.metadata().clone();
    let resolve: markify_core::connect::Resolve = Arc::new(move |uris: &[String]| meta.tracks(uris).unwrap_or_default());
    // The CLI's own controller id: its DELETE at the end never takes the
    // app's controller off the account
    let device_id = link::install_observer_id(&markify_core::session::support_dir(), link::Role::Cli);
    eprintln!("watching as hidden observer {device_id} (Return stops)");
    let connect = Connect::start(Arc::new(link), Options { device_id, resolve: Some(resolve) });
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    connect.subscribe(move || {
        let _ = tx.send(());
    });
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
        });
    }
    let until = seconds.map(|s| Instant::now() + Duration::from_secs(s));
    let mut last = String::new();
    while !stop.load(std::sync::atomic::Ordering::SeqCst) && until.is_none_or(|u| Instant::now() < u) {
        if rx.recv_timeout(Duration::from_millis(200)).is_ok() {
            while rx.try_recv().is_ok() {}
            let text = describe(&connect.snapshot());
            if text != last {
                println!("{}\n{text}", stamp());
                last = text;
            }
        }
    }
    connect.shutdown();
    eprintln!("stopped; the observer is off the account");
    Ok(())
}

fn stamp() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    format!("--- {:02}:{:02}:{:02} UTC", (secs / 3600) % 24, (secs / 60) % 60, secs % 60)
}

/// One update, as lines
pub fn describe(s: &Snapshot) -> String {
    let mut out = Vec::new();
    out.push(format!("online: {}{}", if s.online { "yes" } else { "no" }, s.error.as_ref().map(|e| format!(" ({e})")).unwrap_or_default()));
    let Some(c) = &s.cluster else {
        out.push("no cluster yet".into());
        return out.join("\n");
    };
    devices(c, &mut out);
    let name = |uri: &str| s.tracks.get(uri).map(|t| format!("{} — {}", t.name, t.artist_names())).unwrap_or_else(|| uri.to_string());
    match (c.active(), &c.playback) {
        (None, _) => out.push("active:  nothing".into()),
        (Some(d), None) => out.push(format!("active:  {} ({}), no track", d.name, d.id)),
        (Some(d), Some(p)) => {
            out.push(format!("active:  {} ({})", d.name, d.id));
            let pos = s.position_ms();
            out.push(format!(
                "track:   {} [{}] {}:{:02} / {}:{:02}",
                name(&p.track.uri),
                if p.is_running() { "playing" } else { "paused" },
                pos / 60_000,
                pos / 1000 % 60,
                p.duration_ms / 60_000,
                p.duration_ms / 1000 % 60
            ));
            out.push(format!("context: {}", p.context_uri.as_deref().unwrap_or("-")));
            out.push(format!(
                "modes:   shuffle {}, repeat {}",
                on(p.shuffle),
                if p.repeat_track { "track" } else if p.repeat_context { "context" } else { "off" }
            ));
            out.push(format!("queue revision: {}", p.queue_revision));
            out.push(format!("previous ({}): {}", p.prev.len(), p.prev.last().map(|e| name(&e.uri)).unwrap_or_else(|| "-".into())));
            out.push(format!("next ({} entries):", p.next.len()));
            for (i, e) in p.next.iter().take(12).enumerate() {
                let what = if e.is_playable_item() { name(&e.uri) } else { format!("({})", e.uri) };
                let tag = match &e.provider {
                    Provider::Queue => "queued".to_string(),
                    Provider::Context => "context".into(),
                    Provider::Autoplay => "autoplay".into(),
                    Provider::Other(o) => o.clone(),
                };
                out.push(format!("  {:>2}. [{tag:<8}] {what}  uid={}", i + 1, e.uid));
            }
            if p.next.len() > 12 {
                out.push(format!("  … {} more", p.next.len() - 12));
            }
        }
    }
    out.join("\n")
}

fn devices(c: &Cluster, out: &mut Vec<String>) {
    out.push(format!("devices ({}):", c.devices.len()));
    for d in &c.devices {
        out.push(format!(
            "  {} {:<24} {:?}{}{}  vol {:>3}%  id {}",
            if c.active_device_id.as_deref() == Some(d.id.as_str()) { "▶" } else { " " },
            if d.name.is_empty() { "(no name)" } else { d.name.as_str() },
            d.kind,
            if d.hidden { ", hidden" } else { "" },
            if d.can_play { "" } else { ", can't play" },
            (d.volume * 100.).round() as u32,
            d.id
        ));
    }
}

fn on(b: bool) -> &'static str {
    if b {
        "on"
    } else {
        "off"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use markify_core::connect::fake::{FakeSpotify, PHONE_ID};

    #[test]
    fn describes_what_the_fake_plays() {
        let fake = FakeSpotify::new();
        fake.add_context("spotify:album:a", (1..=4).map(|i| format!("spotify:track:a{i}")).collect());
        fake.set_autoplay(vec!["spotify:track:x1".into()]);
        fake.freeze_clock(1_000_000);
        fake.play_on(PHONE_ID, "spotify:album:a", 1, 61_000, true);
        fake.queue_from_outside("spotify:track:q1");
        let c = Connect::start(Arc::new(fake.clone()), Options { device_id: link::observer_id(), resolve: None });
        let s = c.wait_for(Duration::from_secs(5), |s| s.online).unwrap();
        let text = describe(&s);
        assert!(text.contains("▶ Pixel 9"), "{text}");
        assert!(text.contains("track:   spotify:track:a2 [playing] 1:01 / 3:20"), "{text}");
        assert!(text.contains("1. [queued  ] spotify:track:q1  uid=q0"), "{text}");
        assert!(text.contains("2. [context ] spotify:track:a3"), "{text}");
        assert!(text.contains("[context ] (spotify:delimiter)"), "{text}");
        assert!(text.contains("[autoplay] spotify:track:x1"), "{text}");
        assert!(text.contains("hidden, can't play"), "the observer shows as hidden: {text}");
        c.shutdown();
    }
}

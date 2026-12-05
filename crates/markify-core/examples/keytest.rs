//! Diagnostic: ask Spotify for one track's audio key a few times and report
//! how often it's granted (the key itself is never printed).
use librespot_core::{SpotifyId, SpotifyUri};
use librespot_metadata::{Metadata, Track};
use markify_core::session::Session;
use std::time::{Duration, Instant};

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let id = std::env::args().nth(1).unwrap_or_else(|| "70LcF31zb1H0PyJoS1Sx1r".into());
    let tries: usize = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(5);
    let session = Session::connect_default()?;
    let s = session.librespot();
    let uri = SpotifyUri::Track { id: SpotifyId::from_base62(&id)? };
    let track = session.block_on(Track::get(&s, &uri)).map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("files: {:?}", track.files.keys().collect::<Vec<_>>());
    for (fmt, file) in track.files.iter() {
        let mut ok = 0;
        for i in 0..tries {
            let at = Instant::now();
            let r = session.block_on(s.audio_key().request(SpotifyId::from_base62(&id)?, *file));
            println!(
                "  {fmt:?} try {i}: {} in {}ms",
                if r.is_ok() { "granted" } else { "refused" },
                at.elapsed().as_millis()
            );
            if r.is_ok() {
                ok += 1;
            }
            std::thread::sleep(Duration::from_millis(700));
        }
        println!("{fmt:?}: {ok}/{tries} granted");
    }
    session.shutdown();
    Ok(())
}

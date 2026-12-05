//! For the owner, by hand: shows a made-up song in Control Center for 10
//! seconds, prints any media key pressed meanwhile, then clears it. No
//! audio is played.
//!
//! ```text
//! cargo run -p markify-macos --example now_playing_demo
//! ```
//!
//! Open Control Center (or press a media key) while it runs: "Markify Now
//! Playing check" by "markify-macos" with a generated cover should show,
//! with its clock running from 0:42 of 3:00. Agents don't run this: it
//! takes the media keys for those 10 seconds.

use markify_macos::{Artwork, NowPlaying, TrackInfo};
use std::time::{Duration, Instant};

fn cover() -> Artwork {
    // An original placeholder: a diagonal two-tone gradient
    let img = image::RgbaImage::from_fn(512, 512, |x, y| {
        let t = (x + y) as f32 / 1022.;
        image::Rgba([(40. + 180. * t) as u8, (190. - 120. * t) as u8, (140. + 60. * t) as u8, 255])
    });
    Artwork::from_rgba(&img).expect("encode the cover")
}

#[cfg(target_os = "macos")]
fn pump(d: Duration) {
    use objc2_foundation::{NSDate, NSRunLoop};
    // MediaPlayer delivers the media keys through the main run loop
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(d.as_secs_f64()));
}

#[cfg(not(target_os = "macos"))]
fn pump(d: Duration) {
    std::thread::sleep(d);
}

fn main() {
    let Some((mut np, commands)) = NowPlaying::with_channel() else {
        eprintln!("NowPlaying needs the main thread");
        std::process::exit(1);
    };
    let info = TrackInfo {
        id: "markify:demo".into(),
        title: "Markify Now Playing check".into(),
        artist: "markify-macos".into(),
        album: "No audio is playing".into(),
        duration_ms: 180_000,
        artwork: Some(cover()),
    };
    let start = Instant::now();
    let mut playing = true;
    let mut position = 42_000u32;
    let mut since = Instant::now();
    np.update(&info, position, playing);
    println!("Showing a made-up song in Control Center for 10 s (no audio). Try the media keys.");
    while start.elapsed() < Duration::from_secs(10) {
        pump(Duration::from_millis(100));
        let now_pos = if playing { position + since.elapsed().as_millis() as u32 } else { position };
        for c in commands.try_iter() {
            println!("  media key: {c:?}");
            use markify_macos::RemoteCommand::*;
            position = now_pos;
            since = Instant::now();
            match c {
                Play => playing = true,
                Pause => playing = false,
                Toggle => playing = !playing,
                Seek(ms) => position = ms,
                Next | Previous => position = 0,
            }
        }
        let now_pos = if playing { position + since.elapsed().as_millis() as u32 } else { position };
        np.update(&info, now_pos, playing);
    }
    np.clear();
    drop(np);
    println!("Cleared.");
}

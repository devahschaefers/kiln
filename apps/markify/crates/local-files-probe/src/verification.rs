//! `verify`: every song in a folder, read, found, decoded, sought and handed
//! over by a simulated transfer. Offline, silent, and it only reads. What it
//! prints has no names in it.

use crate::announcement::{device_id, device_info, Variant};
use crate::receiver::{PlayerAction, Receiver};
use crate::simulated_spotify::{SimulatedSpotify, DESKTOP};
use anyhow::{bail, Context, Result};
use librespot_protocol::connect::PutStateReason;
use markify_local_files::music_folder::{MusicFile, MusicFolder};
use markify_local_files::verification::{verify, Verified};
use protobuf::Message;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// `false`: something in the folder doesn't work
pub fn verify_folder(folder: &Path) -> Result<bool> {
    let music = MusicFolder::read(folder)?;
    let results = verify_all(&music);
    let worked: Vec<&Verified> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
    let all = music.files.len() + music.left_out.len();

    println!("{} of {all} songs work ({}).", worked.len(), counts(all_kinds(&music)));
    println!("Each was read, found by its spotify:local: URI and by another spelling of it, decoded to its last");
    println!("frame, sought four times, played by the player, and handed over by a simulated Connect transfer.");
    println!("  titles: {} from tags, {} from the file's name", count(&music, |f| f.has_title_tag), count(&music, |f| !f.has_title_tag));
    println!("  without an artist: {}; without an album: {}", count(&music, |f| f.artist.is_empty()), count(&music, |f| f.album.is_empty()));
    println!("  sample rates: {}", counts(worked.iter().map(|v| format!("at {} Hz", v.sample_rate))));
    let minutes = worked.iter().map(|v| v.decoded).sum::<Duration>().as_secs() / 60;
    println!("  decoded: {minutes} minutes of sound; {} files are silent throughout", worked.iter().filter(|v| v.is_silent).count());
    for (i, (file, result)) in music.files.iter().zip(&results).enumerate() {
        if let Err(e) = result {
            println!("FAILED  song {} (.{}): {e:#}", i + 1, extension(&file.path));
        }
    }
    for (path, why) in &music.left_out {
        println!("LEFT OUT  a .{} file: {why}", extension(path));
    }
    if worked.len() < all {
        println!("`local-files-probe files` shows which files these are, in the same order.");
    }
    Ok(all > 0 && worked.len() == all)
}

fn verify_all(music: &MusicFolder) -> Vec<Result<Verified>> {
    let next = AtomicUsize::new(0);
    let results: Mutex<BTreeMap<usize, Result<Verified>>> = Mutex::default();
    // Half the processors: the Mac is in use
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some((i, file)) = Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|i| Some((i, music.files.get(i)?))) {
                    let check = || verify(music, file).and_then(|verified| is_handed_over(music, file).map(|()| verified));
                    let result = std::panic::catch_unwind(check).unwrap_or_else(|_| Err(anyhow::anyhow!("the decoder crashed")));
                    results.lock().expect("nothing panics while it's held").insert(i, result);
                }
            });
        }
    });
    results.into_inner().expect("nothing panics while it's held").into_values().collect()
}

/// By a transfer naming its URI, up to the state Spotify would get back
fn is_handed_over(music: &MusicFolder, file: &MusicFile) -> Result<()> {
    const NOW_MS: i64 = 1_800_000_000_000;
    let halfway = file.length / 2;
    let mut spotify = SimulatedSpotify::with_playlist(&[&file.uri]);
    spotify.play_on_desktop(0, halfway.as_millis() as i64, NOW_MS);
    let id = device_id("verification", Variant::TakesLocalFiles);
    let mut receiver = Receiver::new(device_info(Variant::TakesLocalFiles, &id, "made-up-client"), "made-up-session".into(), Some(music.clone()));
    let transfer = serde_json::from_str(&spotify.transfer(NOW_MS)).context("the transfer can't be read")?;
    let outcome = receiver.receive(transfer, NOW_MS);
    let Some(PlayerAction::Load { file: found, position_ms, .. }) = outcome.action else { bail!("the transfer is refused") };
    if found.path != file.path || u128::from(position_ms) != halfway.as_millis() {
        bail!("the transfer leads to another file or place");
    }
    spotify.receive_state(&receiver.put_state(PutStateReason::PLAYER_STATE_CHANGED, NOW_MS).write_to_bytes()?)?;
    let state = spotify.state();
    let is_same = state.track.uri == file.uri && state.track.metadata.get("title") == Some(&file.title) && state.duration as u128 == file.length.as_millis();
    if spotify.active_device() == DESKTOP || !is_same {
        bail!("the state sent back is of another song");
    }
    Ok(())
}

fn count(music: &MusicFolder, is_so: impl Fn(&MusicFile) -> bool) -> usize {
    music.files.iter().filter(|f| is_so(f)).count()
}

fn all_kinds(music: &MusicFolder) -> impl Iterator<Item = String> + '_ {
    let paths = music.files.iter().map(|f| &f.path).chain(music.left_out.iter().map(|(path, _)| path));
    paths.map(|path| format!(".{}", extension(path)))
}

fn extension(path: &Path) -> String {
    path.extension().unwrap_or_default().to_string_lossy().to_lowercase()
}

/// "61 .mp3, 14 .m4a"
fn counts(things: impl Iterator<Item = String>) -> String {
    let mut counted: BTreeMap<String, usize> = BTreeMap::new();
    things.for_each(|thing| *counted.entry(thing).or_default() += 1);
    counted.iter().map(|(thing, n)| format!("{n} {thing}")).collect::<Vec<_>>().join(", ")
}

//! Write a library file full of made-up music, as a sync leaves it, for
//! checks that need one (Kiln's tools/check-update.sh):
//! `cargo run --example made_up_library -- FILE`

use markify_library::fake::{synthetic, FakeClient, FakeSpotify, SyntheticSpec};
use markify_library::{Library, SyncOptions};

fn main() {
    let file = std::env::args().nth(1).expect("which file to write");
    let spec = SyntheticSpec { tracks: 600, playlists: 24, saved_albums: 12, followed_artists: 12, plays: 30, ..Default::default() };
    let spotify = FakeSpotify::new(synthetic(&spec));
    let mut library = Library::open(file).expect("a library");
    library.sync_typed(&FakeClient(&spotify), &SyncOptions::default(), &mut |_| {}).expect("a sync");
}

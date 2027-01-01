//! A folder of made-up, silent music files with covers, for
//! `MARKIFY_FIXTURE_LOCAL`:
//! `cargo run -p markify-core --example local_files_demo -- <new folder>`

use markify_local_files::synthetic::{write_mp3, write_mp3_with_cover, Ears, SongTags};
use std::io::Cursor;
use std::path::Path;

/// Artist, album, title, seconds
const SONGS: [(&str, &str, &str, f64); 9] = [
    ("Nora Vale", "Kitchen Tapes", "First Light", 161.),
    ("Nora Vale", "Kitchen Tapes", "Salt on the Window", 204.),
    ("The Paper Kites Club", "Rooftop Sessions", "Every Quiet City", 187.),
    ("The Paper Kites Club", "Rooftop Sessions", "Lanterns (Live)", 243.),
    ("Óskar Lind", "Norðurljós", "Hægt og hljótt", 219.),
    ("Mira & June", "", "Voice Memo, March", 74.),
    ("DJ Halogen", "Garage Edits", "Late Bus (Extended Mix)", 352.),
    // Two takes of one song: a row that names neither album could be either
    ("Harbour Lights", "Live at the Pier", "Winter Song", 198.),
    ("Harbour Lights", "Demos", "Winter Song", 197.),
];

fn main() -> anyhow::Result<()> {
    let folder = std::env::args().nth(1).expect("which folder to make");
    let folder = Path::new(&folder);
    anyhow::ensure!(!folder.exists(), "{} is there already", folder.display());
    std::fs::create_dir_all(folder.join("More"))?;
    for (i, (artist, album, title, seconds)) in SONGS.into_iter().enumerate() {
        let inside = if i < 6 { folder.to_path_buf() } else { folder.join("More") };
        let path = inside.join(format!("{:02}.mp3", i + 1));
        let tags = Some(SongTags { artist, album, title });
        if album.is_empty() {
            // One without a cover
            write_mp3(&path, tags, seconds, 44_100, Ears::Stereo);
            continue;
        }
        let seed = album.bytes().fold(7, |n: u64, b| n.wrapping_mul(31) + u64::from(b));
        let mut png = Cursor::new(Vec::new());
        markify_core::fixture::cover(seed, 300).write_to(&mut png, image::ImageFormat::Png)?;
        write_mp3_with_cover(&path, tags, seconds, 44_100, Ears::Stereo, Some(png.get_ref()));
    }
    std::fs::write(folder.join("More").join("broken.mp3"), b"not music")?;
    Ok(())
}

//! `spotify:local:<artist>:<album>:<title>:<seconds>`: all that Spotify says
//! about a local song. It has no path in it.

use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalSongUri {
    pub artist: String,
    pub album: String,
    pub title: String,
    pub seconds: u64,
}

impl LocalSongUri {
    /// `None`: not a local song's URI
    pub fn parse(uri: &str) -> Option<LocalSongUri> {
        let mut parts = uri.strip_prefix("spotify:local:")?.split(':');
        let mut text = || parts.next().map(unescaped);
        let (artist, album, title) = (text()?, text()?, text()?);
        let seconds = parts.next()?.parse().unwrap_or(0);
        parts.next().is_none().then_some(LocalSongUri { artist, album, title, seconds })
    }
}

/// As librespot spells them, after Spotify: `+` for a space, `%C3%A9` for é
impl fmt::Display for LocalSongUri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let escaped = |s: &str| form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
        write!(f, "spotify:local:{}:{}:{}:{}", escaped(&self.artist), escaped(&self.album), escaped(&self.title), self.seconds)
    }
}

fn unescaped(part: &str) -> String {
    // A bare "&" or "=" would end the value for `form_urlencoded`
    let part = part.replace('&', "%26").replace('=', "%3D");
    form_urlencoded::parse(part.as_bytes()).next().map(|(text, _)| text.into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_uri_survives_the_round_trip() {
        for (artist, title) in [("Björk & Co.", "50% = half: why?"), ("", "+1"), ("一", "a/b;c")] {
            let song = LocalSongUri { artist: artist.into(), album: String::new(), title: title.into(), seconds: 61 };
            assert_eq!(LocalSongUri::parse(&song.to_string()), Some(song));
        }
        let loose = LocalSongUri::parse("spotify:local:A&B:%20:x=y:7").unwrap();
        assert_eq!((loose.artist.as_str(), loose.album.as_str(), loose.title.as_str()), ("A&B", " ", "x=y"));
        for other in ["spotify:track:x", "spotify:local:a:b:c", "spotify:local:a:b:c:1:2"] {
            assert_eq!(LocalSongUri::parse(other), None, "{other}");
        }
    }
}

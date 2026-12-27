use serafin_engine::links::{parse, Link, Service};
use serafin_sources::ItemKind;

#[test]
fn parses() {
    let is = |text: &str, service, kind, id: &str, country: &str| {
        assert_eq!(parse(text), Some(Link { service, kind, id: id.into(), country: country.into() }), "{text}");
    };
    is("https://youtu.be/dQw4w9WgXcQ?si=x", Service::YouTube, ItemKind::Song, "dQw4w9WgXcQ", "us");
    is("music.youtube.com/watch?v=dQw4w9WgXcQ&list=RD1", Service::YouTube, ItemKind::Song, "dQw4w9WgXcQ", "us");
    is("https://www.youtube.com/playlist?list=PL1", Service::YouTube, ItemKind::Playlist, "PL1", "us");
    is("https://music.youtube.com/browse/MPREb_1", Service::YouTube, ItemKind::Album, "MPREb_1", "us");
    is("https://www.youtube.com/@jawed/videos", Service::YouTube, ItemKind::Artist, "@jawed", "us");
    is("https://www.youtube.com/c/blender", Service::YouTube, ItemKind::Artist, "c/blender", "us");
    is("https://open.spotify.com/intl-de/track/4PTG?si=a", Service::Spotify, ItemKind::Song, "4PTG", "us");
    is("spotify:album:6N9", Service::Spotify, ItemKind::Album, "6N9", "us");
    is("https://music.apple.com/de/album/x/1?i=2", Service::Apple, ItemKind::Song, "2", "de");
    is("https://music.apple.com/us/album/x/1", Service::Apple, ItemKind::Album, "1", "us");
    for junk in ["https://music.apple.com/us/playlist/x/pl.abc", "https://example.com/watch?v=1", "never gonna give you up", "", "spotify:", "youtu.be"] {
        assert_eq!(parse(junk), None, "{junk}");
    }
}

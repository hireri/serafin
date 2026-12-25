//! Sources speak their own ids; outside, an id carries its source (`jellyfin-2aa5:abc`). YouTube Music's stay bare, as
//! they are in everything saved before there were other sources. For the same reason a YouTube Music track says it is
//! from "youtube", though the source is called "yt" everywhere else.

use serafin_sources::{Item, Page, Section, Track};

pub fn id(raw: String, source: &str) -> String {
    if source == "yt" || raw.is_empty() { raw } else { format!("{source}:{raw}") }
}

pub fn item(i: Item, source: &str) -> Item {
    Item { id: id(i.id, source), artist_id: i.artist_id.map(|a| id(a, source)), album_id: i.album_id.map(|a| id(a, source)), source: Some(source.into()), ..i }
}

pub fn track(t: Track, source: &str) -> Track {
    let name = if source == "yt" { "youtube" } else { source };
    Track { id: id(t.id, source), artist_id: t.artist_id.map(|a| id(a, source)), album_id: t.album_id.map(|a| id(a, source)), source: name.into(), ..t }
}

pub fn section(s: Section, source: &str) -> Section {
    Section { items: s.items.into_iter().map(|i| item(i, source)).collect(), source: Some(source.into()), ..s }
}

pub fn page(p: Page, source: &str) -> Page {
    Page {
        item: item(p.item, source),
        tracks: p.tracks.into_iter().map(|t| track(t, source)).collect(),
        sections: p.sections.into_iter().map(|s| section(s, source)).collect(),
        channel_id: p.channel_id.map(|c| id(c, source)),
        ..p
    }
}

/// A song in a list, as something to play.
pub fn track_of(i: Item) -> Track {
    Track {
        id: i.id,
        title: i.title,
        artists: i.subtitle.unwrap_or_default().split(", ").filter(|a| !a.trim().is_empty()).map(str::to_string).collect(),
        album: i.album,
        duration_sec: i.duration_sec,
        thumbnail: i.thumbnail,
        source: i.source.filter(|s| s != "yt").unwrap_or_else(|| "youtube".into()),
        artist_id: i.artist_id,
        album_id: i.album_id,
        explicit: i.explicit,
        video: i.video,
        ..Default::default()
    }
}

pub fn item_of(t: Track) -> Item {
    Item {
        id: t.id,
        title: t.title,
        subtitle: Some(t.artists.join(", ")),
        album: t.album,
        duration_sec: t.duration_sec,
        thumbnail: t.thumbnail,
        source: Some(if t.source == "youtube" { "yt".into() } else { t.source }),
        artist_id: t.artist_id,
        album_id: t.album_id,
        explicit: t.explicit,
        video: t.video,
        ..Default::default()
    }
}

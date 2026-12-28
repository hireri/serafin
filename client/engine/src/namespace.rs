//! Sources speak their own ids; outside, an id carries its source (`jellyfin-2aa5:abc`). YouTube Music's stay bare, as
//! they are in everything saved before there were other sources. For the same reason a YouTube Music track says it is
//! from "youtube", though the source is called "yt" everywhere else.

use serafin_sources::{Item, Page, Section, Track};

pub fn id(raw: String, source: &str) -> String {
    if source == "yt" || raw.is_empty() { raw } else { format!("{source}:{raw}") }
}

pub fn item(i: Item, source: &str) -> Item {
    Item { id: id(i.id, source), artist_ids: ids(i.artist_ids, source), artist_id: i.artist_id.map(|a| id(a, source)), album_id: i.album_id.map(|a| id(a, source)), source: Some(source.into()), ..i }
}

pub fn track(t: Track, source: &str) -> Track {
    let name = if source == "yt" { "youtube" } else { source };
    Track { id: id(t.id, source), artist_ids: ids(t.artist_ids, source), artist_id: t.artist_id.map(|a| id(a, source)), album_id: t.album_id.map(|a| id(a, source)), source: name.into(), ..t }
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

/// Ids used to be picked per device, so a play can name a server this one doesn't know: synced from another, or counted
/// here while following it. With one server of that kind here it is the same one. `known` is this device's (id, kind) pairs.
// ponytail: only for plays logged before ids named the user (`rekey`); it can't tell two old servers apart.
pub fn adopt(t: &mut Track, known: &[(String, String)]) {
    // Only the random ids (four digits) of older versions: a longer one names a user, and another is another.
    let Some((kind, _)) = t.source.split_once('-').filter(|(k, tag)| matches!(*k, "jellyfin" | "navidrome") && tag.len() == 4) else { return };
    let mut mine = known.iter().filter(|s| s.1 == kind);
    let (Some((here, _)), None) = (mine.next(), mine.next()) else { return };
    if known.iter().any(|s| s.0 == t.source) {
        return;
    }
    let there = format!("{}:", t.source);
    let move_over = |v: &mut String| {
        if let Some(raw) = v.strip_prefix(&there) {
            *v = id(raw.into(), here);
        }
    };
    move_over(&mut t.id);
    t.artist_id.iter_mut().chain(&mut t.album_id).chain(&mut t.artist_ids).for_each(move_over);
    t.source = here.clone();
}

fn ids(all: Vec<String>, source: &str) -> Vec<String> {
    all.into_iter().map(|a| if a.is_empty() { a } else { id(a, source) }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_unknown_server_id_is_taken_for_the_one_here() {
        let known = [("jellyfin-1111".to_string(), "jellyfin".to_string())];
        let mut t = Track { id: "jellyfin-2222:a".into(), album_id: Some("jellyfin-2222:b".into()), source: "jellyfin-2222".into(), ..Default::default() };
        adopt(&mut t, &known);
        assert_eq!((t.id.as_str(), t.album_id.as_deref(), t.source.as_str()), ("jellyfin-1111:a", Some("jellyfin-1111:b"), "jellyfin-1111"));
        let two = [known[0].clone(), ("jellyfin-3333".to_string(), "jellyfin".to_string())];
        let mut t = Track { id: "jellyfin-2222:a".into(), source: "jellyfin-2222".into(), ..Default::default() };
        adopt(&mut t, &two);
        assert_eq!(t.source, "jellyfin-2222");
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
        artist_ids: i.artist_ids,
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
        artist_ids: t.artist_ids,
        album_id: t.album_id,
        explicit: t.explicit,
        video: t.video,
        ..Default::default()
    }
}

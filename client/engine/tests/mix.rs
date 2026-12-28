use serafin_engine::matching::{best, normalized, same_edit, Wanted};
use serafin_engine::mix::*;
use serafin_sources::{Item, ItemKind, Section, Track};

fn item(id: &str, kind: ItemKind, title: &str, by: &str) -> Item {
    Item { id: id.into(), kind, title: title.into(), subtitle: Some(by.into()), ..Default::default() }
}

fn ids(items: &[Item]) -> Vec<&str> {
    items.iter().map(|i| i.id.as_str()).collect()
}

#[test]
fn home_mixes_shelves_and_keeps_the_rest() {
    let sec = |src: &str, title: &str, shelf: Option<&str>, ids: &[&str]| Section {
        title: title.into(),
        shelf: shelf.map(Into::into),
        source: Some(src.into()),
        items: ids.iter().map(|i| item(i, ItemKind::Album, i, "")).collect(),
    };
    let got = || {
        vec![
            vec![sec("yt", "Listen again", Some("continue"), &["y1", "y2"]), sec("yt", "Jazz", None, &["y3"])],
            vec![sec("nd", "Continue listening", Some("continue"), &["n1", "n2"]), sec("nd", "Recently added", Some("recent"), &["n3"])],
        ]
    };
    let mixed = merge_home(got(), false);
    assert_eq!(mixed.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Continue listening", "Recently added", "Jazz"]);
    assert_eq!(ids(&mixed[0].items), ["y1", "n1", "y2", "n2"]);
    assert_eq!((mixed[0].source.as_deref(), mixed[2].source.as_deref()), (None, Some("yt")));
    assert_eq!(merge_home(got(), true).len(), 4);
}

#[test]
fn duplicates_ignore_spelling_but_not_versions_or_scripts() {
    let song = |id, title, by| item(id, ItemKind::Song, title, by);
    let out = dedupe(vec![
        song("a", "Café del Mar", "Energy 52"),
        song("b", "cafe del mar!", "ENERGY 52"),
        song("c", "Café del Mar (Live)", "Energy 52"),
        song("d", "夜に駆ける", "YOASOBI"),
        song("e", "アイドル", "YOASOBI"),
        song("f", "???", "X"),
        song("g", "!!!", "X"),
    ]);
    assert_eq!(ids(&out), ["a", "c", "d", "e", "f", "g"]);
}

#[test]
fn the_exact_match_ranks_first_and_artists_merge() {
    let library = vec![item("j1", ItemKind::Song, "Creep (Acoustic Cover)", "Someone Else"), item("j2", ItemKind::Artist, "Radiohead", "Rock")];
    let video = Item { video: true, ..item("y1", ItemKind::Song, "Creep - Lyrics", "Fan Channel") };
    let yt = vec![video, item("y2", ItemKind::Song, "Creep", "Radiohead"), item("y3", ItemKind::Artist, "Radiohead", "")];
    let out = rank("radiohead creep", vec![(true, library), (false, yt)]);
    assert_eq!(out[0].id, "y2");
    assert_eq!(out.iter().filter(|i| i.kind == ItemKind::Artist).map(|i| i.id.as_str()).collect::<Vec<_>>(), ["j2"]);
}

fn track(id: &str, title: &str, artist: &str, secs: u32) -> Track {
    Track { id: id.into(), title: title.into(), artists: vec![artist.into()], duration_sec: Some(secs), ..Default::default() }
}

#[test]
fn a_stand_in_is_the_same_edit() {
    let hits = vec![track("long", "Song", "Artist", 215), track("live", "Song (Live)", "Artist", 200), track("same", "Song", "Artist", 202)];
    assert_eq!(same_edit(hits.clone(), "Song", "Artist", Some(200)).unwrap().id, "same");
    assert!(same_edit(hits[..2].to_vec(), "Song", "Artist", Some(200)).is_none());
}

#[test]
fn matches_look_past_decoration_but_not_other_songs() {
    let find = |title, artist, secs, hits| best(hits, &Wanted { title, artist, seconds: Some(secs), album: None, no: None }).map(|t: Track| t.id);
    assert_eq!(find("Señorita (feat. B)", "A, B", 190, vec![track("x", "A - Senorita [Official Video]", "A", 192)]).as_deref(), Some("x"));
    // A cover: the same title, someone else, another length.
    assert_eq!(find("Hurt", "Johnny Cash", 218, vec![track("x", "Hurt", "Nine Inch Nails", 373)]), None);
    assert_eq!(find("Hurt", "Johnny Cash", 218, vec![track("x", "Hurt", "Mr. Karaoke", 230)]), None);
    assert_eq!(find("Song (Remix)", "A", 200, vec![track("x", "Song", "A", 200)]), None);
    assert_eq!(find("夜に駆ける", "YOASOBI", 261, vec![track("w", "群青", "YOASOBI", 261), track("x", "夜に駆ける", "YOASOBI", 262)]).as_deref(), Some("x"));
    assert_eq!(normalized("  Beyoncé—HALO! "), "beyonce halo");
}

#[test]
fn songs_named_in_another_script() {
    use serafin_engine::matching::{claim, on_album, upload};
    let hit = |title: &str, artist: &str, secs| Track { title: title.into(), artists: vec![artist.into()], duration_sec: Some(secs), ..Default::default() };
    let want = |title: &'static str, artist: &'static str, secs| Wanted { title, artist, seconds: Some(secs), album: None, no: None };
    // Both names in one title, and a Japanese title spelled out.
    assert!(best(vec![hit("あなぐらぐらし - Hole dwelling", "KIKUO", 366)], &want("Hole Dwelling", "Kikuo", 365)).is_some());
    assert!(best(vec![hit("東京へ行こう", "Band", 200)], &want("Tokyo e Ikou", "Band", 200)).is_some());
    assert!(best(vec![hit("Привет", "Band", 200)], &want("Hello", "Band", 200)).is_none());
    // On its own album a translated title is told by its length, unless two are as long.
    let album = |b| vec![hit("勇者", "YOASOBI", 194), hit("祝福", "YOASOBI", b), hit("Seventeen", "YOASOBI", 194)];
    assert_eq!(on_album(album(210), &want("The Brave", "YOASOBI", 194)).unwrap().title, "勇者");
    assert!(on_album(album(195), &want("The Brave", "YOASOBI", 194)).is_none());
    let second = Wanted { no: Some(2), ..want("The Blessing", "YOASOBI", 194) };
    assert_eq!(on_album(album(195), &second).unwrap().title, "祝福");
    // A track of the album goes to one song only, and the places of the others stay.
    let mut tracks = album(210);
    for (i, t) in tracks.iter_mut().enumerate() {
        t.id = i.to_string();
    }
    assert!(claim(&mut tracks, &want("The Brave", "YOASOBI", 194)).is_some());
    assert!(claim(&mut tracks, &want("The Brave", "YOASOBI", 194)).is_none());
    assert_eq!(claim(&mut tracks, &want("祝福", "YOASOBI", 210)).unwrap().id, "1");
    // An upload has to name the song and the artist, and be as long.
    let of = |title: &str, by: &str, secs| upload(vec![hit(title, by, secs)], &want("Lost Song", "Band", 200)).is_some();
    assert!(of("Band - Lost Song (Official Video)", "Some Label", 201) && of("Lost Song", "Band", 200));
    assert!(!of("Lost Song", "Someone", 200) && !of("Band - Lost Song (cover)", "Someone", 200) && !of("Band - Lost Song", "Band", 260));
}

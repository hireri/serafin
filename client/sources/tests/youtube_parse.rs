use serafin_sources::{youtube::parse, ItemKind};
use serde_json::json;

fn linked(text: &str, id: &str, page: &str) -> serde_json::Value {
    json!({"text": text, "navigationEndpoint": {"browseEndpoint": {"browseId": id,
        "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": page}}}}})
}

#[test]
fn rows_and_cards() {
    let column = |runs: serde_json::Value| json!({"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": runs}}});
    let reply = json!({"a": [{"musicResponsiveListItemRenderer": {
        "playlistItemData": {"videoId": "v1"},
        "flexColumns": [
            column(json!([{"text": "Song title"}])),
            column(json!([{"text": "Song"}, {"text": " • "}, linked("Band", "UC1", "MUSIC_PAGE_TYPE_ARTIST"), {"text": " • "}, linked("LP", "MPREb_1", "MUSIC_PAGE_TYPE_ALBUM"), {"text": " • "}, {"text": "3:07"}])),
        ],
        "badges": [{"musicInlineBadgeRenderer": {"icon": {"iconType": "MUSIC_EXPLICIT_BADGE"}}}],
    }}, {"musicTwoRowItemRenderer": {
        "title": {"runs": [{"text": "LP"}]},
        "subtitle": {"runs": [{"text": "Album"}, {"text": " • "}, {"text": "2024"}]},
        "navigationEndpoint": linked("", "MPREb_1", "MUSIC_PAGE_TYPE_ALBUM")["navigationEndpoint"],
        "thumbnailRenderer": {"thumbnails": [{"url": "small", "width": 60}, {"url": "big", "width": 544}]},
    }}]});
    let items = parse::items(&reply, "yt");
    let (song, album) = (&items[0], &items[1]);
    assert_eq!((song.id.as_str(), song.subtitle.as_deref(), song.album_id.as_deref(), song.duration_sec, song.explicit), ("v1", Some("Band"), Some("MPREb_1"), Some(187), true));
    assert_eq!((album.kind, album.id.as_str(), album.subtitle.as_deref(), album.thumbnail.as_deref()), (ItemKind::Album, "MPREb_1", Some("Album • 2024"), Some("big")));
    assert_eq!(parse::duration("1:02:03"), Some(3723));
}

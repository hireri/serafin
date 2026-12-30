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
        "menu": {"menuRenderer": {"items": [{"navigationEndpoint": {"watchEndpoint": {"musicVideoType": "MUSIC_VIDEO_TYPE_OMV"}}}]}},
        "overlay": {"musicItemThumbnailOverlayRenderer": {"content": {"musicPlayButtonRenderer": {"playNavigationEndpoint": {"watchEndpoint": {"musicVideoType": "MUSIC_VIDEO_TYPE_ATV"}}}}}},
    }}, {"musicTwoRowItemRenderer": {
        "title": {"runs": [{"text": "LP"}]},
        "subtitle": {"runs": [{"text": "Album"}, {"text": " • "}, {"text": "2024"}]},
        "navigationEndpoint": linked("", "MPREb_1", "MUSIC_PAGE_TYPE_ALBUM")["navigationEndpoint"],
        "thumbnailRenderer": {"thumbnails": [{"url": "small", "width": 60}, {"url": "big", "width": 544}]},
    }}, {"musicTwoRowItemRenderer": {
        "title": {"runs": [{"text": "Episode 1"}]},
        "navigationEndpoint": linked("", "MPEDv2", "MUSIC_PAGE_TYPE_NON_MUSIC_AUDIO_TRACK_PAGE")["navigationEndpoint"],
        "thumbnailOverlay": {"playNavigationEndpoint": {"watchEndpoint": {"videoId": "v2", "musicVideoType": "MUSIC_VIDEO_TYPE_PODCAST_EPISODE"}}},
    }}]});
    let items = parse::items(&reply, "yt");
    let (song, album, episode) = (&items[0], &items[1], &items[2]);
    assert_eq!((episode.kind, episode.id.as_str(), episode.video), (ItemKind::Song, "v2", false));
    assert_eq!((song.id.as_str(), song.subtitle.as_deref(), song.album_id.as_deref(), song.duration_sec, song.explicit, song.video), ("v1", Some("Band"), Some("MPREb_1"), Some(187), true, false));
    assert_eq!((album.kind, album.id.as_str(), album.subtitle.as_deref(), album.thumbnail.as_deref()), (ItemKind::Album, "MPREb_1", Some("Album • 2024"), Some("big")));
    assert_eq!(parse::duration("1:02:03"), Some(3723));
}

#[test]
fn visitor_data_from_either_place() {
    let mut json = json!([[0, 0, [[[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, "Cgt2"]]]]]);
    assert_eq!(parse::sw_visitor_data(&format!(")]}}'\n{json}")).as_deref(), Some("Cgt2"));
    json[0] = json!(null);
    assert_eq!(parse::sw_visitor_data(&format!(")]}}'\n{json}")), None);
    assert_eq!(parse::page_visitor_data(r#"ytcfg.set({"VISITOR_DATA": "Cgt3"})"#).as_deref(), Some("Cgt3"));
}

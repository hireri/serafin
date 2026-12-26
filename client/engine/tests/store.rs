use serafin_engine::store::*;

fn dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("serafin-engine-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn settings_written_by_kotlin_survive_a_round_trip() {
    // name="on" true, name="n" int 30, name="f" 0.5f, name="s" "AUTO", name="d" a double, which this side has no use for.
    let file = b"\x0a\x08\x0a\x02on\x12\x02\x08\x01\x0a\x07\x0a\x01n\x12\x02\x18\x1e\x0a\x0a\x0a\x01f\x12\x05\x15\x00\x00\x00\x3f\x0a\x0b\x0a\x01s\x12\x06\x2a\x04AUTO\x0a\x0e\x0a\x01d\x12\x09\x39\x00\x00\x00\x00\x00\x00\xf0\x3f";
    let p = Prefs::decode(file).unwrap();
    assert_eq!((p.bool("on"), p.int("n"), p.float("f"), p.str("s")), (Some(true), Some(30), Some(0.5), Some("AUTO")));
    let again = Prefs::decode(&p.encode()).unwrap();
    assert_eq!(p.0, again.0);
    assert_eq!(p.encode().len(), file.len());
}

#[test]
fn an_update_keeps_what_it_does_not_know() {
    let store = Store::new(dir("keep"));
    std::fs::write(store.dir.join("credentials.json"), r#"{"youtube":{"cookie":"c"},"future":{"a":1},"sources":[{"id":"j","type":"jellyfin","name":"J"}]}"#).unwrap();
    store.update(|c| c.youtube_home = false).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(store.dir.join("credentials.json")).unwrap()).unwrap();
    assert_eq!((&v["future"]["a"], &v["youtube"]["cookie"], &v["youtubeHome"], &v["sources"][0]["scrobbleVia"]), (&1.into(), &"c".into(), &false.into(), &"serafin".into()));
}

#[test]
fn an_unreadable_file_is_set_aside() {
    let store = Store::new(dir("bad"));
    std::fs::write(store.dir.join("credentials.json"), "{oops").unwrap();
    assert!(store.creds().unwrap().youtube.is_none());
    let kept = std::fs::read_dir(&store.dir).unwrap().flatten().find(|f| f.file_name().to_string_lossy().contains(".bad-")).unwrap();
    assert_eq!(std::fs::read_to_string(kept.path()).unwrap(), "{oops");
}

#[test]
fn damaged_settings_are_kept_not_overwritten() {
    let store = Store::new(std::env::temp_dir().join(format!("serafin-damaged-{}", std::process::id())));
    std::fs::create_dir_all(&store.dir).unwrap();
    std::fs::write(store.dir.join("settings.preferences_pb"), b"\x0a\xff").unwrap();
    store.update_prefs(|p| p.set("audioQuality", Some(Pref::Str("HIGH".into())))).unwrap();
    assert_eq!(store.prefs().str("audioQuality"), Some("HIGH"));
    let kept = std::fs::read_dir(&store.dir).unwrap().flatten().find(|f| f.file_name().to_string_lossy().contains(".bad-")).unwrap();
    assert_eq!(std::fs::read(kept.path()).unwrap(), b"\x0a\xff");
    std::fs::remove_dir_all(&store.dir).unwrap();
}

//! The calls the app makes, by the paths the Kotlin daemon had for them.

use crate::links::{self, Service};
use crate::matching::{self, normalized, Wanted};
use crate::own::{self, Own};
use crate::mix::{interleave, liked_item};
use crate::registry::{Change, Live};
use crate::scrobble::Play as Scrobble;
use crate::store::now_ms;
use crate::{guard, fan, kind_of, lyrics, namespace as ns, radio, say, settings, within, Engine, Result};
use serafin_sources::{Error, Held, Item, ItemKind, Page, Play, Playback, Playlists, Track};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

fn out(v: impl Serialize) -> Result<Value> {
    serde_json::to_value(v).map_err(say)
}

fn read<T: DeserializeOwned>(body: &Value) -> Result<T> {
    T::deserialize(body).map_err(|e| format!("Invalid request: {e}"))
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (vec![], 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| std::str::from_utf8(b.get(i + 1..i + 3)?).ok().and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

const NONE: Result<Value> = Ok(Value::Null);

fn unsupported() -> String {
    say(Error::Unsupported)
}

/// What a song is called, for the lyrics providers.
#[derive(Clone, Default)]
pub struct Song {
    pub id: String,
    /// Its match on YouTube Music, when it is from elsewhere.
    pub video: String,
    pub title: String,
    pub artist: String,
    pub seconds: Option<u32>,
    pub album: String,
    pub cover: String,
}

impl Engine {
    pub fn call(self: &Arc<Self>, method: &str, path: &str, body: &Value) -> Result<Value> {
        guard(|| self.route(method, path, body))
    }

    fn route(self: &Arc<Self>, method: &str, path: &str, body: &Value) -> Result<Value> {
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let query: HashMap<&str, String> = query.split('&').filter_map(|p| p.split_once('=')).map(|(k, v)| (k, decode(v))).collect();
        let q = |k: &str| query.get(k).map_or("", String::as_str);
        let on = q("on") == "true";
        let parts: Vec<String> = path.split('/').skip(1).map(decode).collect();
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        match (method, &parts[..]) {
            ("GET", ["settings"]) => Ok(settings::get(&self.store.prefs())),
            ("PUT", ["settings"]) => {
                if settings::update(&self.store, &self.java, body)? {
                    self.registry.drop("yt");
                }
                Ok(settings::get(&self.store.prefs()))
            }

            ("GET", ["lastfm"]) => self.lastfm.get(),
            ("PUT", ["lastfm", "key"]) => self.lastfm.set_key(body),
            ("PUT", ["lastfm"]) => self.lastfm.update(body),
            ("POST", ["lastfm", "auth", "start"]) => self.lastfm.start(),
            ("POST", ["lastfm", "auth", "finish"]) => self.lastfm.finish(),
            ("DELETE", ["lastfm", "login"]) => self.lastfm.logout(),
            ("POST", ["lastfm", "now-playing"]) => out(self.lastfm.now_playing(&read::<Scrobble>(body)?)?),
            ("POST", ["lastfm", "scrobble"]) => out(self.lastfm.scrobble(&read::<Scrobble>(body)?)?),
            ("POST", ["lastfm", "love"]) => out(self.lastfm.love(&read::<Scrobble>(body)?)?),
            ("GET", ["listenbrainz"]) => self.listenbrainz.get(),
            ("PUT", ["listenbrainz"]) => self.listenbrainz.update(body),
            ("POST", ["listenbrainz", "auth", "start"]) => self.listenbrainz.start(),
            ("POST", ["listenbrainz", "auth", "finish"]) => {
                self.listenbrainz.reply(body["query"].as_str().unwrap_or_default())?;
                self.listenbrainz.get()
            }
            ("DELETE", ["listenbrainz", "login"]) => self.listenbrainz.logout(),
            ("POST", ["listenbrainz", "now-playing"]) => out(self.listenbrainz.now_playing(&read::<Scrobble>(body)?)?),
            ("POST", ["listenbrainz", "scrobble"]) => out(self.listenbrainz.scrobble(&read::<Scrobble>(body)?)?),

            ("GET", ["auth", "status"]) => {
                let me = self.clone();
                let both = fan(vec!["yt", "spotify"], Duration::from_secs(60), move |id| me.account(id));
                let mut both = both.into_iter().map(|r| r.unwrap_or_else(|| json!({ "loggedIn": true, "error": "Took too long to answer" })));
                Ok(json!({ "youtube": both.next(), "spotify": both.next() }))
            }
            ("POST" | "DELETE", ["auth", service]) => self.auth(method == "POST", service, body),

            ("GET", ["sources"]) => self.registry.list(),
            ("POST", ["sources"]) => self.registry.add(read(body)?),
            ("POST", ["sources", "test"]) => self.registry.try_out(read(body)?),
            ("PUT", ["sources", "order"]) => self.registry.reorder(read(body)?),
            ("PUT", ["sources", id]) => {
                let change: Change = read(body)?;
                if change.enabled == Some(false) {
                    self.snapshot(id)?;
                }
                self.registry.change(id, change)
            }
            ("DELETE", ["sources", id]) => {
                self.registry.remove(id)?;
                for kind in ["playlists", "albums", "artists", "songs"] {
                    let _ = std::fs::remove_file(self.store.dir.join("library").join(format!("{id}-{kind}.json")));
                }
                NONE
            }
            ("POST", ["sources", id, "test"]) => self.registry.test(id),
            ("POST", ["sources", id, "ping"]) => {
                let live = self.registry.get(id)?;
                Ok(json!({ "ok": within(Duration::from_secs(8), move || live.source.ping()) == Some(true) }))
            }

            ("GET", ["mix", "home"]) => out(self.home(q("layout") == "separate")?),
            ("GET", ["mix", "search"]) => out(self.songs(q("q"))?),
            ("GET", ["mix", "search", "items"]) => {
                let kind = if q("type").is_empty() { ItemKind::Song } else { kind_of(q("type"))? };
                out(self.search(q("q"), kind, q("page").parse().unwrap_or(0))?)
            }
            ("GET", ["mix", "suggest"]) => self.suggest(q("q")),
            ("GET", ["mix", "library", kind]) => out(self.library(kind)?),
            ("GET", ["mix", "link"]) => out(self.link(q("url"))?),
            ("GET", ["mix", "match"]) => {
                let (title, artist) = (q("title"), q("artist"));
                let mut hits = self.songs(&format!("{title} {}", artist.split(',').next().unwrap_or_default()))?;
                // YouTube stands in unless it is what failed; Spotify only where the app plays it itself.
                hits.retain(|t| match t.source.as_str() {
                    "youtube" => q("youtube") == "true",
                    "spotify" => q("spotify") == "true",
                    _ => true,
                });
                out(Vec::from_iter(matching::same_edit(hits, title, artist, q("duration").parse().ok())))
            }

            ("GET", ["source", s, "random"]) => {
                let live = self.registry.get(s)?;
                out(random(&live)?)
            }
            ("GET", ["source", s, "library", kind]) => {
                let live = self.registry.get(s)?;
                let items = live.source.library().map(|l| l.saved(kind_of(kind)?).map_err(say)).transpose()?.unwrap_or_default();
                out(items.into_iter().map(|i| ns::item(i, s)).collect::<Vec<_>>())
            }

            (_, ["music", "syncplay", s, rest @ ..]) => {
                let live = self.registry.get(s)?;
                match (method, rest) {
                    ("GET", ["groups"]) => live.syncplay()?.groups(),
                    ("POST", ["new"]) => {
                        let name = q("name").trim();
                        Ok(json!({ "id": live.syncplay()?.create(if name.is_empty() { "Serafin" } else { name })? }))
                    }
                    ("POST", ["join", group]) => live.syncplay()?.join(group).map(|_| json!({})),
                    ("POST", ["leave"]) => live.syncplay()?.leave().map(|_| json!({})),
                    ("POST", ["cmd"]) => live.syncplay()?.command(body).map(|_| json!({})),
                    ("GET", ["events"]) => Ok(live.syncplay()?.events(q("after").parse().unwrap_or(0), q("wait").parse().unwrap_or(25))),
                    ("GET", ["tracks"]) => {
                        let ids: Vec<String> = q("ids").split(',').filter(|i| !i.trim().is_empty()).map(str::to_string).collect();
                        out(self.tracks(live.jellyfin()?.tracks_by_ids(&ids).map_err(say)?, s))
                    }
                    _ => Err(format!("No such call: {method} {path}")),
                }
            }

            ("GET", ["music", "song", id]) => {
                let (live, id) = self.registry.of(id)?;
                let yt = live.youtube.as_ref().ok_or_else(unsupported)?;
                out(ns::track(yt.song(&id).map_err(say)?, &live.id))
            }
            // Serafin's own playlists, before those of the sources.
            ("GET", ["own", "have"]) => {
                let (me, have) = self.own.have()?;
                Ok(json!({ "me": me, "have": have }))
            }
            ("POST", ["own", "since"]) => out(self.own.since(read(body)?)?),
            ("POST", ["own", "merge"]) => {
                let (changed, gap) = self.own.merge(read(body)?)?;
                Ok(json!({ "changed": changed, "gap": gap }))
            }
            ("POST", ["music", "playlist"]) if body["source"] == own::SOURCE => {
                let tracks: Vec<Track> = read(&body["tracks"])?;
                let id = self.own.create(title(body)?, body["description"].as_str().unwrap_or_default(), &tracks)?;
                Ok(json!({ "id": id, "added": tracks.len() }))
            }
            ("GET", ["music", "wrapped"]) => out(self.wrapped()?.into_iter().map(|l| l.0).collect::<Vec<_>>()),
            (_, ["music", "playlist", id, rest @ ..]) if crate::wrapped::is(id) => {
                if method != "GET" || !rest.is_empty() {
                    return Err("This playlist is made by Serafin and can't be changed".into());
                }
                let (item, tracks) = self.wrapped()?.into_iter().find(|l| l.0.id == *id).ok_or("This playlist isn't there anymore")?;
                // The page counts its songs itself.
                out(Page { item: Item { subtitle: None, ..item }, tracks: self.matched(tracks), ..Default::default() })
            }
            ("GET", ["music", "radio", id]) if crate::wrapped::is(id) => out(self.blend(self.wrapped()?.into_iter().find(|l| l.0.id == *id).map(|l| l.1).unwrap_or_default())),
            ("GET", ["music", "playlist", id]) if Own::id(id) == Some(own::LIKED) => out(self.liked_page()?),
            (_, ["music", "playlist", id, rest @ ..]) if Own::id(id).is_some() => {
                let id = Own::id(id).unwrap_or_default();
                match (method, rest) {
                    ("GET", []) => {
                        let mut p = self.own.page(id)?;
                        p.tracks = self.matched(p.tracks);
                        return out(p);
                    }
                    ("PUT", []) => {
                        if !body["title"].is_null() {
                            self.own.rename(id, title(body)?)?;
                        }
                        if let Some(text) = body["description"].as_str() {
                            self.own.describe(id, text.trim())?;
                        }
                    }
                    ("DELETE", []) => self.own.delete(id)?,
                    ("POST", ["add"]) => self.own.add(id, &read::<Vec<Track>>(&body["tracks"])?, body["top"] == true)?,
                    ("POST", ["remove"]) => self.own.remove(id, &read::<Vec<String>>(&body["trackIds"])?)?,
                    ("POST", ["order"]) => {
                        let (songs, before) = (read::<Vec<String>>(&body["trackIds"])?, read::<Vec<String>>(&body["before"])?);
                        self.own.reorder(id, &songs.into_iter().zip(before.into_iter().map(|b| Some(b).filter(|b| !b.is_empty()))).collect::<Vec<_>>())?;
                    }
                    _ => return Err(unsupported()),
                }
                NONE
            }
            ("GET", ["music", "radio", id]) if Own::id(id).is_some() => out(self.blend(self.own.page(Own::id(id).unwrap_or_default())?.tracks)),
            ("POST", ["music", "playlist"]) => {
                let source = body["source"].as_str().unwrap_or_default();
                let live = self.registry.get(source)?;
                let tracks = self.on_source(&live, &body["trackIds"])?;
                let description = body["description"].as_str().unwrap_or_default();
                let (id, added) = create(writable(&live)?, title(body)?, description, &tracks)?;
                Ok(json!({ "id": ns::id(id, source), "added": added }))
            }
            ("PUT", ["music", "playlist", id]) => {
                let (live, id) = self.registry.of(id)?;
                let playlists = writable(&live)?;
                if !body["title"].is_null() {
                    playlists.rename(&id, title(body)?).map_err(say)?;
                }
                if let Some(text) = body["description"].as_str() {
                    playlists.describe(&id, text.trim()).map_err(say)?;
                }
                NONE
            }
            ("DELETE", ["music", "playlist", id]) => {
                let (live, id) = self.registry.of(id)?;
                writable(&live)?.delete(&id).map_err(say)?;
                NONE
            }
            ("POST", ["music", "playlist", id, change @ ("add" | "remove")]) => {
                let (live, id) = self.registry.of(id)?;
                let tracks = self.on_source(&live, &body["trackIds"])?;
                let playlists = writable(&live)?;
                if *change == "add" { playlists.add(&id, &tracks, body["top"] == true) } else { playlists.remove(&id, &tracks) }.map_err(say)?;
                NONE
            }
            // `trackIds` go, one after the other, in front of the song at the same place in `before` ("" for the end).
            ("POST", ["music", "playlist", id, "order"]) => {
                let (live, id) = self.registry.of(id)?;
                let songs = self.on_source(&live, &body["trackIds"])?;
                let before = read::<Vec<String>>(&body["before"])?;
                let before = before.iter().map(|b| if b.is_empty() { Ok(None) } else { Ok(self.on_source(&live, &json!([b]))?.pop()) }).collect::<Result<Vec<_>>>()?;
                writable(&live)?.reorder(&id, &songs.into_iter().zip(before).collect::<Vec<_>>()).map_err(say)?;
                NONE
            }
            ("GET", ["music", "stream", id]) => {
                let (live, id) = self.registry.of(id)?;
                self.stream(&live, &id)
            }
            ("GET", ["music", "releases", id]) => {
                let (live, id) = self.registry.of(id)?;
                let pages = live.source.releases(&id).map_err(say)?;
                out(pages.into_iter().map(|p| self.page(Page { sections: vec![], ..p }, &live.id)).collect::<Vec<_>>())
            }
            ("GET", ["music", "discography", id]) => {
                let (live, id) = self.registry.of(id)?;
                let pages = live.source.discography(&id).map_err(say)?;
                out(pages.into_iter().map(|p| self.page(Page { sections: vec![], ..p }, &live.id)).collect::<Vec<_>>())
            }
            ("GET", ["music", "radio", id]) => {
                let (source, raw) = self.split(id)?;
                let kind = if q("kind").is_empty() { ItemKind::Song } else { kind_of(q("kind"))? };
                let mut found = self.radio(&source, radio::Seed { kind, id: raw, title: q("title").into(), artist: q("artist").into() })?;
                if found.is_empty() && q("endless") == "true" {
                    found = random(&*self.registry.get(&source)?)?;
                }
                out(self.matched(found))
            }
            ("GET", ["music", kind @ ("album" | "artist" | "playlist"), id]) => {
                let (live, id) = self.registry.of(id)?;
                out(self.page(live.source.page(kind_of(kind)?, &id).map_err(say)?, &live.id))
            }
            ("POST", ["music", "like", id]) => self.like(id, on, body),
            ("GET", ["likes"]) => self.likes(),
            ("POST", ["music", "subscribe", id]) => self.favorite(ItemKind::Artist, id, on),
            ("POST", ["music", "save", kind, id]) => self.favorite(kind_of(kind)?, id, on),
            ("POST", ["music", "played", id]) => {
                let (live, id) = self.registry.of(id)?;
                let pos = q("pos").parse().unwrap_or(0.);
                let event = match q("state") {
                    "start" => Play::Start { pos },
                    "progress" => Play::Progress { pos, paused: q("paused") == "true" },
                    "finish" => Play::Finish { at: q("at").parse().unwrap_or_else(|_| now_ms()), pos, len: q("len").parse().unwrap_or(pos) },
                    "" if q("finished") == "true" => Play::Finish { at: now_ms(), pos, len: pos },
                    _ => Play::Stop { pos },
                };
                // The setting is about YouTube's own history; a server's play counts are always kept.
                let wanted = live.youtube.is_none() || settings::report_history(&self.store.prefs());
                if let Some(r) = live.source.reporter().filter(|_| wanted) {
                    r.report(&id, event).map_err(say)?;
                }
                NONE
            }

            ("GET", ["history", "plays"]) => {
                out(self.logged_plays()?)
            }
            ("POST", ["history", "plays"]) => {
                let mut track: Track = read(body)?;
                if track.source == "youtube" {
                    track.source = "yt".into();
                }
                if settings::report_history(&self.store.prefs()) {
                    self.plays.add(track, q("party") == "true")?;
                }
                NONE
            }
            ("POST", ["history", "import"]) => {
                let known: Vec<_> = self.registry.configs()?.into_iter().map(|c| (c.id, c.kind)).collect();
                let mut plays: Vec<crate::playlog::Entry> = read(body)?;
                plays.iter_mut().for_each(|p| ns::adopt(&mut p.track, &known));
                Ok(json!({ "added": self.plays.import(plays)? }))
            }
            ("DELETE", ["history", "plays"]) => {
                self.plays.clear(q("before").parse().map_err(say)?)?;
                NONE
            }
            ("DELETE", ["cache", "matches"]) => {
                self.matches.clear()?;
                NONE
            }

            ("GET", ["youtube", "match"]) => {
                let want = Wanted { title: q("title"), artist: q("artist"), seconds: q("duration").parse().ok(), album: Some(q("album")).filter(|a| !a.is_empty()), no: q("no").parse().ok() };
                let found = self.find_on_youtube(q("id"), &want)?;
                Ok(json!({ "track": found.as_ref().ok(), "retry": found.is_err() }))
            }
            ("POST", ["youtube", "playlists"]) => {
                let live = self.registry.get("yt")?;
                let mut ids: Vec<String> = read(&body["videoIds"])?;
                let mut seen = std::collections::HashSet::new();
                ids.retain(|id| seen.insert(id.clone()));
                let (id, added) = create(writable(&live)?, title(body)?, "", &ids)?;
                Ok(json!({ "id": id, "added": added, "total": ids.len() }))
            }
            ("GET", ["youtube", "channels"]) => {
                let live = self.registry.get("yt")?;
                out(live.youtube.as_ref().ok_or_else(unsupported)?.channels().map_err(say)?)
            }
            ("POST", ["youtube", "channel"]) => {
                let id = body["id"].as_str().filter(|s| !s.is_empty()).ok_or("No channel")?;
                let mut saved = self.store.creds()?.youtube.ok_or("Sign in to YouTube Music")?;
                saved["dataSyncId"] = id.into();
                self.auth(true, "youtube", &saved)
            }
            // The song version of each video, or null where YouTube Music has none that matches.
            ("POST", ["youtube", "songs"]) => {
                let videos: Vec<Video> = read(body)?;
                let mut songs: Vec<Option<Track>> = vec![];
                // ponytail: six searches at a time and no overall cap; matches are saved, so a long list is slow only once.
                for some in videos.chunks(6) {
                    std::thread::scope(|s| {
                        let found: Vec<_> = some.iter().map(|v| s.spawn(|| self.song_for(v))).collect();
                        songs.extend(found.into_iter().map(|f| f.join().ok().flatten()));
                    });
                }
                out(songs)
            }
            ("GET", ["youtube", "explore"]) => {
                let live = self.registry.get("yt")?;
                let sections = live.youtube.as_ref().ok_or_else(unsupported)?.explore().map_err(say)?;
                out(sections.into_iter().map(|s| ns::section(s, "yt")).collect::<Vec<_>>())
            }

            // The import page lists playlists by their bare ids.
            ("GET", ["spotify", "playlists"]) => {
                let live = self.registry.live(&self.registry.config("spotify")?)?;
                let found = live.source.library().ok_or("Sign in to Spotify again")?.saved(ItemKind::Playlist).map_err(say)?;
                Ok(found.into_iter().map(|p| json!({ "id": p.id, "title": p.title, "owner": p.subtitle, "thumbnail": p.thumbnail, "source": "spotify" })).collect())
            }
            ("GET", ["spotify", "playlists", id, "tracks"]) => {
                let live = self.registry.live(&self.registry.config("spotify")?)?;
                out(self.matched(live.source.page(ItemKind::Playlist, id).map_err(say)?.tracks))
            }

            ("POST", ["romanize"]) => {
                let lines: Vec<String> = read(body)?;
                out(lines.iter().map(|l| if lyrics::is_japanese(l) && !lyrics::is_chinese(l) { lyrics::romanize(l) } else { String::new() }).collect::<Vec<_>>())
            }
            _ => Err(format!("No such call: {method} {path}")),
        }
    }

    /// `kind` is album, artist or playlist; the bytes are a JPEG, PNG or WebP.
    pub fn set_image(&self, kind: &str, id: &str, mime: &str, bytes: &[u8]) -> Result<()> {
        guard(|| self.upload(kind, id, mime, bytes))
    }

    fn upload(&self, kind: &str, id: &str, mime: &str, bytes: &[u8]) -> Result<()> {
        if !["image/jpeg", "image/png", "image/webp"].contains(&mime) {
            return Err("Use a JPEG, PNG or WebP image".into());
        }
        if bytes.is_empty() || bytes.len() > 10_000_000 {
            return Err("The image must be under 10 MB".into());
        }
        if let Some(id) = Own::id(id) {
            return self.own.set_cover(id, bytes);
        }
        let (live, id) = self.registry.of(id)?;
        let images = live.source.images().ok_or_else(|| format!("{} doesn't support changing images", live.name))?;
        images.set_image(kind_of(kind)?, &id, bytes, mime).map_err(say)
    }

    /// Like [`crate::registry::Registry::of`], for a source that may be off.
    pub(crate) fn split(&self, full: &str) -> Result<(String, String)> {
        let configs = self.registry.configs()?;
        let id = serafin_sources::Id::parse(full, |s| configs.iter().any(|c| c.id == s));
        Ok((id.source, id.raw))
    }

    fn page(&self, p: Page, source: &str) -> Page {
        let mut p = ns::page(p, source);
        p.tracks = self.matched(p.tracks);
        p
    }

    fn tracks(&self, tracks: Vec<Track>, source: &str) -> Vec<Track> {
        tracks.into_iter().map(|t| ns::track(t, source)).collect()
    }

    /// Marks the Spotify songs whose YouTube Music match is known.
    fn matched(&self, mut tracks: Vec<Track>) -> Vec<Track> {
        for t in tracks.iter_mut().filter(|t| t.source == "spotify") {
            let want = Wanted { title: "", artist: "", seconds: None, album: None, no: None };
            t.matched = matches!(self.matches.get(&matching::Matches::key(&t.id, &want)), Some(Some(_)));
        }
        tracks
    }

    /// The raw ids of songs that must all be from `live`: a playlist lives on one source.
    fn on_source(&self, live: &Live, ids: &Value) -> Result<Vec<String>> {
        let ids: Vec<String> = if ids.is_null() { vec![] } else { read(ids)? };
        ids.iter()
            .map(|id| {
                let (source, raw) = self.split(id)?;
                if source == live.id { Ok(raw) } else { Err(format!("Songs from another source can't be added to a playlist on {}", live.name)) }
            })
            .collect()
    }

    fn favorite(&self, kind: ItemKind, id: &str, on: bool) -> Result<Value> {
        let (live, raw) = self.registry.of(id)?;
        live.source.favorites().ok_or_else(unsupported)?.set(kind, &raw, on).map_err(say)?;
        NONE
    }

    /// A like goes to the account the song is from, and is kept here when that one can't or mustn't take it.
    fn like(&self, id: &str, on: bool, body: &Value) -> Result<Value> {
        let (source, raw) = self.split(id)?;
        let read_only = self.registry.config(&source).is_ok_and(|c| c.likes_read_only);
        let account = self.registry.get(&source).ok().filter(|l| !read_only && l.source.favorites().is_some());
        match account.as_ref().and_then(|l| l.source.favorites()) {
            Some(account) => {
                account.set(ItemKind::Song, &raw, on).map_err(say)?;
                if !on {
                    self.own.unlike(id, false)?;
                }
            }
            None if on => {
                let mut t: Track = read(body)?;
                if t.source == "youtube" {
                    t.source = "yt".into();
                }
                if t.id != id {
                    return Err("Nothing to like".into());
                }
                self.own.like(&t)?;
            }
            None => {
                self.own.unlike(id, read_only)?;
                // For the app to say that the account keeps it.
                if let Some(c) = self.registry.config(&source).ok().filter(|_| read_only) {
                    return Ok(json!({ "stillOn": c.name }));
                }
            }
        }
        NONE
    }

    /// The ids liked here, and those hidden from a read-only account.
    fn likes(&self) -> Result<Value> {
        let (on, off) = self.own.likes()?;
        Ok(json!({ "liked": on.into_iter().map(|t| t.id).collect::<Vec<_>>(), "hidden": self.hidden(off)? }))
    }

    fn hidden(&self, off: Vec<String>) -> Result<Vec<String>> {
        let read_only: Vec<String> = self.registry.configs()?.into_iter().filter(|c| c.likes_read_only).map(|c| c.id).collect();
        Ok(off.into_iter().filter(|id| self.split(id).is_ok_and(|s| read_only.contains(&s.0))).collect())
    }

    fn liked_page(self: &Arc<Self>) -> Result<Page> {
        let (mut tracks, off) = self.own.likes()?;
        let combined = settings::combine_likes(&self.store.prefs());
        if combined {
            let hidden = self.hidden(off)?;
            let me = self.clone();
            let theirs = fan(self.registry.configs()?, Duration::from_secs(30), move |c| {
                let live = me.registry.get(&c.id).ok()?;
                let list = live.source.favorites()?.liked_id();
                let page = live.source.page(ItemKind::Playlist, list).map_err(|e| eprintln!("likes of {}: {e}", c.name)).ok()?;
                Some(me.page(page, &live.id).tracks)
            });
            let mut seen: std::collections::HashSet<String> = tracks.iter().map(|t| t.id.clone()).chain(hidden).collect();
            let theirs = interleave(theirs.into_iter().flatten().flatten().collect());
            tracks.extend(theirs.into_iter().filter(|t| seen.insert(t.id.clone())).map(|t| Track { liked: true, ..t }));
        }
        Ok(Page { item: liked_item(combined), tracks, ..Default::default() })
    }

    fn stream(self: &Arc<Self>, live: &Live, id: &str) -> Result<Value> {
        let (s, url, headers) = match live.source.stream(id).map_err(say)? {
            Playback::Http(s) => {
                let headers: HashMap<_, _> = s.headers.iter().cloned().collect();
                (s.clone(), s.url, headers)
            }
            Playback::Hls(s) => {
                let at = self.address()?;
                let key = self.hls.add(&s.url, self.registry.youtube_http()?);
                (s, format!("{}/hls/{key}", at.url), HashMap::from([("X-Metrolist-Token".to_string(), at.token)]))
            }
            Playback::Spotify { .. } => return Err("Spotify songs play through the app itself".into()),
        };
        let chunk = s.range_chunk.unwrap_or(0);
        Ok(json!({
            "url": url, "headers": headers, "client": live.id,
            "mimeType": if url.contains("/hls/") { "audio/mp4" } else { &s.mime },
            "expiresInSeconds": s.expires_in_secs.unwrap_or(i32::MAX as u32),
            "requireBoundedRange": chunk > 0, "useRangeChunks": chunk > 0, "rangeChunkSizeBytes": chunk,
            "durationSec": s.duration_sec, "bitrate": s.bitrate, "loudnessLufs": s.loudness_lufs,
        }))
    }

    fn account(&self, id: &str) -> Value {
        let creds = match self.store.creds() {
            Ok(c) => c,
            Err(e) => return json!({ "loggedIn": false, "error": e }),
        };
        let signed_in = if id == "yt" { creds.youtube.is_some() } else { creds.spotify.is_some_and(|s| s["login"].is_object()) };
        if !signed_in {
            return json!({ "loggedIn": false });
        }
        let account = self.registry.config(id).and_then(|c| self.registry.live(&c)).map(|l| l.source.test());
        match account {
            Ok(Ok(a)) => json!({ "loggedIn": true, "premium": a.premium, "user": { "name": a.detail.trim_start_matches("Signed in as "), "avatarUrl": a.avatar } }),
            Ok(Err(Error::Auth)) => json!({ "loggedIn": false, "error": "Sign in again" }),
            // Still signed in: the service just can't be reached.
            Ok(Err(e)) => json!({ "loggedIn": true, "error": say(e) }),
            Err(e) => json!({ "loggedIn": true, "error": e }),
        }
    }

    /// Answers without asking the service who it is: the sign-in window waits for this, and the app asks for the status anyway.
    fn auth(&self, sign_in: bool, service: &str, body: &Value) -> Result<Value> {
        match service {
            "youtube" => {
                if sign_in && body["cookie"].as_str().is_none_or(str::is_empty) {
                    return Err("The sign-in page gave no session".into());
                }
                self.store.update(|c| c.youtube = sign_in.then(|| body.clone()))?;
                self.registry.drop("yt");
                self.java.tell(if sign_in { "POST" } else { "DELETE" }, "/auth/youtube", sign_in.then_some(body));
                NONE
            }
            "spotify" => {
                if sign_in && !body["login"].is_object() {
                    return Err("serafin-login is out of date".into());
                }
                self.store.update(|c| c.spotify = sign_in.then(|| json!({ "login": body["login"], "spDc": "" })))?;
                self.registry.drop("spotify");
                if sign_in {
                    self.registry.change("spotify", Change { enabled: Some(true), ..Default::default() })?;
                }
                NONE
            }
            "soundcloud" => {
                let c = self.registry.configs()?.into_iter().find(|c| c.kind == "soundcloud").ok_or("There is no SoundCloud source")?;
                let token = body["token"].as_str().unwrap_or_default().trim();
                if sign_in {
                    if token.is_empty() {
                        return Err("The sign-in page gave no session".into());
                    }
                    let tried = self.registry.try_out(Change { kind: Some("soundcloud".into()), secret: Some(token.into()), ..Default::default() })?;
                    if tried["ok"] != true {
                        return Err(tried["error"].as_str().unwrap_or("SoundCloud rejected the sign-in").into());
                    }
                }
                self.registry.change(&c.id, Change { secret: Some(if sign_in { token.into() } else { String::new() }), ..Default::default() })
            }
            _ => Err(format!("Unknown service: {service}")),
        }
    }

    /// The YouTube Music song that is this track: `Ok(None)` when there is none, `Err(())` inside when the search failed.
    fn find_on_youtube(&self, id: &str, want: &Wanted) -> Result<std::result::Result<Option<Track>, ()>> {
        let key = matching::Matches::key(id, want);
        let live = self.registry.get("yt")?;
        if let Some(known) = self.matches.get(&key) {
            return Ok(Ok(known));
        }
        let found = self.look_on_youtube(&live, want);
        if let Ok(track) = &found {
            self.matches.put(key, track.clone());
        }
        Ok(found)
    }

    fn song_for(&self, video: &Video) -> Option<Track> {
        let key = format!("video:{}", video.id);
        if let Some(known) = self.matches.get(&key) {
            return known;
        }
        let live = self.registry.get("yt").ok()?;
        let title = song_title(&video.title);
        let want = Wanted { title: &title, artist: &video.artist, seconds: None, album: None, no: None };
        let query = format!("{title} {}", video.artist.split(',').next().unwrap_or_default());
        // A failed search is not saved, so it is asked again.
        let hits = self.match_gate.run(|| live.source.search(query.trim(), ItemKind::Song, 0)).ok()?;
        let found = matching::best(hits.into_iter().map(|i| ns::track_of(ns::item(i, "yt"))).filter(|t| !t.video).collect(), &want);
        self.matches.put(key, found.clone());
        found
    }

    fn look_on_youtube(&self, live: &Live, want: &Wanted) -> std::result::Result<Option<Track>, ()> {
        let lead = want.artist.split(',').next().unwrap_or_default().trim();
        let search = |query: &str, kind| -> std::result::Result<Vec<Track>, ()> {
            let hits = self.match_gate.run(|| live.source.search(query, kind, 0)).map_err(drop)?;
            Ok(hits.into_iter().map(|i| ns::track_of(ns::item(i, "yt"))).collect())
        };
        // The album first, so that its songs all come from the one release. A single is named after its song.
        let album = want.album.filter(|a| normalized(a) != normalized(want.title)).map(|a| normalized(&format!("{a} {lead}"))).unwrap_or_default();
        if !album.is_empty() {
            if let Some(track) = self.find_on_album(live, &album, want)? {
                return Ok(Some(track));
            }
        }
        let by_name = format!("{} {lead}", want.title).trim().to_string();
        let mut queries = vec![by_name.clone(), want.title.trim().to_string()];
        queries.dedup();
        for query in queries.iter().filter(|q| !q.is_empty()) {
            if let Some(track) = matching::best(search(query, ItemKind::Song)?, want) {
                return Ok(Some(track));
            }
        }
        Ok(matching::upload(search(&by_name, ItemKind::Video)?, want))
    }

    /// `key` is the album's place in `match_albums`, which stays locked meanwhile: the album's other songs want the same answer.
    fn find_on_album(&self, live: &Live, key: &str, want: &Wanted) -> std::result::Result<Option<Track>, ()> {
        let mut albums = self.match_albums.held();
        if let Some(tracks) = albums.get_mut(key) {
            return Ok(matching::claim(tracks, want));
        }
        let hits = self.match_gate.run(|| live.source.search(key, ItemKind::Album, 0)).map_err(drop)?;
        let mut named: Vec<_> = hits.iter().filter(|i| matching::same_album(&i.title, i.subtitle.as_deref().unwrap_or_default(), want)).collect();
        // "Deluxe" and "Remastered" pass as the same name, so the very name goes first and the tracklist has the last word.
        named.sort_by_key(|i| normalized(&i.title) != normalized(want.album.unwrap_or_default()));
        let (mut kept, mut found) = (vec![], None);
        for a in named.into_iter().take(2) {
            let page = self.match_gate.run(|| live.source.page(ItemKind::Album, &a.id)).map_err(drop)?;
            let mut tracks: Vec<Track> = page.tracks.into_iter().map(|t| ns::track(t, "yt")).collect();
            found = matching::claim(&mut tracks, want);
            if found.is_some() || kept.is_empty() {
                kept = tracks;
            }
            if found.is_some() {
                break;
            }
        }
        if albums.len() > 200 {
            albums.clear();
        }
        albums.insert(key.into(), kept);
        Ok(found)
    }

    /// What a pasted link points at. Spotify and Apple links need no account: a public page names the song, which is
    /// then looked for in the enabled sources. When it isn't there, the answer is a query for the app to search.
    fn link(&self, text: &str) -> Result<Value> {
        let mut l = links::parse(text).ok_or("Not a YouTube, Spotify or Apple Music link")?;
        if l.service == Service::YouTube {
            let live = self.registry.get("yt")?;
            if l.id.starts_with('@') || l.id.contains('/') {
                l.id = live.youtube.as_ref().ok_or_else(unsupported)?.channel(&l.id).ok_or("YouTube has no such channel")?;
            }
            let item = if l.kind == ItemKind::Song {
                ns::item_of(live.youtube.as_ref().ok_or_else(unsupported)?.song(&l.id).map_err(say)?)
            } else {
                live.source.page(l.kind, &l.id).map_err(say)?.item
            };
            return out(ns::item(item, "yt"));
        }
        if l.service == Service::Spotify && l.kind != ItemKind::Song && self.store.creds()?.spotify.is_some_and(|s| s["login"].is_object()) {
            let live = self.registry.get("spotify")?;
            return out(ns::item(live.source.page(l.kind, &l.id).map_err(say)?.item, "spotify"));
        }
        if l.kind == ItemKind::Playlist {
            return Err("Sign in to Spotify to open its playlists".into());
        }
        let named = links::look_up(&l, &self.http)?;
        let query = format!("{} {}", named.name, named.artists.split(',').next().unwrap_or_default()).trim().to_string();
        let found: Option<Item> = if l.kind == ItemKind::Song {
            matching::same_edit(self.songs(&query)?, &named.name, &named.artists, named.seconds).map(ns::item_of)
        } else {
            self.search(&query, l.kind, 0)?.into_iter().find(|i| normalized(&i.title) == normalized(&named.name))
        };
        match found {
            Some(i) => out(i),
            None => Ok(json!({ "type": "query", "id": "", "title": query })),
        }
    }

    /// Asks every provider at once and hands `on` each answer as it arrives: its place in the user's order (the song's
    /// own server is 0), the provider and the text. `on` returning false ends it.
    pub fn lyrics(&self, song: &Song, on: impl FnMut(usize, &str, String) -> bool) -> Result<()> {
        guard(|| self.each_lyrics(song, on))
    }

    fn each_lyrics(&self, song: &Song, mut on: impl FnMut(usize, &str, String) -> bool) -> Result<()> {
        let (source, raw) = self.split(&song.id)?;
        let prefs = self.store.prefs();
        // YouTube looks songs up by video, and must not be sent another source's id.
        let video = if !song.video.is_empty() { song.video.clone() } else if source == "yt" { raw.clone() } else { String::new() };
        let mut names = vec![];
        if source != "yt" && source != "spotify" {
            names.push((0, None));
        }
        let order = lyrics::order(prefs.str("lyricsProviderOrder").unwrap_or_default());
        let usable = |n: &str| settings::lyrics_on(&prefs, n) && (n != "YouTube" || !video.is_empty()) && (n != "Spotify" || source == "spotify");
        names.extend(order.into_iter().filter(|n| usable(n)).enumerate().map(|(i, n)| (i + 1, Some(n))));
        let own = self.registry.get(&source).ok();
        let youtube = self.registry.get("yt").ok();
        let (tx, rx) = mpsc::channel();
        for (i, name) in names {
            let (tx, song, raw, video, http) = (tx.clone(), song.clone(), raw.clone(), video.clone(), self.http.clone());
            let (own, youtube) = (own.clone(), youtube.clone());
            std::thread::spawn(move || {
                let text = match name {
                    Some("YouTube") => youtube.and_then(|l| l.youtube.as_ref()?.lyrics_for(&video)),
                    None | Some("Spotify") => own.as_ref().and_then(|l| l.source.lyrics()?.lyrics(&raw, Some(&song.cover).filter(|c| !c.is_empty()).map(|c| c.as_str()))),
                    Some(name) => {
                        let album = Some(song.album.as_str()).filter(|a| !a.is_empty());
                        lyrics::fetch(name, &lyrics::Query { title: &lyrics::clean_title(&song.title), artist: &song.artist, duration_sec: song.seconds, album, video: Some(video.as_str()).filter(|v| !v.is_empty()) }, &http)
                    }
                };
                let from = name.map(str::to_string).or(own.map(|l| l.name.clone())).unwrap_or_default();
                let _ = tx.send((i, from, text.map(|t| lyrics::drop_credits(&t)).filter(|t| !t.trim().is_empty())));
            });
        }
        drop(tx);
        let deadline = Instant::now() + Duration::from_secs(10);
        while let Ok((i, name, text)) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            if text.is_some_and(|t| !on(i, &name, t)) {
                break;
            }
        }
        Ok(())
    }

    /// The first provider in the user's order that has lyrics. Once any has answered, those before it get two more seconds.
    pub fn best_lyrics(self: &Arc<Self>, song: &Song) -> Result<Option<(String, String)>> {
        let (tx, rx) = mpsc::channel();
        let (me, song) = (self.clone(), song.clone());
        std::thread::spawn(move || me.lyrics(&song, |i, name, text| tx.send((i, name.to_string(), text)).is_ok()));
        let Ok(mut best) = rx.recv() else { return Ok(None) };
        let deadline = Instant::now() + Duration::from_secs(2);
        while best.0 > 1 {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(next) if next.0 < best.0 => best = next,
                Ok(_) => {}
                Err(_) => break,
            }
        }
        Ok(Some((best.1, best.2)))
    }
}

fn title(body: &Value) -> Result<&str> {
    body["title"].as_str().map(str::trim).filter(|t| !t.is_empty()).ok_or_else(|| "Give the playlist a name".into())
}

/// The new playlist's id and how many songs it got. One song the service refuses fails the whole request, so then they are
/// added one by one, leaving that one out.
fn create(on: &dyn Playlists, title: &str, description: &str, songs: &[String]) -> Result<(String, usize)> {
    match on.create(title, description, songs) {
        Ok(id) => Ok((id, songs.len())),
        Err(e) if songs.is_empty() => Err(say(e)),
        Err(_) => {
            let id = on.create(title, description, &[]).map_err(say)?;
            let added = songs.iter().filter(|s| on.add(&id, std::slice::from_ref(*s), false).is_ok()).count();
            Ok((id, added))
        }
    }
}

fn random(live: &Live) -> Result<Vec<Track>> {
    let tracks = live.source.radio().map(|r| r.random()).transpose().map_err(say)?.unwrap_or_default();
    Ok(tracks.into_iter().map(|t| ns::track(t, &live.id)).collect())
}

fn writable(live: &Live) -> Result<&dyn Playlists> {
    live.source.playlists().ok_or_else(|| format!("{} doesn't support editing playlists", live.name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serafin_sources::Held;
    use std::sync::Mutex;

    /// Refuses any request with the song "dead" in it.
    struct Picky(Mutex<Vec<String>>);

    impl Playlists for Picky {
        fn create(&self, _: &str, _: &str, songs: &[String]) -> serafin_sources::Result<String> {
            self.add("new", songs, false).map(|_| "new".into())
        }
        fn add(&self, _: &str, songs: &[String], _: bool) -> serafin_sources::Result<()> {
            if songs.iter().any(|s| s == "dead") {
                return Err(Error::Server("no such video".into()));
            }
            self.0.held().extend_from_slice(songs);
            Ok(())
        }
        fn rename(&self, _: &str, _: &str) -> serafin_sources::Result<()> {
            Ok(())
        }
        fn delete(&self, _: &str) -> serafin_sources::Result<()> {
            Ok(())
        }
        fn remove(&self, _: &str, _: &[String]) -> serafin_sources::Result<()> {
            Ok(())
        }
        fn reorder(&self, _: &str, _: &[serafin_sources::Move]) -> serafin_sources::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_dead_song_does_not_lose_the_playlist() {
        let p = Picky(Mutex::default());
        assert_eq!(create(&p, "Mix", "", &["a".into(), "dead".into(), "b".into()]), Ok(("new".into(), 2)));
        assert_eq!(*p.0.held(), ["a", "b"]);
    }
}

#[derive(serde::Deserialize)]
struct Video {
    id: String,
    title: String,
    artist: String,
}

/// A video's title without the words that only say it is a video. "(Live)" and "(Remix)" stay: they name another song.
fn song_title(title: &str) -> String {
    const NOISE: [&str; 6] = ["official", "video", "audio", "lyric", "visualizer", "visualiser"];
    let mut out = title.to_string();
    for (open, close) in [('(', ')'), ('[', ']')] {
        let mut from = 0;
        while let Some(a) = out[from..].find(open).map(|i| from + i) {
            let Some(b) = out[a..].find(close).map(|i| a + i) else { break };
            let inside = out[a + 1..b].to_lowercase();
            let words: Vec<&str> = inside.split(|c: char| !c.is_alphanumeric()).collect();
            if NOISE.iter().any(|n| words.iter().any(|w| w.starts_with(n))) || words.contains(&"mv") {
                out.replace_range(a..=b, "");
                from = a;
            } else {
                from = b + 1;
            }
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod video_title_tests {
    #[test]
    fn only_the_video_words_go() {
        use super::song_title;
        assert_eq!(song_title("Blinding Lights (Official Video)"), "Blinding Lights");
        assert_eq!(song_title("Song [MV] (Remix)"), "Song (Remix)");
        assert_eq!(song_title("Save Your Tears (Live on TV) [Official Lyric Video]"), "Save Your Tears (Live on TV)");
    }
}

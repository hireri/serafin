// Discord Rich Presence over the local Discord client's IPC socket (no OAuth: the desktop client is already signed in).

#[cfg(not(target_os = "android"))]
use std::sync::mpsc::{channel, Receiver};
#[cfg(not(target_os = "android"))]
use std::sync::{Arc, Mutex};
#[cfg(not(target_os = "android"))]
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(not(target_os = "android"))]
use discord_rich_presence::{
    activity::{Activity, ActivityType, Assets, Button, Party, Secrets, StatusDisplayType, Timestamps},
    DiscordIpc, DiscordIpcClient,
};

#[cfg(not(target_os = "android"))]
const APP_ID: &str = "1572980024091345097";
/// How long to wait before trying to reach Discord again after it was unavailable.
#[cfg(not(target_os = "android"))]
const RETRY: Duration = Duration::from_secs(15);
/// Drift beyond this (vs. extrapolated position) counts as a seek.
#[cfg(not(target_os = "android"))]
const JUMP_SECS: f32 = 1.5;
/// Discord applies at most 5 activity updates per 20 s and silently drops the rest, so a burst of skips could leave a stale song up.
#[cfg(not(target_os = "android"))]
const GAP: Duration = Duration::from_secs(4);

#[cfg(not(target_os = "android"))]
#[derive(PartialEq)]
struct Shown {
    cover: Option<String>,
    title: String,
    artist: String,
    album: String,
    /// Settings: playing instead of listening, and what the members list shows.
    kind: u8,
    status: u8,
    playing: bool,
    dur: u32,
    /// Party code, how many listeners are connected, and whether Discord may offer joining it.
    party: Option<(String, i32, bool)>,
    links: Vec<(&'static str, String)>,
}

/// The signed-in Discord user, from the READY message of the IPC handshake (no OAuth needed).
#[derive(Clone)]
pub struct Profile {
    pub name: String,
    pub avatar: String,
}

#[cfg(not(target_os = "android"))]
fn profile(user: &serde_json::Value) -> Option<Profile> {
    let id = user["id"].as_str()?;
    let name = user["global_name"].as_str().filter(|n| !n.is_empty()).or(user["username"].as_str())?.to_owned();
    let avatar = match user["avatar"].as_str() {
        Some(h) => format!("https://cdn.discordapp.com/avatars/{id}/{h}.png?size=128"),
        // Accounts without a picture get one of six defaults, picked by id.
        None => format!("https://cdn.discordapp.com/embed/avatars/{}.png", (id.parse::<u64>().unwrap_or(0) >> 22) % 6),
    };
    Some(Profile { name, avatar })
}

#[cfg(not(target_os = "android"))]
pub struct Discord {
    profile: Arc<Mutex<Option<Profile>>>,
    client: DiscordIpcClient,
    connected: bool,
    next_try: Instant,
    shown: Option<Shown>,
    /// Position and time of the last push, to detect seeks.
    last: (f32, Instant),
    /// When the last update or clear was sent.
    sent: Instant,
    /// Party codes from Discord's Join button or chat invites, once the listener is running.
    joins: Option<Receiver<String>>,
}

/// Discord rejects text under 2 or over 128 characters: cut long text, pad short with trailing spaces.
#[cfg(not(target_os = "android"))]
fn field(s: &str) -> String {
    let mut t: String = s.chars().take(128).collect();
    while t.chars().count() < 2 {
        t.push(' ');
    }
    t
}

/// Second connection that only listens: the presence client can't read without blocking, and Discord sends ACTIVITY_JOIN to whichever connection subscribed.
/// Runs for the life of the app, reconnecting after Discord restarts.
#[cfg(not(target_os = "android"))]
fn listen(tx: std::sync::mpsc::Sender<String>, ctx: eframe::egui::Context, me: Arc<Mutex<Option<Profile>>>) {
    use serde_json::json;
    loop {
        let mut c = DiscordIpcClient::new(APP_ID);
        // The handshake is done by hand because `connect` throws away the READY reply, which carries the user.
        let ready = c.connect_ipc().ok().and_then(|()| c.send(json!({ "v": 1, "client_id": APP_ID }), 0).ok()).and_then(|()| c.recv().ok());
        if let Some((_, v)) = ready {
            if let Some(p) = profile(&v["data"]["user"]) {
                *me.lock().unwrap() = Some(p);
                ctx.request_repaint();
            }
            if c.send(json!({ "cmd": "SUBSCRIBE", "evt": "ACTIVITY_JOIN", "nonce": "join", "args": {} }), 1).is_ok() {
            while let Ok((op, v)) = c.recv() {
                match op {
                    2 => break,
                    3 => drop(c.send(v, 4)),
                    _ if v["evt"] == "ACTIVITY_JOIN" => {
                        let code = v["data"]["secret"].as_str().unwrap_or("");
                        if crate::party::parse_invite(code).is_some() {
                            if tx.send(code.into()).is_err() {
                                return;
                            }
                            ctx.request_repaint();
                        }
                    }
                    _ => {}
                }
            }
            }
        }
        std::thread::sleep(RETRY);
    }
}

/// Registers both `discord-<id>://` (so Discord offers Serafin in the invite picker) and `serafin://` (so party/pair links open directly).
#[cfg(target_os = "linux")]
fn register_launch() {
    let Some(data) = std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".local/share"))) else { return };
    let Some(exe) = std::env::var_os("APPIMAGE").map(std::path::PathBuf::from).or_else(|| std::env::current_exe().ok()) else { return };
    let exec = exe.display().to_string().replace('\\', "\\\\").replace('"', "\\\"");
    let apps = data.join("applications");
    let mut changed = false;
    for (file_stem, scheme, cat) in [(format!("discord-{APP_ID}"), format!("discord-{APP_ID}"), "Discord"), ("serafin-uri".into(), "serafin".into(), "AudioVideo")] {
        let entry = format!("[Desktop Entry]\nName=Serafin\nExec=\"{exec}\" %u\nType=Application\nNoDisplay=true\nCategories={cat};\nMimeType=x-scheme-handler/{scheme};\n");
        let file = apps.join(format!("{file_stem}.desktop"));
        if std::fs::read_to_string(&file).is_ok_and(|old| old == entry) {
            continue;
        }
        if std::fs::create_dir_all(&apps).and_then(|_| std::fs::write(&file, entry)).is_ok() {
            let _ = std::process::Command::new("xdg-mime").args(["default", &format!("{file_stem}.desktop"), &format!("x-scheme-handler/{scheme}")]).output();
            changed = true;
        }
    }
    if changed {
        let _ = std::process::Command::new("update-desktop-database").arg(&apps).output();
    }
}

/// Same for Windows: registers `discord-<id>://` and `serafin://` under HKCU\Software\Classes.
#[cfg(windows)]
fn register_launch() {
    use std::os::windows::process::CommandExt;
    let Ok(exe) = std::env::current_exe() else { return };
    let cmd = format!("\"{}\" \"%1\"", exe.display());
    for (scheme, label) in [(format!("discord-{APP_ID}"), format!("URL:Run game {APP_ID} protocol")), ("serafin".into(), "URL:Serafin Protocol".into())] {
        let key = format!("HKCU\\Software\\Classes\\{scheme}");
        let reg = |sub: &str, name: &str, val: &str| {
            let mut c = std::process::Command::new("reg");
            c.args(["add", &format!("{key}{sub}")]);
            if name.is_empty() { c.arg("/ve"); } else { c.args(["/v", name]); }
            let _ = c.args(["/d", val, "/f"]).creation_flags(0x0800_0000).output();
        };
        reg("", "", &label);
        reg("", "URL Protocol", "");
        reg("\\shell\\open\\command", "", &cmd);
    }
}

#[cfg(not(any(target_os = "linux", windows, target_os = "android")))]
fn register_launch() {}

/// First artist of a joined credit.
fn first_artist(a: &str) -> &str {
    // ponytail: splits on common separators, so a band named "A, B" loses its tail; harmless for a search.
    a.split([',', '&', ';']).next().unwrap_or(a).trim()
}

/// The song on the service it plays from; SoundCloud and Bandcamp ids aren't links, so those open a search. None for self-hosted servers.
pub fn service_link(source: &str, id: &str, vid: &str, artist: &str, title: &str) -> Option<(&'static str, String)> {
    use crate::backend::enc;
    let q = enc(&format!("{} {title}", first_artist(artist)));
    match source.split('-').next()? {
        "yt" if !vid.is_empty() => Some(("Listen on YouTube Music", format!("https://music.youtube.com/watch?v={vid}"))),
        "spotify" => Some(("Listen on Spotify", format!("https://open.spotify.com/track/{}", id.trim_start_matches("spotify:")))),
        "soundcloud" => Some(("Search on SoundCloud", format!("https://soundcloud.com/search?q={q}"))),
        "bandcamp" => Some(("Search on Bandcamp", format!("https://bandcamp.com/search?q={q}"))),
        _ => None,
    }
}

/// Public search/page link built from metadata only. `kind`: 1 Last.fm, 2 MusicBrainz.
pub fn meta_link(kind: u8, artist: &str, title: &str) -> Option<(&'static str, String)> {
    use crate::backend::enc;
    let artist = first_artist(artist);
    match kind {
        1 => Some(("View on Last.fm", format!("https://www.last.fm/music/{}/_/{}", enc(artist), enc(title)))),
        2 => Some(("Look up on MusicBrainz", format!("https://musicbrainz.org/search?query={}&type=recording", enc(&format!("{artist} {title}"))))),
        _ => None,
    }
}

/// What a button slot can show, in the order of the settings dropdown; the stored value is the index into `KINDS`.
pub const KINDS: [&str; 5] = ["None", "Last.fm", "MusicBrainz", "Listen on source", "Get Serafin"];

/// The buttons a song gets under the current settings: the two slots in order, skipping empty ones and repeats. A slot that
/// can't apply (Listen on source for a self-hosted song) is left out, so the other one moves up.
/// Shared by the presence and the settings preview, so the two can't disagree.
pub fn buttons(o: &crate::settings::Opts, source: &str, id: &str, vid: &str, artist: &str, title: &str) -> Vec<(&'static str, String)> {
    let mut links: Vec<(&'static str, String)> = Vec::new();
    for kind in [o.discord_link, o.discord_link2] {
        let l = match kind {
            3 => service_link(source, id, vid, artist, title),
            4 => Some(("Get Serafin", "https://github.com/hireri/serafin".to_string())),
            k => meta_link(k, artist, title),
        };
        if let Some(l) = l.filter(|l| links.iter().all(|x| x.0 != l.0)) {
            links.push(l);
        }
    }
    links
}

/// What the members list shows after "Listening to" / "Playing" for the status setting; also the card's header name.
pub fn status_text<'a>(status: u8, title: &'a str, artist: &'a str, album: &'a str) -> &'a str {
    match status {
        1 => artist,
        2 if !album.is_empty() => album,
        3 => "Serafin",
        _ => title,
    }
}

#[cfg(not(target_os = "android"))]
impl Discord {
    pub fn new() -> Self {
        #[cfg(any(target_os = "linux", windows))]
        std::thread::spawn(register_launch);
        Discord {
            client: DiscordIpcClient::new(APP_ID),
            connected: false,
            next_try: Instant::now(),
            profile: Arc::default(),
            shown: None,
            last: (0., Instant::now()),
            sent: Instant::now().checked_sub(GAP).unwrap_or_else(Instant::now),
            joins: None,
        }
    }

    fn ensure(&mut self, ctx: &eframe::egui::Context) -> bool {
        if !self.connected {
            if Instant::now() < self.next_try {
                return false;
            }
            self.connected = match self.client.connect() {
                Ok(()) => true,
                Err(e) => {
                    eprintln!("discord: connect failed: {e}");
                    false
                }
            };
            if !self.connected {
                self.next_try = Instant::now() + RETRY;
                return false;
            }
            self.shown = None;
            self.start(ctx);
        }
        true
    }

    /// Starts the listener (join requests and the user's profile) once; it keeps reconnecting by itself.
    pub fn start(&mut self, ctx: &eframe::egui::Context) {
        if self.joins.is_none() {
            let (tx, rx) = channel();
            let (ctx, me) = (ctx.clone(), self.profile.clone());
            std::thread::spawn(move || listen(tx, ctx, me));
            self.joins = Some(rx);
        }
    }

    pub fn profile(&self) -> Option<Profile> {
        self.profile.lock().unwrap().clone()
    }

    /// The invite of a Join someone accepted in Discord.
    pub fn take_join(&self) -> Option<String> {
        self.joins.as_ref()?.try_recv().ok()
    }

    fn drop_conn(&mut self) {
        let _ = self.client.close();
        self.connected = false;
        self.shown = None;
        self.next_try = Instant::now() + RETRY;
    }

    /// `song` is (title, artist, album, cover url); `party` the code and listener count to show instead of the progress bar.
    /// `kind`: 0 listening, 1 playing. `status` is what the members list shows: 0 track, 1 artist, 2 album, 3 Serafin.
    /// Pushes only when something Discord displays changed. Paused drops the presence unless `keep_paused`.
    pub fn update(&mut self, ctx: &eframe::egui::Context, song: Option<(&str, &str, &str, Option<&str>)>, kind: u8, status: u8, playing: bool, pos: f32, dur: f32, keep_paused: bool, party: Option<(&str, i32, bool)>, links: Vec<(&'static str, String)>) {
        let Some((title, artist, album, cover)) = song else {
            return self.clear(ctx);
        };
        if !playing && !keep_paused {
            return self.clear(ctx);
        }
        let now = Instant::now();
        let expected = self.last.0 + (now - self.last.1).as_secs_f32();
        let cover = cover.map(str::to_owned);
        let want = Shown { cover, title: title.into(), artist: artist.into(), album: album.into(), kind, status, playing, dur: dur as u32, party: party.map(|(c, n, j)| (c.into(), n, j)), links };
        let jumped = playing && (pos - expected).abs() > JUMP_SECS;
        if self.shown.as_ref() == Some(&want) && !jumped {
            return;
        }
        if self.wait(ctx) || !self.ensure(ctx) {
            return;
        }
        // Discord only lets the members list show the name, state or details line, so an album is shown by naming the activity after it.
        let (name, display) = match status {
            1 => ("Serafin", StatusDisplayType::State),
            2 if !album.is_empty() => (album, StatusDisplayType::Name),
            3 => ("Serafin", StatusDisplayType::Name),
            _ => ("Serafin", StatusDisplayType::Details),
        };
        let mut act = Activity::new()
            .activity_type(if kind == 1 { ActivityType::Playing } else { ActivityType::Listening })
            .name(name)
            .status_display_type(display)
            .details(field(title));
        if playing {
            let start = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64) - (pos * 1000.) as i64;
            let mut ts = Timestamps::new().start(start);
            // In a party everyone's playhead is a little different, so a progress bar would only mislead: elapsed time only.
            if dur > 0. && party.is_none() {
                ts = ts.end(start + (dur * 1000.) as i64);
            }
            act = act.timestamps(ts);
            if !artist.is_empty() {
                act = act.state(field(artist));
            }
        } else {
            // No timestamps, so nothing ticks while paused.
            act = act.state(field(&if artist.is_empty() { "Paused".to_string() } else { format!("{artist} · Paused") }));
        }
        let joinable = want.party.as_ref().is_some_and(|(_, _, j)| *j);
        if let Some((code, n, joinable)) = &want.party {
            // Never broadcast the raw E2EE invite secret in public `party.id`: derive a non-secret public identifier.
            let pub_id = crate::sync::hex(&crate::sync::derive("serafin-discord-party-id", code.as_bytes()));
            act = act.party(Party::new().id(format!("serafin-{}", &pub_id[..16])).size([(*n).clamp(1, crate::party::MAX), crate::party::MAX]));
            if *joinable {
                act = act.secrets(Secrets::new().join(code));
            }
        }
        // Discord rejects SET_ACTIVITY when both `secrets` and `buttons` are set; prefer the Join button when joinable.
        if !want.links.is_empty() && !joinable {
            act = act.buttons(want.links.iter().map(|(label, url)| Button::new(*label, url.as_str())).collect());
        }
        let mut assets = Assets::new();
        if let Some(c) = want.cover.as_deref() {
            assets = assets.large_image(c);
        }
        // A playing card shows the party size itself.
        if let Some((_, n, _)) = want.party.as_ref().filter(|_| kind != 1) {
            // On a listening card this is the line under the artist, where Spotify shows the album.
            assets = assets.large_text(format!("In a party ({n} of {})", crate::party::MAX));
        }
        if want.cover.is_some() || (want.party.is_some() && kind != 1) {
            act = act.assets(assets);
        }
        match self.client.set_activity(act) {
            Ok(()) => {
                self.shown = Some(want);
                self.last = (pos, now);
                self.sent = now;
            }
            Err(e) => {
                eprintln!("discord: set_activity failed: {e}");
                self.drop_conn();
            }
        }
    }

    /// True (with a repaint booked for when it ends) while the last send is too recent to send again.
    fn wait(&mut self, ctx: &eframe::egui::Context) -> bool {
        let left = GAP.saturating_sub(self.sent.elapsed());
        if !left.is_zero() {
            ctx.request_repaint_after(left);
        }
        !left.is_zero()
    }

    pub fn clear(&mut self, ctx: &eframe::egui::Context) {
        if self.shown.is_none() || self.wait(ctx) {
            return;
        }
        self.shown = None;
        self.sent = Instant::now();
        if self.client.clear_activity().is_err() {
            self.drop_conn();
        }
    }
}

/// Discord's IPC is a desktop socket; there is nothing to reach on Android.
#[cfg(target_os = "android")]
pub struct Discord;

#[cfg(target_os = "android")]
impl Discord {
    pub fn new() -> Self {
        Self
    }

    pub fn start(&mut self, _ctx: &eframe::egui::Context) {}

    pub fn profile(&self) -> Option<Profile> {
        None
    }

    pub fn take_join(&self) -> Option<String> {
        None
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        _ctx: &eframe::egui::Context,
        _song: Option<(&str, &str, &str, Option<&str>)>,
        _kind: u8,
        _status: u8,
        _playing: bool,
        _pos: f32,
        _dur: f32,
        _keep_paused: bool,
        _party: Option<(&str, i32, bool)>,
        _links: Vec<(&'static str, String)>,
    ) {
    }

    pub fn clear(&mut self, _ctx: &eframe::egui::Context) {}
}


#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_os = "android"))]
    #[test]
    fn field_limits() {
        assert_eq!(field("A"), "A ");
        assert_eq!(field(""), "  ");
        assert_eq!(field("ab"), "ab");
        assert_eq!(field(&"é".repeat(200)).chars().count(), 128);
    }

    #[test]
    fn links() {
        assert_eq!(meta_link(1, "A & B", "x y").unwrap().1, "https://www.last.fm/music/A/_/x%20y");
        assert_eq!(meta_link(2, "A", "x").unwrap().1, "https://musicbrainz.org/search?query=A%20x&type=recording");
        assert!(meta_link(0, "A", "x").is_none());
        assert!(service_link("jellyfin-2", "1", "", "A", "x").is_none());
        assert_eq!(service_link("soundcloud", "9", "", "A", "x y").unwrap().1, "https://soundcloud.com/search?q=A%20x%20y");
        assert!(service_link("yt", "1", "", "A", "x").is_none());
    }
}

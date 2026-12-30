//! Playback across the user's linked devices. One device is the speaker; the others mirror its queue and playhead and send
//! it commands (wire format in `sync.rs`, the mirror itself is `Player::mirror`). A listening party belongs to the user, not to a device: the
//! speaker holds the connection to it and the others show its copy, so whoever takes over the sound takes over the party.

use crate::app::App;
use crate::data::Track;
use crate::gfx::*;
use crate::party::Seat;
use crate::sync::{self, Msg, Now, Who};
use crate::tip::Tip;
use eframe::egui::{self, pos2, vec2, Context, Id, Rect};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

/// A device is offline after this long without a frame.
const ONLINE: Duration = Duration::from_secs(20);
/// Gap between `Now` frames while playing, and the shortest gap while a slider is dragged.
const HEARTBEAT: Duration = Duration::from_secs(5);
const GAP: Duration = Duration::from_millis(250);
/// How long a move may take before it counts as failed, and how long once the other device says it is loading the song.
const MOVE_WAIT: Duration = Duration::from_secs(5);
const LOAD_WAIT: Duration = Duration::from_secs(20);
/// How long a speaker has to answer a request to hand playback back here before this device takes over on its own.
const PULL_WAIT: Duration = Duration::from_millis(3000);
/// After taking over like that, how long a late answer is ignored for.
const LATE: Duration = Duration::from_secs(10);
/// How long two devices may each follow the other before one of them plays.
const MUTUAL: Duration = Duration::from_millis(1500);
/// How long to wait before asking a speaker for its queue again.
const RESYNC: Duration = Duration::from_secs(2);
/// How long a local volume change wins over the speaker's frames, so a drag is not snapped back while it is in flight.
const VOL_HOLD: Duration = Duration::from_secs(2);
/// Starts closer than this are a race, settled by device id.
const TIE_MS: i64 = 500;
/// How long a device that was given the party has to show that it holds it, before it is taken back.
const HAND_WAIT: Duration = Duration::from_secs(6);
/// How long the copy of a party is kept once the device that holds it has gone: by then the room has forgotten us.
const COPY_KEPT: Duration = Duration::from_secs(90);
const POP_W: f32 = 300.;

pub struct Peer {
    pub dev: String,
    pub who: Who,
    pub now: Option<Now>,
    pub seen: Instant,
}

impl Peer {
    pub fn online(&self) -> bool {
        online(self.seen.elapsed())
    }
}

struct Moving {
    dev: String,
    until: Instant,
    ms: i64,
    /// The id the transfer went out with, told back in `Now::ack`; 0 when another device sends it.
    id: u64,
    /// The song was playing here, and does until the other device has sound.
    playing: bool,
}

impl Moving {
    fn new(dev: String, wait: Duration, id: u64, playing: bool) -> Moving {
        Moving { dev, until: Instant::now() + wait, ms: sync::epoch_ms(), id, playing }
    }

    /// Whether `now` was sent after its device got the music.
    fn answered(&self, now: &Now) -> bool {
        if self.id > 0 { now.ack >= self.id } else { now.at_ms + 1000 >= self.ms }
    }
}

#[derive(Default)]
pub struct Devices {
    pub peers: Vec<Peer>,
    moving: Option<Moving>,
    /// When this device last began playing (epoch ms), for `yields`.
    started_ms: i64,
    was_playing: bool,
    key: u64,
    sent_at: Option<Instant>,
    announce: bool,
    /// The speaker's queue goes out in full with the next frame: a device came online or asked for it.
    full: bool,
    /// The queue hash last sent in full, and the id of the last command applied here (told to whoever sent it).
    qsent: u64,
    acked: u64,
    resync_at: Option<Instant>,
    /// When this device last took over because the speaker did not answer.
    took_over: Option<Instant>,
    /// Since when the speaker has been following this device in turn.
    mutual: Option<Instant>,
    /// The party this device's playback was started in, while we are in it (`Now::party`).
    started_party: String,
    /// When the party's state last went out, the members' pictures that did, and whether the others were told of any party.
    party_at: Option<Instant>,
    pictures: Vec<String>,
    party_told: bool,
    /// When the party was given to another device that has not shown it holds it yet.
    given: Option<Instant>,
    /// The volume to give back when mirroring ends; while it is set `App::volume` is the speaker's.
    pub saved_volume: Option<f32>,
    vol_seen: f32,
    /// The last local slider value and when it moved, so the speaker's older frames do not fight a drag.
    vol_local: f32,
    vol_local_at: Option<Instant>,
    vol_at: Option<Instant>,
    /// Popover: when it opened, and the button it hangs from.
    pub open: Option<f64>,
    /// The device the bottom bar last named, drawn until it has slid away.
    bar_last: Option<(String, &'static str)>,
    pub btn: Option<Rect>,
}

pub fn online(since: Duration) -> bool {
    since < ONLINE
}

/// The playhead in seconds `now_ms` for a speaker that reported `pos` at `at_ms`.
pub fn extrapolate(pos: f32, at_ms: i64, now_ms: i64, playing: bool) -> f32 {
    if playing { pos + (now_ms - at_ms).max(0) as f32 / 1000. } else { pos }
}

/// Whether `me`, playing since `started_ms`, gives way to `other`, playing since `other_ms`: only a newer start wins, and a tie
/// goes to the lower device id.
pub fn yields(me: &str, started_ms: i64, other: &str, other_ms: i64) -> bool {
    if (other_ms - started_ms).abs() < TIE_MS { me > other } else { other_ms > started_ms }
}

/// `yields`, but what plays in a party wins over a device that knew nothing of the party when it began: someone's own music must not
/// end up in the room by accident.
fn gives_way(me: &str, mine: (i64, &str), other: &str, theirs: (i64, &str)) -> bool {
    match (mine.1.is_empty(), theirs.1.is_empty()) {
        (false, true) => false,
        (true, false) => true,
        _ => yields(me, mine.0, other, theirs.0),
    }
}

/// When the sender began playing. An older version does not say, so its frame's own time stands in.
fn began(n: &Now) -> i64 {
    if n.started_ms > 0 { n.started_ms } else { n.at_ms }
}

fn line(t: &Track) -> String {
    if t.artists.is_empty() { t.title.clone() } else { format!("{} — {}", t.title, t.artists.join(", ")) }
}

/// The icon of a device called `name`. One called Fish is a fish.
pub fn device_icon(name: &str, pc: bool) -> &'static str {
    match pc {
        _ if name.trim().eq_ignore_ascii_case("fish") => icon!("fish"),
        true => icon!("desktop"),
        false => icon!("phone"),
    }
}

/// What to call the device in the user's hands. "This {}" is how it is named among others.
pub fn device_word() -> &'static str {
    #[cfg(target_os = "ios")]
    {
        static IPAD: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        return if *IPAD.get_or_init(|| crate::ios::device() == "iPad") { "iPad" } else { "phone" };
    }
    #[allow(unreachable_code)]
    if crate::phone::is_phone() { "phone" } else { "PC" }
}

/// One device as the pickers show it.
pub struct Card {
    pub dev: String,
    pub pc: bool,
    pub name: String,
    pub sub: String,
    /// It is the speaker.
    pub playing: bool,
    /// Can't be moved to: the song's source is missing there, or the move is under way.
    pub off: bool,
    /// The music is on its way there.
    pub moving: bool,
}

impl Card {
    pub fn icon(&self) -> &'static str {
        device_icon(&self.name, self.pc)
    }
}

impl App {
    /// Whether this device takes part right now.
    pub fn remote_on(&self) -> bool {
        sync::linked() && sync::playback_on()
    }

    /// The party our playback belongs to.
    fn my_party(&self) -> &str {
        if self.party.holds() { self.party.known() } else { &self.devs.started_party }
    }

    /// The party can't come along to that device: its version is too old.
    fn strands_party(&self, dev: &str) -> bool {
        self.party.room.is_some() && !self.devs.peers.iter().any(|p| p.dev == dev && p.who.party)
    }

    /// The other devices that can be played on.
    pub fn dev_cards(&self) -> Vec<Card> {
        if !self.remote_on() {
            return vec![];
        }
        let src = self.pl.song().map(|s| s.source().to_string());
        let mut out: Vec<Card> = self
            .devs
            .peers
            .iter()
            .filter(|p| p.online() && p.who.playback)
            .map(|p| {
                let speaker = self.pl.remote.as_deref() == Some(&p.dev);
                let missing = src.as_ref().filter(|s| !speaker && !p.who.sources.is_empty() && !p.who.sources.contains(s));
                let moving = self.devs.moving.as_ref().is_some_and(|m| m.dev == p.dev);
                let live = p.now.as_ref().filter(|n| n.playing);
                let sub = match (missing, moving, live.and_then(|n| n.track.as_ref())) {
                    (Some(s), ..) => format!("Can't play {} songs", self.sources.name(s)),
                    _ if self.strands_party(&p.dev) => "Update Serafin there to move the party".into(),
                    (_, true, _) => "Moving…".into(),
                    (_, _, Some(t)) => line(t),
                    _ => "Idle".into(),
                };
                Card { dev: p.dev.clone(), pc: p.who.kind != "phone", name: p.who.name.clone(), sub, playing: live.is_some(), off: missing.is_some() || moving || self.strands_party(&p.dev), moving }
            })
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    /// The music is on its way back to this device.
    pub fn moving_here(&self) -> bool {
        self.devs.moving.as_ref().is_some_and(|m| m.dev == sync::device())
    }

    /// The device being mirrored, and its icon: "Your PC" or "Your phone", its own name only where there are
    /// several of the kind.
    pub fn mirror_of(&self) -> Option<(String, &'static str)> {
        let dev = self.pl.remote.as_deref()?;
        let p = self.devs.peers.iter().find(|p| p.dev == dev);
        let pc = p.is_none_or(|p| p.who.kind != "phone");
        let name = match p {
            None => "Another device".into(),
            Some(p) if self.devs.peers.iter().filter(|o| (o.who.kind != "phone") == pc).count() > 1 => p.who.name.clone(),
            Some(_) => if pc { "Your PC" } else { "Your phone" }.into(),
        };
        Some((name, device_icon(p.map_or("", |p| &p.who.name), pc)))
    }

    /// What a tap on a device card does: `None` is this device. Moves the queue there, or asks the speaker to send it.
    pub fn play_on(&mut self, ctx: &Context, target: Option<String>) {
        let me = sync::device();
        let to = target.unwrap_or_else(|| me.clone());
        if to != me && self.strands_party(&to) {
            return crate::toast::info(format!("Update Serafin on {} to move the party there", self.peer_name(&to)));
        }
        match self.pl.remote.clone() {
            Some(speaker) if speaker == to => {}
            Some(speaker) if to == me && !self.devs.peers.iter().any(|p| p.dev == speaker && p.online()) => {
                self.pl.resume_here(ctx);
                self.mirror_ends();
            }
            Some(speaker) => {
                sync::send_msg(Msg::Pull { to: speaker, from: to.clone() });
                let wait = if to == me { PULL_WAIT } else { MOVE_WAIT };
                self.devs.moving = Some(Moving::new(to, wait, 0, false));
            }
            None if to != me => {
                let mut now = self.snapshot(true);
                now.heard = self.pl.song().and_then(|s| self.history.heard(s));
                now.ack = crate::player::cmd_id();
                self.devs.moving = Some(Moving::new(to.clone(), MOVE_WAIT, now.ack, now.playing));
                sync::send_msg(Msg::Transfer { to, now, from: me });
            }
            None => {}
        }
        ctx.request_repaint_after(MOVE_WAIT);
    }

    /// This device's playback as a `Now`; the queue goes along only if `full`.
    fn snapshot(&self, full: bool) -> Now {
        Now {
            track: self.pl.song().map(|s| s.track()),
            queue: if full { self.pl.shared_queue() } else { Vec::new() },
            from: self.pl.from.clone(),
            qkey: self.pl.queue_key(),
            ack: self.devs.acked,
            cur_index: self.pl.shared_index(),
            playing: self.pl.playing,
            pos_ms: (self.pl.pos * 1000.) as i64,
            at_ms: sync::epoch_ms(),
            volume: self.volume,
            shuffle: self.pl.shuffle,
            repeat: self.pl.repeat,
            endless: self.pl.endless,
            heard: None,
            started_ms: self.devs.started_ms,
            loading: self.pl.buffering(),
            sent_ms: 0,
            party: self.my_party().into(),
        }
    }

    fn mirror_ends(&mut self) {
        if let Some(v) = self.devs.saved_volume.take() {
            self.volume = v;
            self.apply_volume();
        }
    }

    /// Follows `dev`; false while the queue it means is not the one held here (it was asked for).
    fn mirror_to(&mut self, ctx: &Context, dev: &str, now: &Now) -> bool {
        let fresh = self.pl.remote.is_none();
        if !self.pl.mirror(ctx, dev, now) {
            // Not the queue held here: ask for it rather than show the wrong one.
            if self.devs.resync_at.is_none_or(|t| t.elapsed() >= RESYNC) {
                sync::send_msg(Msg::Cmd { to: dev.into(), op: "resync".into(), arg: 0., id: 0, track: String::new(), queue: vec![] });
                self.devs.resync_at = Some(Instant::now());
            }
            return false;
        }
        if fresh {
            self.devs.saved_volume = Some(self.volume);
        }
        let same = (now.volume - self.volume).abs() <= 0.004;
        let dragging = self.devs.vol_local_at.is_some_and(|t| t.elapsed() < VOL_HOLD);
        // A frame from before the speaker applied a drag must not yank the slider back under the finger.
        if fresh || same || !dragging {
            if !same {
                self.devs.vol_local_at = None;
            }
            self.volume = now.volume;
            (self.devs.vol_seen, self.devs.vol_local) = (now.volume, now.volume);
        }
        true
    }

    /// Another device may know nothing of what plays here, nor of the party.
    fn tell_all(&mut self) {
        (self.devs.announce, self.devs.full, self.party.dirty) = (true, true, true);
        self.devs.pictures.clear();
    }

    fn upsert(&mut self, dev: &str, who: Option<Who>) -> &mut Peer {
        let i = match self.devs.peers.iter().position(|p| p.dev == dev) {
            Some(i) => i,
            None => {
                self.devs.peers.push(Peer { dev: dev.into(), who: Who { playback: true, ..Default::default() }, now: None, seen: Instant::now().checked_sub(ONLINE).unwrap_or_else(Instant::now) });
                self.devs.peers.len() - 1
            }
        };
        if !self.devs.peers[i].online() {
            self.tell_all();
        }
        let p = &mut self.devs.peers[i];
        p.seen = Instant::now();
        if let Some(w) = who {
            p.who = w;
        }
        p
    }

    fn on_now(&mut self, ctx: &Context, dev: &str, now: Now) {
        let mut moved = false;
        if let Some(m) = self.devs.moving.as_mut().filter(|m| m.dev == dev && m.answered(&now)) {
            if now.playing && now.loading {
                // It has the music but no sound yet: whoever plays now goes on until it does.
                m.until = m.until.max(Instant::now() + LOAD_WAIT);
                return;
            }
            if m.playing && !now.playing {
                let name = self.peer_name(dev);
                self.devs.moving = None;
                self.devs.announce = true;
                return crate::toast::info(format!("{name} couldn’t play this song"));
            }
            moved = true;
        }
        let take = match self.pl.remote.as_deref() {
            Some(d) if d == dev => true,
            _ if moved => true,
            _ if !now.playing => false,
            // Its own music, begun without knowing of the party that is held here.
            None if self.party.holds() && now.party.is_empty() => false,
            // Following another device already: only one that took over from it counts, not a frame it sent before giving way.
            Some(d) => self.devs.peers.iter().find(|p| p.dev == d).and_then(|p| p.now.as_ref()).is_none_or(|n| !n.playing || gives_way(d, (began(n), &n.party), dev, (began(&now), &now.party))),
            None => !self.pl.playing || gives_way(&sync::device(), (self.devs.started_ms, self.my_party()), dev, (began(&now), &now.party)),
        };
        if take && self.mirror_to(ctx, dev, &now) && self.devs.moving.as_ref().is_some_and(|m| m.dev == dev) {
            self.devs.moving = None;
        }
    }

    fn peer_name(&self, dev: &str) -> String {
        self.devs.peers.iter().find(|p| p.dev == dev).map_or_else(|| "the device".into(), |p| p.who.name.clone())
    }

    /// A command from another device, applied as if it were done here. `id` is told back in the next `Now`.
    fn on_cmd(&mut self, ctx: &Context, op: &str, arg: f64, id: u64, track: &str, queue: &[Track]) {
        if self.pl.remote.is_some() {
            return;
        }
        self.devs.acked = self.devs.acked.max(id);
        match op {
            "resync" => self.devs.full = true,
            "play" if !self.pl.playing => self.pl.toggle(ctx),
            "pause" if self.pl.playing => self.pl.toggle(ctx),
            "toggle" => self.pl.toggle(ctx),
            "next" => self.pl.next(ctx),
            "prev" => self.pl.prev(ctx),
            "seek" => self.pl.seek(arg as f32),
            "volume" => {
                self.volume = (arg as f32).clamp(0., 1.);
                self.push_volume();
            }
            "jump" => self.pl.jump_shared(ctx, arg as usize, track),
            "shuffle" => self.pl.toggle_shuffle(),
            "repeat" => self.pl.toggle_repeat(),
            "endless" => self.pl.toggle_endless(),
            "queue" => self.pl.apply_upcoming(track, queue),
            _ => {}
        }
    }

    fn on_transfer(&mut self, ctx: &Context, now: Now) {
        // This device gave up waiting for it and already plays the song.
        let same = self.pl.song().is_some_and(|s| now.track.as_ref().is_some_and(|t| t.id == s.id()));
        if same && self.pl.playing && self.pl.remote.is_none() && self.devs.took_over.is_some_and(|t| t.elapsed() < LATE) {
            return;
        }
        self.devs.acked = self.devs.acked.max(now.ack);
        if self.pl.remote.is_some() {
            self.pl.leave_remote();
            self.mirror_ends();
        }
        self.devs.moving = None;
        let pos = now.pos_ms as f32 / 1000.;
        let at = extrapolate(pos, now.at_ms, sync::epoch_ms(), now.running());
        self.pl.play_from(ctx, &now.queue, now.cur_index, at, !now.playing, now.from.clone());
        if now.running() {
            self.pl.catch_up(pos, now.at_ms);
        }
        if let (Some(s), Some(h)) = (self.pl.song(), now.heard) {
            self.history.resume(s, h);
        }
        (self.pl.shuffle, self.pl.repeat, self.pl.endless) = (now.shuffle, now.repeat.min(2), now.endless);
        // Clear of a tie, or a song handed on right after it started would go straight back.
        self.devs.started_ms = sync::epoch_ms().max(now.started_ms + TIE_MS);
        self.devs.started_party = if now.party.is_empty() { self.party.known().into() } else { now.party };
        self.devs.announce = true;
    }

    /// Call every frame: applies what the other devices sent and tells them what plays here.
    pub fn remote_tick(&mut self, ctx: &Context) {
        let msgs = sync::take_inbox();
        if !self.remote_on() {
            if self.pl.remote.is_some() {
                self.pl.leave_remote();
                self.mirror_ends();
            }
            self.devs.moving = None;
            if self.party.via.is_some() {
                self.party.forget();
            }
            self.party.speaker = None;
            self.party.asks.lock().unwrap().clear();
            sync::set_role("");
            self.tell_all();
            return;
        }
        let ids = self.sources.enabled_ids();
        sync::set_sources(ids);
        for m in msgs {
            match m {
                Msg::Ping { dev, who, at } => {
                    if at == 0 {
                        // A hello: one of the two just connected, and may have missed what happened here meanwhile.
                        self.tell_all();
                    }
                    self.upsert(&dev, Some(who));
                }
                Msg::Bye { dev, .. } => {
                    if let Some(p) = self.devs.peers.iter_mut().find(|p| p.dev == dev) {
                        p.seen = Instant::now().checked_sub(ONLINE).unwrap_or(p.seen);
                    }
                }
                Msg::Now { dev, now } => {
                    self.upsert(&dev, None).now = Some(now.clone());
                    self.on_now(ctx, &dev, now);
                }
                Msg::Cmd { op, arg, id, track, queue, .. } => self.on_cmd(ctx, &op, arg, id, &track, &queue),
                Msg::Transfer { now, .. } => self.on_transfer(ctx, now),
                Msg::Pull { from, .. } if self.pl.remote.is_none() && self.pl.song().is_some() => self.play_on(ctx, Some(from)),
                Msg::Party { dev, to, seat } => self.on_party(ctx, &dev, &to, seat.map(|s| *s)),
                Msg::Ask { frame, .. } => {
                    if let Some(f) = sync::unhex(&frame) {
                        self.party_asked(ctx, &f);
                    }
                }
                _ => {}
            }
        }
        if let Some(dev) = self.pl.remote.clone() {
            let speaker = self.devs.peers.iter().find(|p| p.dev == dev && p.online() && p.who.playback);
            let mutual = speaker.is_some_and(|p| p.who.following == sync::device());
            if speaker.is_none() {
                self.pl.leave_remote();
                self.mirror_ends();
            } else if !mutual {
                self.devs.mutual = None;
            } else if self.devs.mutual.get_or_insert_with(Instant::now).elapsed() < MUTUAL {
                ctx.request_repaint_after(MUTUAL);
            } else if sync::device() < dev {
                // Each follows the other, so nobody plays: one of the two has to.
                self.devs.mutual = None;
                self.pl.resume_here(ctx);
                self.mirror_ends();
            }
        }
        // A song started here (`Player::unmirror`) leaves mirror mode without either check above: hand the volume back too.
        if handed_back(self.pl.remote.as_deref(), self.devs.saved_volume).is_some() {
            self.mirror_ends();
        }
        if let Some(m) = self.devs.moving.as_mut().filter(|m| m.playing && !self.pl.playing && self.pl.remote.is_none()) {
            // Paused while the other device was still loading: it must not start after all.
            m.playing = false;
            sync::send_msg(Msg::Cmd { to: m.dev.clone(), op: "pause".into(), arg: 0., id: 0, track: String::new(), queue: vec![] });
        }
        if let Some(m) = &self.devs.moving {
            let back = m.dev == sync::device() && self.pl.remote.is_some();
            match m.until.checked_duration_since(Instant::now()) {
                Some(left) => ctx.request_repaint_after(left),
                // The speaker went away without saying so. This device holds its queue, so it carries on from there.
                None if back => {
                    self.pl.resume_here(ctx);
                    self.mirror_ends();
                    self.devs.moving = None;
                    self.devs.took_over = Some(Instant::now());
                    crate::toast::info("The other device didn’t answer, so it plays here");
                }
                None => {
                    let name = self.peer_name(&m.dev);
                    crate::toast::info(format!("Couldn’t reach {name}"));
                    self.devs.moving = None;
                }
            }
        }
        // Before the frame below, so that nobody sees this device play and follow at once.
        sync::set_role(self.pl.remote.as_deref().unwrap_or_default());
        let mirror = self.pl.remote.is_some();
        let local = !mirror && self.pl.playing;
        if local && !self.devs.was_playing {
            self.devs.started_ms = self.devs.started_ms.max(sync::epoch_ms());
            self.devs.started_party = self.party.known().into();
        }
        self.devs.was_playing = local;
        self.share_party(ctx, local);
        if mirror {
            return self.mirror_volume(ctx);
        }
        if self.pl.song().is_none() {
            return;
        }
        let (qkey, loading) = (self.pl.queue_key(), self.pl.buffering());
        if loading {
            // The others hold still, and may be playing on, until this device says it has sound.
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let mut h = DefaultHasher::new();
        (self.pl.playing, loading, self.pl.seeks, (self.volume * 255.) as u8, self.pl.shuffle, self.pl.repeat, self.pl.endless, self.pl.shared_index(), qkey, self.devs.acked).hash(&mut h);
        let key = h.finish().max(1);
        let since = self.devs.sent_at.map(|t| t.elapsed());
        let beat = self.pl.playing && since.is_none_or(|s| s >= HEARTBEAT);
        if key == self.devs.key && !beat && !self.devs.announce && !self.devs.full {
            return;
        }
        if let Some(left) = since.and_then(|s| GAP.checked_sub(s)) {
            return ctx.request_repaint_after(left);
        }
        // The queue is sent when it changed or a device needs it, and otherwise only vouched for by its hash.
        let full = qkey != self.devs.qsent || self.devs.full;
        let now = self.snapshot(full);
        sync::send_msg(Msg::Now { dev: sync::device(), now });
        (self.devs.key, self.devs.sent_at, self.devs.announce, self.devs.full) = (key, Some(Instant::now()), false, false);
        if full {
            self.devs.qsent = qkey;
        }
    }

    /// What another device says about the party.
    fn on_party(&mut self, ctx: &Context, dev: &str, to: &str, seat: Option<Seat>) {
        let from_holder = self.party.via.as_deref() == Some(dev);
        let Some(s) = seat else {
            if from_holder {
                self.party.forget();
                self.devs.given = None;
            }
            return;
        };
        let same = self.party.copy.as_ref().is_some_and(|c| c.same_party(&s));
        if to == sync::device() {
            if self.party.holds() && !self.party_seat().is_some_and(|m| m.same_party(&s)) {
                self.party.leave();
            }
            self.devs.given = None;
            return self.party_resume(ctx, s);
        }
        if !to.is_empty() {
            return;
        }
        if let Some(mine) = self.party_seat() {
            let follows = self.pl.remote.as_deref() == Some(dev);
            if mine.same_party(&s) {
                if (s.turn, dev) < (mine.turn, &sync::device()) {
                    // It has been away and doesn't know yet.
                    return self.party.dirty = true;
                }
            } else if follows {
                // One party at a time: the one that plays.
                self.party.leave();
            } else {
                return;
            }
        } else if !from_holder && same && s.turn <= self.party.turn {
            return;
        }
        self.devs.given = None;
        self.party.show(dev, s);
        ctx.request_repaint();
    }

    /// Keeps the party with the device that plays, and the others informed of it. `local`: this one plays.
    fn share_party(&mut self, ctx: &Context, local: bool) {
        if self.party.known().is_empty() {
            self.devs.started_party.clear();
        }
        let takes = |s: &App, dev: &str| s.devs.peers.iter().any(|p| p.dev == dev && p.who.party);
        if let Some(dev) = self.pl.remote.clone().filter(|_| self.party.holds()) {
            if takes(self, &dev) {
                if let Some(s) = self.party_hand_over(&dev) {
                    sync::send_msg(Msg::Party { dev: sync::device(), to: dev, seat: Some(Box::new(s)) });
                    self.devs.given = Some(Instant::now());
                }
            } else {
                // Too old to take it, so the party stays here and so does the sound.
                self.pl.leave_remote();
                self.mirror_ends();
            }
        }
        self.party.speaker = self.pl.remote.clone().filter(|d| takes(self, d));
        if let Some(dev) = self.party.via.clone() {
            let away = self.devs.peers.iter().find(|p| p.dev == dev).map_or(COPY_KEPT, |p| p.seen.elapsed());
            let unanswered = self.devs.given.is_some_and(|t| t.elapsed() >= HAND_WAIT);
            if unanswered || (local && !online(away)) {
                self.devs.given = None;
                if let Some(mut s) = self.party.copy.clone() {
                    // Past the turn it would have there, should it get the party after all.
                    s.turn += 1;
                    self.party_resume(ctx, s);
                }
            } else if away >= COPY_KEPT {
                self.party.forget();
            } else {
                self.party.reconnecting |= !online(away);
            }
        }
        let asks = std::mem::take(&mut *self.party.asks.lock().unwrap());
        let to = if self.party.holds() { String::new() } else { self.party.via.clone().or_else(|| self.party.speaker.clone()).unwrap_or_default() };
        for f in asks.iter().filter(|_| self.party.holds() || !to.is_empty()) {
            sync::send_msg(Msg::Ask { to: to.clone(), frame: sync::hex(f) });
        }
        if self.party.via.is_some() || !self.devs.peers.iter().any(|p| p.online() && p.who.party) {
            return self.devs.party_told &= self.party.via.is_none();
        }
        // Due when something changed, or once to say that the party is over.
        if !(if self.party.holds() { self.party.dirty } else { self.devs.party_told }) {
            return;
        }
        if let Some(left) = self.devs.party_at.and_then(|t| GAP.checked_sub(t.elapsed())) {
            return ctx.request_repaint_after(left);
        }
        let seat = self.party_seat();
        if seat.is_some() || self.devs.party_told {
            for uri in seat.iter().flat_map(Seat::pictures) {
                if !self.devs.pictures.contains(uri) {
                    if let Some(png) = crate::profile::picture(uri) {
                        sync::send_msg(Msg::Picture { png: sync::hex(&png) });
                        self.devs.pictures.push(uri.clone());
                    }
                }
            }
            self.devs.party_told = seat.is_some();
            sync::send_msg(Msg::Party { dev: sync::device(), to: String::new(), seat: seat.map(Box::new) });
        }
        (self.party.dirty, self.devs.party_at) = (false, Some(Instant::now()));
    }

    /// The volume slider drives the speaker while mirroring.
    fn mirror_volume(&mut self, ctx: &Context) {
        if (self.volume - self.devs.vol_local).abs() > 0.004 {
            self.devs.vol_local = self.volume;
            self.devs.vol_local_at = Some(Instant::now());
        }
        if (self.volume - self.devs.vol_seen).abs() <= 0.004 {
            return;
        }
        if let Some(left) = self.devs.vol_at.and_then(|t| GAP.checked_sub(t.elapsed())) {
            return ctx.request_repaint_after(left);
        }
        if let Some(to) = self.pl.remote.clone() {
            sync::send_msg(Msg::Cmd { to, op: "volume".into(), arg: self.volume as f64, id: 0, track: String::new(), queue: vec![] });
        }
        (self.devs.vol_seen, self.devs.vol_at) = (self.volume, Some(Instant::now()));
    }

    /// Whether the devices button shows.
    pub fn devices_shown(&self) -> bool {
        self.remote_on()
    }

    /// The popover under the devices button: this computer and the other devices.
    pub fn devices_popover(&mut self, ctx: &Context) {
        let Some(btn) = self.devs.btn else { return };
        let liquid = crate::glass::liquid_on();
        let mut open = self.devs.open.is_some();
        if !liquid && !open {
            return;
        }
        if open && (!self.remote_on() || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))) {
            self.devs.open = None;
            open = false;
        }
        if !liquid && !open {
            return;
        }
        let (t, now) = (self.t, ctx.input(|i| i.time));
        let k = if let Some(t0) = self.devs.open {
            if reduced_motion() { 1. } else { ease_out((((now - t0) / 0.14) as f32).min(1.)) }
        } else {
            0.
        };
        if open && k < 1. {
            ctx.request_repaint();
        }
        let cards = self.dev_cards();
        let (mirroring, moving_here, t_now) = (self.pl.remote.is_some(), self.moving_here(), now as f32);
        let (pad, row) = (14., 52.);
        let h = pad * 2. + 34. + row + 26. + if cards.is_empty() { 30. } else { cards.len() as f32 * row };
        let scr = ctx.content_rect();
        let x0 = btn.min.x.clamp(scr.min.x + 12., (scr.max.x - 12. - POP_W).max(scr.min.x + 12.));
        // Opens away from the nearer screen edge: down from the player's header, up from the bar at the bottom.
        let y_base = if btn.center().y < scr.center().y { btn.max.y + 8. } else { (btn.min.y - 8. - h).max(scr.min.y + 8.) };
        let full_rect = Rect::from_min_size(pos2(x0, y_base), vec2(POP_W, h));
        if open && ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !full_rect.contains(p) && !btn.contains(p))) {
            self.devs.open = None;
            open = false;
        }
        let morph = if liquid {
            let m = crate::liquid::popup_morph(ctx, Id::unique("devices-pop"), open, btn, full_rect, 16.);
            if !open && !m.live {
                return;
            }
            Some(m)
        } else {
            if !open {
                return;
            }
            None
        };
        let mut pick: Option<Option<String>> = None;
        let non_liquid_y = if btn.center().y < scr.center().y { y_base - 6. * (1. - k) } else { y_base + 6. * (1. - k) };
        let non_liquid_rect = Rect::from_min_size(pos2(x0, non_liquid_y), vec2(POP_W, h));
        let area_pos = morph.map_or(non_liquid_rect.min, |m| m.rect.min);
        egui::Area::new(Id::unique("devices-pop")).order(egui::Order::Foreground).interactable(open).fixed_pos(area_pos).show(ctx, |ui| {
            if open {
                ui.allocate_rect(morph.map_or(non_liquid_rect, |m| m.rect), egui::Sense::click_and_drag());
            }
            let mut draw_body = |ui: &mut egui::Ui, rect: Rect| {
                let p = ui.painter().clone();
                let (l, w) = (rect.min.x + pad, POP_W - 2. * pad);
                let mut y = rect.min.y + pad;
                trunc(&p, pos2(l, y + 11.), w, "Play on", font_w(15., Weight::Bold), t.tx);
                y += 34.;
                let here = if mirroring { "Idle".to_string() } else if self.pl.playing { "Playing here".into() } else { "This device".into() };
                let dev = |ui: &egui::Ui, key: &str, y: f32, ic: &'static str, name: &str, sub: &str, active: bool, dim: bool, moving: bool| {
                    let r = Rect::from_min_size(pos2(l, y), vec2(w, row - 4.));
                    let hit = if open {
                        press(ui, key, r)
                    } else {
                        ui.interact(r, ui.scope_id().with(key), egui::Sense::hover())
                    };
                    if active || (open && hit.hovered()) {
                        p.rect_filled(r, rad(12.), t.tx.gamma_multiply(if active { 0.1 } else { 0.06 }));
                    }
                    let a = if dim { 0.45 } else { 1. };
                    p.circle_filled(pos2(r.min.x + 22., r.center().y), 17., t.tx.gamma_multiply(0.08));
                    icon(ui, ic, pos2(r.min.x + 22., r.center().y), 17., t.tx.gamma_multiply(0.8 * a));
                    trunc(&p, pos2(r.min.x + 50., r.center().y - 8.), w - 50. - 30., name, font_w(13., Weight::Semi), t.tx.gamma_multiply(a));
                    trunc(&p, pos2(r.min.x + 50., r.center().y + 9.), w - 50. - 30., sub, font(11.5), t.tm);
                    if moving {
                        crate::page::spinner(&p, pos2(r.max.x - 16., r.center().y), 7., t_now, t.tx);
                        ui.ctx().request_repaint();
                    } else if active {
                        icon(ui, icon!("check"), pos2(r.max.x - 16., r.center().y), 15., t.tx);
                    }
                    open && hit.clicked() && !dim
                };
                let this = format!("This {}", device_word());
                if dev(ui, "pop-here", y, device_icon(&sync::device_name(), !crate::phone::is_phone()), &this, &here, !mirroring, false, moving_here) && mirroring {
                    pick = Some(None);
                }
                y += row;
                crate::party::label(&p, &t, pos2(l, y + 10.), w, "Your devices");
                y += 26.;
                if cards.is_empty() {
                    trunc(&p, pos2(l, y + 8.), w, "No other devices online", font(12.), t.tm);
                }
                for c in &cards {
                    let active = self.pl.remote.as_deref() == Some(&c.dev);
                    if dev(ui, &c.dev, y, c.icon(), &c.name, &c.sub, active, c.off && !c.moving, c.moving) && !active {
                        pick = Some(Some(c.dev.clone()));
                    }
                    y += row;
                }
            };
            if let Some(m) = morph {
                let bg_p = ui.painter().clone().with_clip_rect(scr);
                crate::liquid::popover_bg(&bg_p, &t, m.rect, m.radius, m.presence);
                if m.content_alpha > 0.01 {
                    ui.set_clip_rect(m.rect.shrink(1.0).intersect(scr));
                    ui.set_opacity(m.content_alpha);
                    crate::liquid::with_on_glass(true, || draw_body(ui, full_rect.translate(m.content_offset)));
                }
            } else {
                ui.set_opacity(k);
                let p = ui.painter().clone().with_clip_rect(scr);
                shadow(&p, non_liquid_rect, 16., 16, 40, 102);
                p.rect_filled(non_liquid_rect, rad(16.), t.s2);
                p.rect_stroke(non_liquid_rect, rad(16.), egui::Stroke::new(1., t.edge()), egui::StrokeKind::Inside);
                ui.set_clip_rect(scr);
                draw_body(ui, non_liquid_rect);
            }
        });
        if let Some(target) = pick {
            self.play_on(ctx, target);
            self.devs.open = None;
        }
    }
}

const BAR_H: f32 = 34.;
const BAR_GAP: f32 = 10.;
const RADIUS: f32 = 12.;

/// Desktop: while another device plays, a floating pill along the bottom of the window (`full`) with its name at the right that
/// opens the device picker. Slides up by `k` (0 to 1), and back down as `mirror` goes (the last name stays for the way out);
/// returns the window above it.
pub fn remote_bar(ui: &mut egui::Ui, t: &crate::theme::Theme, devs: &mut Devices, mirror: Option<(String, &'static str)>, full: Rect, k: f32) -> Rect {
    // The page and the player card already keep their own margin above it.
    let room = (BAR_H + BAR_GAP) * k;
    let rest = Rect::from_min_max(full.min, pos2(full.max.x, full.max.y - room));
    if mirror.is_some() {
        devs.bar_last = mirror;
    }
    let Some((name, ic)) = devs.bar_last.clone() else { return rest };
    // Rises from below the window edge, so it is never drawn over the page while it is still sliding.
    let top = full.max.y - BAR_GAP - BAR_H + (BAR_H + BAR_GAP) * (1. - k);
    let bar = Rect::from_min_size(pos2(full.min.x + BAR_GAP, top), vec2(full.width() - 2. * BAR_GAP, BAR_H));
    let p = ui.painter().with_clip_rect(full);
    shadow(&p, bar, rad(RADIUS), 4, 20, 90);
    p.rect_filled(bar, rad(RADIUS), t.ax);
    let font = font(12.);
    let tw = text_w(&p, &name, font.clone()).min(bar.width() / 2.);
    let r = Rect::from_min_max(pos2(bar.max.x - tw - 52., bar.min.y), bar.max);
    let resp = press(ui, "remote-bar", r);
    // Lit while hovered or pressed, and as long as the picker it opened is up.
    let lit = ui.ctx().calm_bool_ease(ui.scope_id().with("remote-bar-lit"), resp.hovered() || devs.open.is_some(), 0.12, ease_out);
    let down = if resp.is_pointer_button_down_on() { 0.1 } else { 0. };
    p.rect_filled(r, rad(RADIUS), t.on_ax.gamma_multiply(0.14 * lit + down));
    let y = bar.center().y;
    icon(ui, ic, pos2(r.min.x + 20., y), 14., t.on_ax);
    trunc(&p, pos2(r.min.x + 34., y), tw, &name, font, t.on_ax);
    // The picker hangs from whichever button opened it; the header button is drawn too, so only a press may set the anchor.
    if resp.clicked() {
        (devs.btn, devs.open) = (Some(r), if devs.open.is_some() { None } else { Some(ui.input(|i| i.time)) });
    }
    rest
}

/// Desktop: the devices button in the player's header, centred on `at`; accent while another device plays.
pub fn devices_button(ui: &mut egui::Ui, t: &crate::theme::Theme, devs: &mut Devices, mirror: bool, at: egui::Pos2, col: egui::Color32) {
    let r = Rect::from_center_size(at, vec2(32., 32.));
    let resp = glyph_button(ui, "devices-btn", at, 32., icon!("speaker"), 16., if mirror { t.ax } else { col });
    if resp.tip(t, "Your devices").clicked() {
        (devs.btn, devs.open) = (Some(r), if devs.open.is_some() { None } else { Some(ui.input(|i| i.time)) });
    }
}

/// The local volume a finished mirror hands back: one was put away and nothing is mirrored any more.
fn handed_back(remote: Option<&str>, saved: Option<f32>) -> Option<f32> {
    saved.filter(|_| remote.is_none())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::epoch_ms;

    fn now() -> Now {
        Now { track: Some(Track { id: "a".into(), title: "T".into(), artists: vec!["X".into(), "Y".into()], ..Default::default() }), queue: vec![Track { id: "a".into(), ..Default::default() }], cur_index: 4, playing: true, pos_ms: 12_500, at_ms: 99, volume: 0.5, shuffle: true, repeat: 2, endless: true, qkey: 7, ack: 3, heard: Some((31., true)), started_ms: 50, loading: true, sent_ms: 0, party: "p".into(), from: None }
    }

    #[test]
    fn a_party_wins_over_music_that_knew_nothing_of_it() {
        // The party's device began first, so only the party decides.
        assert!(!gives_way("a", (1_000, "X"), "b", (9_000, "")));
        assert!(gives_way("b", (9_000, ""), "a", (1_000, "X")));
        // A song started where the party was showing takes the sound (and the party) over.
        assert!(gives_way("a", (1_000, "X"), "b", (9_000, "X")));
        assert!(!gives_way("b", (9_000, "X"), "a", (1_000, "X")));
        assert!(gives_way("a", (1_000, ""), "b", (9_000, "")));
    }

    #[test]
    fn frames_round_trip() {
        let msgs = [
            Msg::Now { dev: "d".into(), now: now() },
            Msg::Cmd { to: "d".into(), op: "seek".into(), arg: 31.5, id: 9, track: "a".into(), queue: vec![Track::default()] },
            Msg::Transfer { to: "d".into(), now: now(), from: "e".into() },
            Msg::Pull { to: "d".into(), from: "e".into() },
            Msg::Ping { dev: "d".into(), who: Who { name: "A".into(), kind: "pc".into(), playback: true, sources: vec!["yt".into()], following: "e".into(), party: true, key: String::new() }, at: 5 },
        ];
        for m in msgs {
            let a = serde_json::to_value(&m).unwrap();
            let back: Msg = serde_json::from_value(a.clone()).unwrap();
            assert_eq!(serde_json::to_value(&back).unwrap(), a);
        }
        let Msg::Now { now: n, .. } = serde_json::from_str(&serde_json::to_string(&Msg::Now { dev: "d".into(), now: now() }).unwrap()).unwrap() else { panic!() };
        assert_eq!((n.cur_index, n.pos_ms, n.repeat, n.endless, n.queue.len(), n.heard, n.qkey, n.ack), (4, 12_500, 2, true, 1, Some((31., true)), 7, 3));
    }

    #[test]
    fn old_hellos_still_parse() {
        let Msg::Hello { hist, who, .. } = serde_json::from_str(r#"{"t":"hello","dev":"a","have":{},"reply":false}"#).unwrap() else { panic!() };
        assert!(hist && !who.playback && who.name.is_empty());
    }

    #[test]
    fn playhead_runs_only_while_playing() {
        assert_eq!(extrapolate(10., 1_000, 3_500, true), 12.5);
        assert_eq!(extrapolate(10., 1_000, 3_500, false), 10.);
        assert_eq!(extrapolate(10., 5_000, 3_500, true), 10.);
        assert!(epoch_ms() > 0);
    }

    #[test]
    fn a_finished_mirror_hands_the_local_volume_back() {
        // Starting a song here clears `pl.remote` directly, so this check is what stands between the user and the speaker's volume.
        assert_eq!(handed_back(None, Some(0.8)), Some(0.8));
        assert_eq!(handed_back(Some("d"), Some(0.8)), None);
        assert_eq!(handed_back(None, None), None);
    }

    #[test]
    fn devices_age_out() {
        assert!(online(Duration::from_secs(19)));
        assert!(!online(Duration::from_secs(20)));
    }

    #[test]
    fn newer_start_wins_and_ties_go_by_id() {
        // The other began after this device did: this one pauses.
        assert!(yields("a", 1_000, "b", 5_000));
        // This device began later: it keeps playing.
        assert!(!yields("a", 5_000, "b", 1_000));
        // A race: exactly one of the two gives way.
        assert_ne!(yields("a", 1_000, "b", 1_200), yields("b", 1_200, "a", 1_000));
        // Both long at it when they meet, each frame newer than either start: still exactly one.
        let playing = |started_ms| Now { playing: true, started_ms, at_ms: 900_000, ..Default::default() };
        let (a, b) = (playing(1_000), playing(100_000));
        assert_ne!(yields("a", began(&a), "b", began(&b)), yields("b", began(&b), "a", began(&a)));
    }

    #[test]
    fn a_move_is_answered_by_its_ack_not_by_an_older_frame() {
        let m = Moving::new("d".into(), MOVE_WAIT, 9, true);
        assert!(!m.answered(&Now { ack: 8, at_ms: i64::MAX - 1000, ..Default::default() }));
        assert!(m.answered(&Now { ack: 9, ..Default::default() }));
    }
}

//! Playback across the user's linked devices. One device is the speaker; the others mirror its queue and playhead and send
//! it commands (wire format in `sync.rs`, the mirror itself is `Player::mirror`). Off while in a party.

use crate::app::App;
use crate::data::Track;
use crate::gfx::*;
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
/// How long a move may take before it counts as failed.
const MOVE_WAIT: Duration = Duration::from_secs(5);
/// How long a speaker has to answer a request to hand playback back here before this device takes over on its own.
const PULL_WAIT: Duration = Duration::from_millis(2000);
/// How long to wait before asking a speaker for its queue again.
const RESYNC: Duration = Duration::from_secs(2);
/// How long a local volume change wins over the speaker's frames, so a drag is not snapped back while it is in flight.
const VOL_HOLD: Duration = Duration::from_secs(2);
/// Starts closer than this are a race, settled by device id.
const TIE_MS: i64 = 500;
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
    at: Instant,
    ms: i64,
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
    bar_last: Option<(String, bool)>,
    pub btn: Option<Rect>,
}

pub fn online(since: Duration) -> bool {
    since < ONLINE
}

/// The playhead in seconds `now_ms` for a speaker that reported `pos` at `at_ms`.
pub fn extrapolate(pos: f32, at_ms: i64, now_ms: i64, playing: bool) -> f32 {
    if playing { pos + (now_ms - at_ms).max(0) as f32 / 1000. } else { pos }
}

/// Whether this device, playing since `started_ms`, must pause for `other`'s announcement at `at_ms`: only a newer start
/// wins, and a tie goes to the lower device id.
pub fn yields(me: &str, started_ms: i64, other: &str, at_ms: i64) -> bool {
    if (at_ms - started_ms).abs() < TIE_MS { me > other } else { at_ms > started_ms }
}

fn line(t: &Track) -> String {
    if t.artists.is_empty() { t.title.clone() } else { format!("{} — {}", t.title, t.artists.join(", ")) }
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
        if self.pc { icon!("desktop") } else { icon!("phone") }
    }
}

impl App {
    /// Whether this device takes part right now.
    pub fn remote_on(&self) -> bool {
        sync::linked() && sync::playback_on() && self.party.room.is_none()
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
                    (_, true, _) => "Moving…".into(),
                    (_, _, Some(t)) => line(t),
                    _ => "Idle".into(),
                };
                Card { dev: p.dev.clone(), pc: p.who.kind != "phone", name: p.who.name.clone(), sub, playing: live.is_some(), off: missing.is_some() || moving, moving }
            })
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    /// The music is on its way back to this device.
    pub fn moving_here(&self) -> bool {
        self.devs.moving.as_ref().is_some_and(|m| m.dev == sync::device())
    }

    /// Name and kind of the device being mirrored.
    pub fn mirror_of(&self) -> Option<(String, bool)> {
        let dev = self.pl.remote.as_deref()?;
        let p = self.devs.peers.iter().find(|p| p.dev == dev);
        Some((p.map_or_else(|| "another device".into(), |p| p.who.name.clone()), p.is_none_or(|p| p.who.kind != "phone")))
    }

    /// What a tap on a device card does: `None` is this device. Moves the queue there, or asks the speaker to send it.
    pub fn play_on(&mut self, ctx: &Context, target: Option<String>) {
        let me = sync::device();
        let to = target.unwrap_or_else(|| me.clone());
        match self.pl.remote.clone() {
            Some(speaker) if speaker == to => {}
            Some(speaker) if to == me && !self.devs.peers.iter().any(|p| p.dev == speaker && p.online()) => {
                self.pl.resume_here(ctx);
                self.mirror_ends();
            }
            Some(speaker) => {
                sync::send_msg(Msg::Pull { to: speaker, from: to.clone() });
                self.devs.moving = Some(Moving { dev: to, at: Instant::now(), ms: sync::epoch_ms() });
            }
            None if to != me => {
                let mut now = self.snapshot(true);
                now.heard = self.pl.song().and_then(|s| self.history.heard(s));
                sync::send_msg(Msg::Transfer { to: to.clone(), now });
                self.devs.moving = Some(Moving { dev: to, at: Instant::now(), ms: sync::epoch_ms() });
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
                sync::send_msg(Msg::Cmd { to: dev.into(), op: "resync".into(), arg: 0., id: 0 });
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

    fn upsert(&mut self, dev: &str, who: Option<Who>) -> &mut Peer {
        let i = match self.devs.peers.iter().position(|p| p.dev == dev) {
            Some(i) => i,
            None => {
                self.devs.peers.push(Peer { dev: dev.into(), who: Who { playback: true, ..Default::default() }, now: None, seen: Instant::now().checked_sub(ONLINE).unwrap_or_else(Instant::now) });
                self.devs.peers.len() - 1
            }
        };
        let p = &mut self.devs.peers[i];
        if !p.online() {
            (self.devs.announce, self.devs.full) = (true, true);
        }
        p.seen = Instant::now();
        if let Some(w) = who {
            p.who = w;
        }
        p
    }

    fn on_now(&mut self, ctx: &Context, dev: &str, now: Now) {
        let moved = self.devs.moving.as_ref().is_some_and(|m| m.dev == dev && now.at_ms + 1000 >= m.ms);
        let take = if self.pl.remote.as_deref() == Some(dev) || moved {
            true
        } else if now.playing {
            self.pl.remote.is_some() || !self.pl.playing || yields(&sync::device(), self.devs.started_ms, dev, now.at_ms)
        } else {
            false
        };
        if take {
            if self.mirror_to(ctx, dev, &now) && moved {
                self.devs.moving = None;
            }
        }
    }

    /// A command from another device, applied as if it were done here. `id` is told back in the next `Now`.
    fn on_cmd(&mut self, ctx: &Context, op: &str, arg: f64, id: u64) {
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
            "jump" => self.pl.play_index(ctx, arg as usize),
            "shuffle" => self.pl.toggle_shuffle(),
            "repeat" => self.pl.toggle_repeat(),
            "endless" => self.pl.toggle_endless(),
            _ => {}
        }
    }

    fn on_transfer(&mut self, ctx: &Context, now: Now) {
        if self.pl.remote.is_some() {
            self.pl.leave_remote();
            self.mirror_ends();
        }
        self.devs.moving = None;
        let at = extrapolate(now.pos_ms as f32 / 1000., now.at_ms, sync::epoch_ms(), now.playing);
        self.pl.play_from(ctx, &now.queue, now.cur_index, at, !now.playing);
        if let (Some(s), Some(h)) = (self.pl.song(), now.heard) {
            self.history.resume(s, h);
        }
        (self.pl.shuffle, self.pl.repeat, self.pl.endless) = (now.shuffle, now.repeat.min(2), now.endless);
        self.devs.started_ms = sync::epoch_ms();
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
            sync::set_live(false);
            return;
        }
        let ids = self.sources.enabled_ids();
        sync::set_sources(ids);
        for m in msgs {
            match m {
                Msg::Ping { dev, who } => {
                    self.upsert(&dev, Some(who));
                }
                Msg::Bye { dev } => {
                    if let Some(p) = self.devs.peers.iter_mut().find(|p| p.dev == dev) {
                        p.seen = Instant::now().checked_sub(ONLINE).unwrap_or(p.seen);
                    }
                }
                Msg::Now { dev, now } => {
                    self.upsert(&dev, None).now = Some(now.clone());
                    self.on_now(ctx, &dev, now);
                }
                Msg::Cmd { op, arg, id, .. } => self.on_cmd(ctx, &op, arg, id),
                Msg::Transfer { now, .. } => self.on_transfer(ctx, now),
                Msg::Pull { from, .. } if self.pl.remote.is_none() && self.pl.song().is_some() => self.play_on(ctx, Some(from)),
                _ => {}
            }
        }
        if let Some(dev) = self.pl.remote.clone() {
            if !self.devs.peers.iter().any(|p| p.dev == dev && p.online()) {
                self.pl.leave_remote();
                self.mirror_ends();
            }
        }
        // A song started here (`Player::unmirror`) leaves mirror mode without either check above: hand the volume back too.
        if handed_back(self.pl.remote.as_deref(), self.devs.saved_volume).is_some() {
            self.mirror_ends();
        }
        if let Some(m) = &self.devs.moving {
            let back = m.dev == sync::device() && self.pl.remote.is_some();
            match (if back { PULL_WAIT } else { MOVE_WAIT }).checked_sub(m.at.elapsed()) {
                Some(left) => ctx.request_repaint_after(left),
                // The speaker went away without saying so. This device holds its queue, so it carries on from there.
                None if back => {
                    self.pl.resume_here(ctx);
                    self.mirror_ends();
                    self.devs.moving = None;
                    crate::toast::info("The other device didn’t answer, so it plays here");
                }
                None => {
                    let name = self.devs.peers.iter().find(|p| p.dev == m.dev).map_or_else(|| "the device".into(), |p| p.who.name.clone());
                    crate::toast::info(format!("Couldn’t reach {name}"));
                    self.devs.moving = None;
                }
            }
        }
        let mirror = self.pl.remote.is_some();
        let local = !mirror && self.pl.playing;
        if local && !self.devs.was_playing {
            self.devs.started_ms = sync::epoch_ms();
        }
        self.devs.was_playing = local;
        sync::set_live(mirror || local);
        if mirror {
            return self.mirror_volume(ctx);
        }
        if self.pl.song().is_none() {
            return;
        }
        let qkey = self.pl.queue_key();
        let mut h = DefaultHasher::new();
        (self.pl.playing, self.pl.seeks, (self.volume * 255.) as u8, self.pl.shuffle, self.pl.repeat, self.pl.endless, self.pl.shared_index(), qkey, self.devs.acked).hash(&mut h);
        let key = h.finish().max(1);
        let since = self.devs.sent_at.map(|t| t.elapsed());
        let beat = self.pl.playing && since.is_none_or(|s| s >= HEARTBEAT);
        if key == self.devs.key && !beat && !self.devs.announce {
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
            sync::send_msg(Msg::Cmd { to, op: "volume".into(), arg: self.volume as f64, id: 0 });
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
                let this = if crate::phone::is_phone() { "This phone" } else { "This computer" };
                if dev(ui, "pop-here", y, if crate::phone::is_phone() { icon!("phone") } else { icon!("desktop") }, this, &here, !mirroring, false, moving_here) && mirroring {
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
pub fn remote_bar(ui: &mut egui::Ui, t: &crate::theme::Theme, devs: &mut Devices, mirror: Option<(String, bool)>, full: Rect, k: f32) -> Rect {
    // The page and the player card already keep their own margin above it.
    let room = (BAR_H + BAR_GAP) * k;
    let rest = Rect::from_min_max(full.min, pos2(full.max.x, full.max.y - room));
    if mirror.is_some() {
        devs.bar_last = mirror;
    }
    let Some((name, pc)) = devs.bar_last.clone() else { return rest };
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
    icon(ui, if pc { icon!("desktop") } else { icon!("phone") }, pos2(r.min.x + 20., y), 14., t.on_ax);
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
        Now { track: Some(Track { id: "a".into(), title: "T".into(), artists: vec!["X".into(), "Y".into()], ..Default::default() }), queue: vec![Track { id: "a".into(), ..Default::default() }], cur_index: 4, playing: true, pos_ms: 12_500, at_ms: 99, volume: 0.5, shuffle: true, repeat: 2, endless: true, qkey: 7, ack: 3, heard: Some((31., true)) }
    }

    #[test]
    fn frames_round_trip() {
        let msgs = [
            Msg::Now { dev: "d".into(), now: now() },
            Msg::Cmd { to: "d".into(), op: "seek".into(), arg: 31.5, id: 9 },
            Msg::Transfer { to: "d".into(), now: now() },
            Msg::Pull { to: "d".into(), from: "e".into() },
            Msg::Ping { dev: "d".into(), who: Who { name: "A".into(), kind: "pc".into(), playback: true, sources: vec!["yt".into()] } },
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
        // The other's last heartbeat is older than this device's start: it keeps playing.
        assert!(!yields("a", 5_000, "b", 1_000));
        // A race: exactly one of the two gives way.
        assert_ne!(yields("a", 1_000, "b", 1_200), yields("b", 1_200, "a", 1_000));
    }
}

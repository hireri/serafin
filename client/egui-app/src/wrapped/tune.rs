//! Your own songs, on the pages about them: one at a time, from a third of the way in, each faded over the one before.

use crate::audio::{Engine, StreamInfo, TAP};
use crate::data::Track;
use eframe::egui::Context;
use std::sync::mpsc::{channel, Receiver};

/// Seconds a page has to stay before its song starts, so leafing through doesn't start ten.
const STAY: f64 = 0.7;
/// Time constant of a fade.
const FADE: f32 = 0.9;
/// Next to the theme's own level.
const LEVEL: f32 = 0.56;

struct Deck {
    engine: Engine,
    id: String,
    gain: f32,
    start: f32,
}

pub(super) struct Tune {
    ctx: Context,
    device: String,
    volume: f32,
    want: Option<(Track, f64)>,
    /// A song on its way: its id, where to start, and its stream once found.
    coming: Option<(String, f32, Receiver<Option<StreamInfo>>)>,
    /// The ones that could not be had; the theme plays there.
    failed: Vec<String>,
    decks: Vec<Deck>,
    muted: f32,
    mute: bool,
    last: f64,
}

impl Tune {
    pub(super) fn new(ctx: &Context, device: &str, volume: f32) -> Tune {
        Tune { ctx: ctx.clone(), device: device.into(), volume, want: None, coming: None, failed: vec![], decks: vec![], muted: 1., mute: false, last: 0. }
    }

    pub(super) fn want(&mut self, t: Option<Track>, now: f64) {
        if t.as_ref().map(|t| &t.id) != self.want.as_ref().map(|w| &w.0.id) {
            self.want = t.map(|t| (t, now));
            self.coming = None;
        }
    }

    /// Whether a song is playing for this page, so that the theme makes room.
    pub(super) fn on(&self) -> bool {
        self.want.as_ref().is_some_and(|(t, _)| self.decks.last().is_some_and(|d| d.id == t.id && d.engine.is_playing()))
    }

    pub(super) fn set_volume(&mut self, v: f32) {
        self.volume = v;
    }

    pub(super) fn mute(&mut self, on: bool) {
        self.mute = on;
    }

    pub(super) fn stop(&mut self) {
        self.want = None;
        self.coming = None;
    }

    /// Looks for the song, starts it and moves the fades on. True when what the theme should do has changed.
    pub(super) fn tick(&mut self, now: f64) -> bool {
        let (was, dt) = (self.on(), (now - self.last).clamp(0., 0.1) as f32);
        self.last = now;
        if let Some((t, since)) = self.want.clone() {
            let have = self.decks.last().is_some_and(|d| d.id == t.id);
            if !have && self.coming.is_none() && !self.failed.contains(&t.id) && now - since > STAY * 0.3 {
                let ((tx, rx), ctx) = (channel(), self.ctx.clone());
                self.coming = Some((t.id.clone(), t.duration_sec.unwrap_or(0) as f32 / 3., rx));
                std::thread::spawn(move || {
                    let vid = if matches!(t.source.as_str(), "youtube" | "yt") { t.id.clone() } else { String::new() };
                    let s = crate::player::stream(&vid, &t, None).map_err(|e| eprintln!("wrapped: “{}”: {e}", t.title)).ok();
                    let _ = tx.send(s.map(|s| s.1));
                    ctx.request_repaint();
                });
            }
            let ready = self.coming.as_ref().filter(|_| now - since > STAY).map(|c| c.2.try_recv());
            match ready {
                Some(Ok(Some(info))) => {
                    let (id, start, _) = self.coming.take().unwrap_or_else(|| unreachable!());
                    let ctx = self.ctx.clone();
                    let engine = Engine::on(move || ctx.request_repaint(), &self.device);
                    engine.set_volume(0.);
                    engine.load(info, start);
                    engine.play();
                    self.decks.push(Deck { engine, id, gain: 0., start });
                }
                Some(Ok(None)) | Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                    self.failed.extend(self.coming.take().map(|c| c.0));
                }
                _ => {}
            }
        }
        self.muted += (!self.mute as u8 as f32 - self.muted) * (1. - (-dt / 0.08).exp());
        let want = self.want.as_ref().map(|w| w.0.id.clone());
        let n = self.decks.len();
        for (i, d) in self.decks.iter_mut().enumerate() {
            let on = i + 1 == n && want.as_ref() == Some(&d.id);
            // Waits for the first sound, or a slow start would eat the fade.
            if !on || d.engine.primed() {
                d.gain += (on as u8 as f32 - d.gain) * (1. - (-dt / FADE).exp());
            }
            // The engine cubes what it is given.
            d.engine.set_volume((d.gain * self.muted * LEVEL).cbrt() * self.volume);
            for e in d.engine.poll_events() {
                if matches!(e, crate::audio::Event::Ended) {
                    d.engine.seek(d.start);
                    d.engine.play();
                }
            }
        }
        self.decks.retain(|d| d.gain > 0.01 || want.as_ref() == Some(&d.id));
        was != self.on()
    }

    /// What the song playing has just sounded like, for the shapes.
    pub(super) fn heard(&self) -> Option<Vec<f32>> {
        let d = self.decks.last().filter(|d| self.on() && self.muted > 0.5 && d.gain > 0.05)?;
        let mut out = [0.; TAP];
        d.engine.tap(&mut out).then(|| out.to_vec())
    }
}

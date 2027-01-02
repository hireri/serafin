//! Test-only remote control: one command per stdin line, answers on stdout. Built with `--features testctl`.

use crate::app::App;
use crate::data::Track;
use eframe::egui::Context;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Mutex;

/// Stands in for the system's back gesture.
pub static PEEK: Mutex<Option<f32>> = Mutex::new(None);
/// Where `film` puts its frames, how many it has, and how many it wants.
static FILM: Mutex<(String, u32, u32)> = Mutex::new((String::new(), 0, 0));
static EVENTS: Mutex<std::collections::VecDeque<eframe::egui::Event>> = Mutex::new(std::collections::VecDeque::new());

/// Slow motion: how much slower, the real time of the last frame, and the time shown then.
static SLOW: Mutex<(f64, f64, f64)> = Mutex::new((1., 0., 0.));

pub fn input(raw: &mut eframe::egui::RawInput) {
    if let Some(t) = raw.time {
        let mut s = SLOW.lock().unwrap();
        *s = (s.0, t, s.2 + (t - s.1) / s.0);
        raw.time = Some(s.2);
        raw.predicted_dt /= s.0 as f32;
    }
    raw.events.extend(EVENTS.lock().unwrap().pop_front());
}

static LINES: Mutex<Option<Receiver<String>>> = Mutex::new(None);

/// Milliseconds of work per frame since `perf` last asked, when that was, and what asked for the frames.
static PERF: Mutex<(Vec<f32>, Option<std::time::Instant>, std::collections::BTreeMap<String, u32>)> = Mutex::new((Vec::new(), None, std::collections::BTreeMap::new()));

pub fn frame(ctx: &Context, f: &eframe::Frame) {
    let mut p = PERF.lock().unwrap();
    p.0.extend(f.info().cpu_usage.map(|s| s * 1000.));
    for c in ctx.repaint_causes() {
        *p.2.entry(format!("{}:{}", c.file.rsplit("/src/").next().unwrap_or(c.file), c.line)).or_default() += 1;
    }
}

fn perf() -> String {
    let mut p = PERF.lock().unwrap();
    let mut ms = std::mem::take(&mut p.0);
    let secs = p.1.replace(std::time::Instant::now()).map_or(f32::NAN, |t| t.elapsed().as_secs_f32());
    let mut why: Vec<_> = std::mem::take(&mut p.2).into_iter().collect();
    why.sort_by_key(|w| std::cmp::Reverse(w.1));
    why.truncate(6);
    ms.sort_by(f32::total_cmp);
    let at = |q: f32| ms.get((ms.len() as f32 * q) as usize).copied().unwrap_or(0.);
    format!("PERF {:.0} fps, ms per frame: median {:.1} p95 {:.1} max {:.1}; {why:?}", ms.len() as f32 / secs, at(0.5), at(0.95), ms.last().unwrap_or(&0.))
}

pub fn poll(app: &mut App, ctx: &Context) {
    let mut slot = LINES.lock().unwrap();
    let rx = slot.get_or_insert_with(|| {
        let (tx, rx) = channel();
        std::thread::spawn(move || std::io::stdin().lines().map_while(Result::ok).for_each(|l| drop(tx.send(l))));
        rx
    });
    // Keeps frames coming while the window is hidden or idle.
    app.pl.test_loaded();
    ctx.request_repaint_after(std::time::Duration::from_millis(50));
    let mut film = FILM.lock().unwrap();
    if film.1 < film.2 {
        film.1 += 1;
        let path = format!("{}/{:03}-{}.rgba", film.0, film.1, "raw");
        ctx.request_repaint();
        ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Screenshot(eframe::egui::ScreenshotCallback::new(move |img| {
            let px: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
            let _ = std::fs::write(&path, px);
        })));
    }
    drop(film);
    while let Ok(line) = rx.try_recv() {
        let mut w = line.split_whitespace();
        let out = match (w.next(), w.next()) {
            (Some("create"), _) => {
                app.party.create(ctx, "host", "");
                "ok".into()
            }
            (Some("join"), Some(code)) => {
                app.party.join(ctx, code, "guest", "");
                "ok".into()
            }
            (Some("approve"), _) => {
                let reqs: Vec<String> = app.party.room.as_ref().map(|r| r.requests.iter().map(|q| q.0.clone()).collect()).unwrap_or_default();
                reqs.iter().for_each(|u| app.party.answer_join(u, true));
                format!("approved {}", reqs.len())
            }
            (Some("play"), Some(ids)) => {
                let tracks: Vec<Track> = ids.split(',').map(|id| Track { id: id.into(), title: id.into(), artists: vec!["t".into()], source: "youtube".into(), duration_sec: Some(200), ..Default::default() }).collect();
                let start = w.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                app.pl.play_tracks(ctx, &tracks, start, false, None);
                "ok".into()
            }
            // A song with this picture, played from a playlist.
            (Some("cover"), Some(url)) => {
                let track = Track { id: url.into(), title: "Paper Lanterns".into(), artists: vec!["Test Artist".into()], source: "youtube".into(), duration_sec: Some(200), thumbnail: Some(url.into()), ..Default::default() };
                app.pl.play_tracks(ctx, &[track], 0, false, Some(crate::data::Origin::new("playlists", "x", "Offline listening")));
                "ok".into()
            }
            (Some("next"), _) => {
                app.pl.next(ctx);
                "ok".into()
            }
            (Some("prev"), _) => {
                app.pl.prev(ctx);
                "ok".into()
            }
            (Some("jump"), Some(n)) => {
                app.pl.play_upcoming(ctx, n.parse().unwrap_or(1));
                "ok".into()
            }
            (Some("hist"), Some(n)) => {
                app.pl.play_played(ctx, n.parse().unwrap_or(0));
                "ok".into()
            }
            (Some("roundtrip"), _) => {
                app.pl.test_roundtrip();
                "ok".into()
            }
            (Some("add"), Some(ids)) => {
                let tracks: Vec<Track> = ids.split(',').map(|id| Track { id: id.into(), title: id.into(), artists: vec!["t".into()], source: "youtube".into(), duration_sec: Some(200), ..Default::default() }).collect();
                app.pl.enqueue(ctx, &tracks, false);
                "ok".into()
            }
            (Some("skip"), Some(n)) => {
                for _ in 0..n.parse().unwrap_or(1) {
                    app.pl.test_loaded();
                    app.pl.next(ctx);
                }
                "ok".into()
            }
            (Some("leave"), _) => {
                app.party.leave();
                "ok".into()
            }
            (Some("remove"), Some(i)) => {
                app.pl.remove_at(i.parse().unwrap_or(0));
                "ok".into()
            }
            (Some("view"), Some(v)) => {
                app.set_player(Some(if v == "queue" { crate::app::PlayerView::Queue } else { crate::app::PlayerView::Art }));
                "ok".into()
            }
            (Some("tab"), Some(v)) => {
                app.pl.hist = v == "hist";
                "ok".into()
            }
            (Some("code"), _) => app.party.room.as_ref().map_or("none".into(), |r| r.code.clone()),
            // The party as this device sees it: holder|via, host, members, connected, requests.
            (Some("party"), _) => app.party.room.as_ref().map_or_else(|| "none".into(), |r| {
                let how = if app.party.holds() { "holds".into() } else { format!("via={}", app.party.via.as_deref().unwrap_or("-")) };
                format!("{how} host={} n={} on={} req={} lost={} turn={}", r.is_host(), r.members.len(), r.members.iter().filter(|m| m.connected).count(), r.requests.len(), app.party.reconnecting, app.party.turn)
            }),
            (Some("dump"), _) => app.pl.dump(),
            // Hands playback to a linked device, or back `here`.
            (Some("on"), Some(dev)) => {
                app.play_on(ctx, (dev != "here").then(|| dev.to_string()));
                "ok".into()
            }
            (Some("resume"), _) => {
                if !app.pl.playing {
                    app.pl.toggle(ctx);
                }
                "ok".into()
            }
            // The song just loaded and is heard.
            (Some("sound"), _) => {
                app.pl.test_sound();
                "ok".into()
            }
            (Some("pstate"), _) => format!("playing={} loading={} remote={} song={}", app.pl.playing, app.pl.buffering(), app.pl.remote.as_deref().unwrap_or("-"), app.pl.song().map_or("-", |s| s.id())),
            (Some("remote"), _) => format!("{:?}", app.pl.remote),
            // One pointer event a frame: `mouse down|move|up x y`.
            (Some("mouse"), Some(what)) => {
                let mut n = || w.next().and_then(|s| s.parse().ok()).unwrap_or(0.);
                let pos = eframe::egui::pos2(n(), n());
                let mut q = EVENTS.lock().unwrap();
                q.push_back(eframe::egui::Event::PointerMoved(pos));
                if what != "move" {
                    q.push_back(eframe::egui::Event::PointerButton { pos, button: eframe::egui::PointerButton::Primary, pressed: what == "down", modifiers: Default::default() });
                }
                "ok".into()
            }
            // How far Android's back gesture has got, 0..1; `peek off` lets go of it.
            (Some("peek"), k) => {
                *PEEK.lock().unwrap() = k.and_then(|k| k.parse().ok());
                "ok".into()
            }
            // A finger: `touch down|move|up x y`, so that holding works as on a phone.
            (Some("touch"), Some(what)) => {
                use eframe::egui::{Event, PointerButton, TouchDeviceId, TouchId, TouchPhase};
                let mut n = || w.next().and_then(|s| s.parse().ok()).unwrap_or(0.);
                let pos = eframe::egui::pos2(n(), n());
                let phase = match what { "down" => TouchPhase::Start, "up" => TouchPhase::End, _ => TouchPhase::Move };
                let mut q = EVENTS.lock().unwrap();
                q.push_back(Event::Touch { device_id: TouchDeviceId(1), id: TouchId(1), phase, pos, force: None });
                q.push_back(Event::PointerMoved(pos));
                if what != "move" {
                    q.push_back(Event::PointerButton { pos, button: PointerButton::Primary, pressed: what == "down", modifiers: Default::default() });
                }
                "ok".into()
            }
            (Some("type"), Some(first)) => {
                let text = std::iter::once(first).chain(w.by_ref()).collect::<Vec<_>>().join(" ");
                EVENTS.lock().unwrap().push_back(eframe::egui::Event::Text(text));
                "ok".into()
            }
            // Points down the page when negative, at the last mouse position.
            (Some("scroll"), Some(d)) => {
                let delta = eframe::egui::vec2(0., d.parse().unwrap_or(0.));
                EVENTS.lock().unwrap().push_back(eframe::egui::Event::MouseWheel { unit: eframe::egui::MouseWheelUnit::Point, delta, phase: eframe::egui::TouchPhase::Move, source: eframe::egui::MouseWheelSource::Wheel, modifiers: Default::default() });
                "ok".into()
            }
            (Some("link"), Some(url)) => {
                app.volume = 0.;
                app.push_volume();
                crate::openlink::set_pending(url, true);
                "ok".into()
            }
            (Some("cinema"), _) => {
                app.setup = None;
                app.set_cinema(ctx, true);
                "ok".into()
            }
            (Some("where"), _) => format!("on={} pos={:.1} dur={:.1} lyrics={:.0} queue={:.1}", app.phone.cinema.on, app.pl.pos, app.pl.dur(), app.im.lyrics_at(), app.im.queue_at_row()),
            // Opens settings on a page, by its title's start.
            (Some("settings"), Some(name)) => match crate::settings::Tab::ALL.into_iter().find(|t| t.title().to_lowercase().starts_with(name)) {
                Some(t) => {
                    app.setup = None;
                    app.open_settings(ctx, t);
                    "ok".into()
                }
                None => "no such page".into(),
            },
            (Some("find"), Some(q)) => {
                app.settings_q = q.into();
                "ok".into()
            }
            (Some("key"), Some(k)) => {
                let key = if k == "undo" || k == "redo" { eframe::egui::Key::Z } else if k == "enter" { eframe::egui::Key::Enter } else if k == "prof" { eframe::egui::Key::D } else if k == "back" { eframe::egui::Key::BrowserBack } else { eframe::egui::Key::Escape };
                EVENTS.lock().unwrap().push_back(eframe::egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: if k == "undo" { eframe::egui::Modifiers::COMMAND } else if k == "prof" || k == "redo" { eframe::egui::Modifiers::COMMAND | eframe::egui::Modifiers::SHIFT } else { Default::default() } });
                "ok".into()
            }
            (Some("mode"), Some(m)) => {
                app.opts.mode = m.parse().unwrap_or(0);
                "ok".into()
            }
            (Some("themefile"), Some(v)) => {
                app.opts.theme_file = v == "on";
                app.reload_custom();
                "ok".into()
            }
            (Some("perf"), _) => perf(),
            (Some("glass"), Some(v)) => {
                app.opts.liquid_glass = v == "on";
                crate::glass::set_liquid(v == "on");
                "ok".into()
            }
            // Closes to the tray as on Wayland, where the window is destroyed, and shows it again a second later.
            (Some("tray"), _) => {
                crate::tray::destroy(ctx);
                std::thread::spawn(|| {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    crate::tray::show();
                });
                "ok".into()
            }
            // Linking: `code`-like secret of the group, joining one, who is known, and unlinking the first one named so.
            (Some("pin"), Some(id)) => {
                app.pin_flipped.push(id.into());
                "ok".into()
            }
            // Changes shared settings as another device would: `share {"lyrics_off":["KuGou"]}`.
            (Some("share"), Some(json)) => {
                let set: Vec<_> = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(json).unwrap_or_default().into_iter().collect();
                app.apply_engine_settings(ctx, &set);
                "ok".into()
            }
            (Some("shares"), _) => format!("pins={:?} engine={:?}", app.pin_flipped, app.engine_settings(ctx).map(|d| d.shared())),
            (Some("newcode"), _) => crate::sync::new_code(),
            (Some("pair"), Some(c)) => format!("{:?}", crate::sync::pair(c)),
            (Some("group"), _) => format!("secret={} known={:?}", crate::sync::code().unwrap_or("-".into()), crate::sync::known().iter().map(|k| (k.name.clone(), k.follows())).collect::<Vec<_>>()),
            (Some("name"), Some(n)) => {
                crate::sync::set_device_name(n);
                "ok".into()
            }
            (Some("unlink"), Some(n)) => {
                let k = crate::sync::known().into_iter().find(|k| k.name == n);
                k.iter().for_each(|k| crate::sync::remove(&k.dev));
                format!("{}", k.is_some())
            }
            // How many frames were drawn so far, for telling whether anything keeps it busy.
            (Some("frames"), _) => format!("frames={} t={:.2}", ctx.cumulative_frame_nr(), ctx.input(|i| i.time)),
            (Some("slow"), Some(n)) => {
                SLOW.lock().unwrap().0 = n.parse::<f64>().unwrap_or(1.).max(1.);
                "ok".into()
            }
            (Some("palette"), _) => {
                app.setup = None;
                app.open_palette(ctx, crate::palette::Mode::Command);
                "ok".into()
            }
            // `wrapped open` from the banner's place, `wrapped 5` to that page at once, `wrapped close`.
            (Some("wrapped"), Some(what)) => app.wrapped_test(ctx, what),
            // `film dir n`: every one of the next n frames, to catch what shows for one only.
            (Some("film"), Some(dir)) => {
                *FILM.lock().unwrap() = (dir.to_string(), 0, w.next().and_then(|n| n.parse().ok()).unwrap_or(30));
                "ok".into()
            }
            (Some("png"), Some(path)) => {
                let path = path.to_string();
                ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Screenshot(eframe::egui::ScreenshotCallback::new(move |img| {
                    let [w, h] = img.size;
                    let px: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                    let _ = image::save_buffer(&path, &px, w as u32, h as u32, image::ColorType::Rgba8);
                })));
                "ok".into()
            }
            _ => "unknown".into(),
        };
        println!("@@ {out}");
    }
}

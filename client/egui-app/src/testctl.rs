//! Test-only remote control: one command per stdin line, answers on stdout. Built with `--features testctl`.

use crate::app::App;
use crate::data::Track;
use eframe::egui::Context;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Mutex;

static LINES: Mutex<Option<Receiver<String>>> = Mutex::new(None);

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
                app.pl.play_tracks(ctx, &tracks, start, false);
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
            (Some("dump"), _) => app.pl.dump(),
            (Some("remote"), _) => format!("{:?}", app.pl.remote),
            _ => "unknown".into(),
        };
        println!("@@ {out}");
    }
}

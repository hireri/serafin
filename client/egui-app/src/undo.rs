//! What Ctrl+Z takes back and Ctrl+Shift+Z or Ctrl+Y does again: one history for playlists, the queue, likes and the library.
//! A step is noted where its change is made (from any thread) and run on the app's own.

use crate::app::App;
use eframe::egui::Context;
use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Runs a step backwards (`false`) or again (`true`); false when it can't any more.
type Run = Arc<dyn Fn(&mut App, &Context, bool) -> bool + Send + Sync>;

#[derive(Clone)]
struct Step {
    n: u64,
    what: String,
    run: Run,
}

const KEEP: usize = 100;
static SEQ: AtomicU64 = AtomicU64::new(1);
static DONE: Mutex<Vec<Step>> = Mutex::new(Vec::new());
static UNDONE: Mutex<Vec<Step>> = Mutex::new(Vec::new());
/// Steps whose message had its Undo pressed.
static PRESSED: Mutex<Vec<u64>> = Mutex::new(Vec::new());

thread_local! {
    static RUNNING: Cell<bool> = const { Cell::new(false) };
}

/// Whether a step is being run right now, whose changes are not new ones. Ask before starting a thread that calls [`did`].
pub fn running() -> bool {
    RUNNING.with(|r| r.get())
}

/// Notes that `what` was done; returns its number for [`press`]. Nothing while a step is being run.
pub fn did(what: impl Into<String>, run: impl Fn(&mut App, &Context, bool) -> bool + Send + Sync + 'static) -> u64 {
    if running() {
        return 0;
    }
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    push(&DONE, Step { n, what: what.into(), run: Arc::new(run) });
    UNDONE.lock().unwrap().clear();
    n
}

fn push(to: &Mutex<Vec<Step>>, s: Step) {
    let mut v = to.lock().unwrap();
    v.push(s);
    if v.len() > KEEP {
        v.remove(0);
    }
}

/// The Undo in step `n`'s message was pressed.
pub fn press(n: u64) {
    PRESSED.lock().unwrap().push(n);
}

fn run(app: &mut App, ctx: &Context, s: &Step, again: bool) -> bool {
    RUNNING.with(|r| r.set(true));
    let ok = (s.run)(app, ctx, again);
    RUNNING.with(|r| r.set(false));
    ctx.request_repaint();
    ok
}

/// The last thing done is taken back, or with `again` the last thing taken back is done again.
pub fn step(app: &mut App, ctx: &Context, again: bool) {
    let (from, to) = if again { (&UNDONE, &DONE) } else { (&DONE, &UNDONE) };
    loop {
        let Some(s) = from.lock().unwrap().pop() else {
            return crate::toast::info(if again { "Nothing to redo" } else { "Nothing to undo" });
        };
        // One that can't be run any more, a queue since replaced for example, is passed over.
        if run(app, ctx, &s, again) {
            crate::toast::info(format!("{}: {}", if again { "Redone" } else { "Undone" }, s.what));
            return push(to, s);
        }
    }
}

/// Runs what messages had pressed; each frame.
pub fn tick(app: &mut App, ctx: &Context) {
    for n in std::mem::take(&mut *PRESSED.lock().unwrap()) {
        let s = {
            let mut v = DONE.lock().unwrap();
            v.iter().position(|s| s.n == n).map(|i| v.remove(i))
        };
        if let Some(s) = s {
            if run(app, ctx, &s, false) {
                push(&UNDONE, s);
            }
        }
    }
}

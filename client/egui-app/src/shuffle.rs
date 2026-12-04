//! "Shuffle your library": a worker deals batches from every included source in turn, so the queue is stocked as it plays
//! instead of the whole library being gathered first.

use crate::data::{self, Track};
use eframe::egui;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Songs per turn of one source.
const BATCH: usize = 20;
/// Empty draws in a row before a server-side source is given up on (a small library runs out of songs it hasn't dealt).
const MISSES: u8 = 3;

/// Songs held in memory: local files, or what gathering a streaming source's library has found so far.
#[derive(Default)]
struct Pool {
    songs: Mutex<Vec<Track>>,
    /// Still being filled, so an empty pool may get songs later.
    busy: AtomicBool,
    error: Mutex<Option<String>>,
}

enum Draw {
    /// Jellyfin, Navidrome: the server picks random songs from the whole collection.
    Server { source: String, misses: u8, error: Option<String> },
    Pool(Arc<Pool>),
}

enum Deal {
    Songs(Vec<Track>),
    /// Nothing yet, but there will be.
    Wait,
    Dry,
}

impl Draw {
    fn deal(&mut self, seen: &mut HashSet<String>, below: &mut impl FnMut(usize) -> usize) -> Deal {
        let mut fresh = |songs: Vec<Track>| -> Vec<Track> {
            songs.into_iter().filter(|t| !t.unavailable && !data::hidden(t.explicit, t.video) && seen.insert(t.id.clone())).collect()
        };
        match self {
            Draw::Server { source, misses, error } => {
                let got = match crate::backend::get::<Vec<Track>>(&format!("/source/{source}/random")) {
                    Ok(v) => fresh(v),
                    Err(e) => {
                        *error = Some(e);
                        vec![]
                    }
                };
                *misses = if got.is_empty() { *misses + 1 } else { 0 };
                match (got.is_empty(), *misses >= MISSES) {
                    (false, _) => Deal::Songs(got),
                    (true, true) => Deal::Dry,
                    (true, false) => Deal::Wait,
                }
            }
            Draw::Pool(pool) => {
                let mut songs = pool.songs.lock().unwrap();
                let mut got = vec![];
                while got.len() < BATCH && !songs.is_empty() {
                    let i = below(songs.len());
                    got.extend(fresh(vec![songs.swap_remove(i)]));
                }
                match (got.is_empty(), pool.busy.load(Ordering::Acquire)) {
                    (false, _) => Deal::Songs(got),
                    (true, true) => Deal::Wait,
                    (true, false) => Deal::Dry,
                }
            }
        }
    }

    fn error(&self) -> Option<String> {
        match self {
            Draw::Server { error, .. } => error.clone(),
            Draw::Pool(p) => p.error.lock().unwrap().clone(),
        }
    }
}

/// Starts dealing: `servers` give random songs themselves, `gathered` sources have their library collected in the
/// background, and `local` is every local file. Batches arrive one at a time on the receiver as the queue asks for
/// them; dropping it stops the worker. An `Err` comes last and only when nothing was dealt at all.
pub fn start(ctx: &egui::Context, servers: Vec<String>, gathered: Vec<String>, local: Option<Vec<Track>>) -> Receiver<Result<Vec<Track>, String>> {
    let (tx, rx) = sync_channel(1);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let stop = Arc::new(AtomicBool::new(false));
        let mut draws: Vec<Draw> = servers.into_iter().map(|source| Draw::Server { source, misses: 0, error: None }).collect();
        draws.extend(local.map(|songs| Draw::Pool(Arc::new(Pool { songs: Mutex::new(songs), ..Default::default() }))));
        for source in gathered {
            let pool = Arc::new(Pool { busy: AtomicBool::new(true), ..Default::default() });
            draws.push(Draw::Pool(pool.clone()));
            let stop = stop.clone();
            std::thread::spawn(move || {
                let emit = |batch: Vec<Track>| {
                    pool.songs.lock().unwrap().extend(batch);
                    !stop.load(Ordering::Relaxed)
                };
                if let Err(e) = data::gather_library(&source, emit) {
                    *pool.error.lock().unwrap() = Some(e);
                }
                pool.busy.store(false, Ordering::Release);
            });
        }
        deal_round_robin(&mut draws, &tx, || ctx.request_repaint());
        stop.store(true, Ordering::Relaxed);
    });
    rx
}

/// Hands out one batch per source in turn until every source is dry or the receiver is dropped. A source that has nothing
/// yet is skipped, not waited for, so the first song never waits on the slowest source.
fn deal_round_robin(draws: &mut [Draw], tx: &SyncSender<Result<Vec<Track>, String>>, wake: impl Fn()) {
    let (mut seen, mut below, mut dealt, mut turn) = (HashSet::new(), crate::player::rng(), false, 0);
    let mut live = vec![true; draws.len()];
    'deal: loop {
        let mut waiting = false;
        for _ in 0..draws.len() {
            let i = turn % draws.len();
            turn += 1;
            if !live[i] {
                continue;
            }
            match draws[i].deal(&mut seen, &mut below) {
                Deal::Songs(batch) => {
                    dealt = true;
                    if tx.send(Ok(batch)).is_err() {
                        return;
                    }
                    wake();
                    continue 'deal;
                }
                Deal::Wait => waiting = true,
                Deal::Dry => live[i] = false,
            }
        }
        if !waiting {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if !dealt {
        if let Some(e) = draws.iter().find_map(Draw::error) {
            let _ = tx.send(Err(e));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn songs(source: &str, n: usize) -> Vec<Track> {
        (0..n).map(|i| Track { id: format!("{source}{i}"), source: source.into(), ..Default::default() }).collect()
    }

    fn pool(source: &str, n: usize) -> Draw {
        Draw::Pool(Arc::new(Pool { songs: Mutex::new(songs(source, n)), ..Default::default() }))
    }

    fn run(mut draws: Vec<Draw>) -> Vec<Vec<Track>> {
        let (tx, rx) = sync_channel(1);
        let h = std::thread::spawn(move || deal_round_robin(&mut draws, &tx, || {}));
        let out: Vec<_> = rx.iter().map(Result::unwrap).collect();
        h.join().unwrap();
        out
    }

    #[test]
    fn sources_take_turns_whatever_their_size() {
        let batches = run(vec![pool("big", 100), pool("small", 30)]);
        let from: Vec<_> = batches.iter().map(|b| b[0].source.as_str()).collect();
        // 100 songs = 5 batches, 30 = 2 (20 + 10): they alternate until the small one runs out.
        assert_eq!(from, ["big", "small", "big", "small", "big", "big", "big"]);
        assert!(batches.iter().all(|b| b.len() <= BATCH && b.iter().all(|t| t.source == b[0].source)));
    }

    #[test]
    fn every_song_is_dealt_once() {
        let mut all: Vec<_> = run(vec![pool("a", 45), pool("b", 7)]).into_iter().flatten().map(|t| t.id).collect();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), 52);
    }

    #[test]
    fn a_song_in_two_sources_is_dealt_once() {
        let n: usize = run(vec![pool("x", 10), pool("x", 10)]).iter().map(Vec::len).sum();
        assert_eq!(n, 10);
    }

    #[test]
    fn a_source_still_filling_is_skipped_then_waited_for() {
        let slow = Arc::new(Pool { busy: AtomicBool::new(true), ..Default::default() });
        let late = slow.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            late.songs.lock().unwrap().extend(songs("slow", 5));
            late.busy.store(false, Ordering::Release);
        });
        let from: Vec<_> = run(vec![Draw::Pool(slow), pool("fast", 20)]).iter().map(|b| b[0].source.clone()).collect();
        assert_eq!(from, ["fast", "slow"]);
    }

    #[test]
    fn nothing_to_deal_ends_quietly() {
        assert!(run(vec![]).is_empty());
        assert!(run(vec![pool("empty", 0)]).is_empty());
    }
}

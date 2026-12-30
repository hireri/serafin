//! Asks one provider for one song: cargo run -p serafin-engine --example lyrics -- LrcLib "Title" "Artist" 200 "Album" video
use serafin_engine::lyrics::*;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let q = Query { title: &a[1], artist: &a[2], duration_sec: a.get(3).and_then(|d| d.parse().ok()), album: a.get(4).map(String::as_str), video: a.get(5).map(String::as_str) };
    match fetch(&a[0], &q, &ureq::agent()) {
        Some(l) => println!("{} chars, {} lines, synced {}, word timed {}", l.len(), l.lines().count(), l.contains("[0"), l.contains('<')),
        None => println!("nothing"),
    }
}

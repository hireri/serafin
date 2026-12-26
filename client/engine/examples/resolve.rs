//! Resolves songs through `serafin-resolver` as the app does: `cargo run --example resolve -- <helpers dir> <videoId>…`
//! Set COOKIE_JSON to a `{"cookie":…,"visitorData":…,"dataSyncId":…}` object to sign in.
use serafin_engine::resolver::Resolver;

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = std::path::PathBuf::from(args.next().expect("helpers dir"));
    let resolver = Resolver::find(&dir.join("serafin")).expect("serafin-resolver not found");
    for id in args {
        let started = std::time::Instant::now();
        let request = serde_json::json!({ "videoId": id, "quality": "AUTO", "language": "en", "country": "US" });
        match resolver.resolve(request, &ureq::agent()) {
            Ok(s) => {
                let mut fetch = ureq::get(s["url"].as_str().unwrap_or_default()).set("Range", "bytes=0-65535");
                for (k, v) in s["headers"].as_object().into_iter().flatten() {
                    fetch = fetch.set(k, v.as_str().unwrap_or_default());
                }
                let got = fetch.call().map(|r| r.status().to_string()).unwrap_or_else(|e| e.to_string().chars().take(40).collect());
                println!("{id}: {} {} fetch {got} in {:?}", s["client"], s["mimeType"], started.elapsed());
            }
            Err(e) => println!("{id}: {e}"),
        }
    }
}

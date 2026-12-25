//! The engine behind HTTP on a data folder of its choice, for comparing it with the Kotlin daemon:
//! serve <data folder> <serafin-login> [<daemon url> <daemon token>]. Prints its own url and token.
use serafin_engine::{Engine, Java};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let daemon = a.get(2).cloned().zip(a.get(3).cloned());
    let call = move |method: &str, path: &str, body: Option<&serde_json::Value>| {
        let (url, token) = daemon.as_ref().ok_or("no daemon")?;
        let r = ureq::request(method, &format!("{url}{path}")).set("X-Metrolist-Token", token).set("Content-Type", "application/json");
        let answer = match body {
            Some(b) => r.send_string(&b.to_string()),
            None => r.call(),
        };
        match answer {
            Ok(r) => r.into_json().map_err(|e| e.to_string()),
            Err(_) => Err("the daemon refused".to_string()),
        }
    };
    let e = Engine::new(a[0].clone().into(), a[1].clone().into(), Java { call: Box::new(call), running: Box::new(|| false), has_browser: false });
    let at = e.address().unwrap();
    println!("{} {}", at.url, at.token);
    // Each line `id<tab>title<tab>artist<tab>seconds<tab>album` is answered with everyone's lyrics.
    for line in std::io::stdin().lines().map_while(Result::ok) {
        let f: Vec<&str> = line.split('\t').collect();
        let song = serafin_engine::routes::Song { id: f[0].into(), title: f[1].into(), artist: f[2].into(), seconds: f[3].parse().ok(), album: f[4].into(), ..Default::default() };
        let mut all = vec![];
        let r = e.lyrics(&song, |i, provider, text| {
            all.push(serde_json::json!({ "index": i, "provider": provider, "lyrics": text }));
            true
        });
        println!("{}", serde_json::json!({ "all": all, "error": r.err() }));
    }
    loop {
        std::thread::park();
    }
}

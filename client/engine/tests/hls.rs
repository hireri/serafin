use serafin_engine::hls::Hls;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A CDN serving `route`; a `None` body is a 404. `route` may block, which holds that one request.
fn server(route: impl Fn(&str) -> Option<Vec<u8>> + Send + Sync + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let route = Arc::new(route);
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let route = route.clone();
            std::thread::spawn(move || {
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok);
                let path = lines.next().unwrap_or_default().split(' ').nth(1).unwrap_or_default().to_string();
                for _ in lines.take_while(|l| !l.is_empty()) {}
                let (status, body) = route(&path).map_or((404, vec![]), |b| (200, b));
                let _ = write!(stream, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(&body);
            });
        }
    });
    url
}

fn part(n: u8) -> Vec<u8> {
    (0..300u32).map(|b| (u32::from(n) * 7 + b) as u8).collect()
}

/// Ten segments behind an init segment, linked every way a playlist can; segment 9 waits for the gate.
fn cdn(broken: bool) -> (String, Sender<()>, Vec<u8>) {
    let (open, gate) = channel::<()>();
    let gate = Mutex::new(gate);
    let host: Arc<Mutex<String>> = Default::default();
    let own = host.clone();
    let url = server(move |path| {
        let host = own.lock().unwrap().clone();
        let bare = host.strip_prefix("http:").unwrap().to_string();
        match path {
            "/a/b/pl.m3u8?sig=a/b" => {
                let links = ["s0".into(), "./s1".into(), "../s2".into(), "/s3".into(), format!("{host}/s4"), format!("{bare}/s5"), "s6".into(), "s7".into(), "s8".into(), "s9".into()];
                let list: String = links.iter().map(|l: &String| format!("#EXTINF:1,\n{l}\n")).collect();
                Some(format!("#EXTM3U\n#EXT-X-KEY:METHOD=NONE\n#EXT-X-MAP:URI=\"init\"\n{list}#EXT-X-ENDLIST\n").into_bytes())
            }
            "/a/b/init" => Some(vec![1; 50]),
            "/a/b/s0" | "/a/b/s1" | "/a/s2" | "/s3" | "/s4" | "/s5" | "/a/b/s6" | "/a/b/s7" | "/a/b/s8" => Some(part(path.as_bytes()[path.len() - 1] - b'0')),
            "/a/b/s9" => {
                let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(10));
                (!broken).then(|| part(9))
            }
            _ => None,
        }
    });
    *host.lock().unwrap() = url.clone();
    let whole = std::iter::once(vec![1; 50]).chain((0..10).map(part)).collect::<Vec<_>>().concat();
    (format!("{url}/a/b/pl.m3u8?sig=a/b"), open, whole)
}

fn hls(name: &str) -> (Hls, PathBuf) {
    let dir = std::env::temp_dir().join(format!("serafin-hls-test-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("leftover"), "x").unwrap();
    (Hls::new(dir.clone()), dir)
}

/// Status, headers and body of one response.
fn get(hls: &Hls, key: &str, range: Option<&str>) -> (u16, String, Vec<u8>) {
    let mut out = Vec::new();
    let _ = hls.serve(key, range, &mut out);
    let end = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8(out[..end + 2].to_vec()).unwrap();
    (head[9..12].parse().unwrap(), head, out[end + 4..].to_vec())
}

#[test]
fn ranges_before_and_after_the_download_completes() {
    let (url, open, whole) = cdn(false);
    let (hls, dir) = hls("ranges");
    assert!(!dir.join("leftover").exists());
    let key = hls.add(&url, ureq::agent());
    let n = whole.len();

    let (status, head, body) = get(&hls, &key, Some("bytes=10-99"));
    assert_eq!((status, body.as_slice()), (206, &whole[10..100]));
    assert!(head.contains("Content-Range: bytes 10-99/*\r\n") && head.contains("Content-Length: 90\r\n"), "{head}");
    assert!(head.contains("Content-Type: audio/mp4\r\n") && head.contains("Accept-Ranges: bytes\r\n") && head.contains("Connection: close\r\n"));

    let waiting = std::thread::scope(|s| {
        let all = s.spawn(|| get(&hls, &key, None));
        let tail = s.spawn(|| get(&hls, &key, Some("bytes=-100")));
        let from = s.spawn(|| get(&hls, &key, Some("bytes=2000-")));
        std::thread::sleep(Duration::from_millis(300));
        open.send(()).unwrap();
        (all.join().unwrap(), tail.join().unwrap(), from.join().unwrap())
    });
    let (all, tail, from) = waiting;
    assert_eq!((all.0, &all.2), (200, &whole));
    assert!(!all.1.contains("Content-Length"), "{}", all.1);
    assert_eq!((tail.0, tail.2.as_slice()), (206, &whole[n - 100..]));
    assert!(tail.1.contains(&format!("Content-Range: bytes {}-{}/{n}\r\n", n - 100, n - 1)));
    assert_eq!((from.0, from.2.as_slice()), (206, &whole[2000..]));

    let (status, head, body) = get(&hls, &key, None);
    assert_eq!((status, &body), (200, &whole));
    assert!(head.contains(&format!("Content-Length: {n}\r\n")));
    let (status, head, body) = get(&hls, &key, Some("bytes=3000-999999"));
    assert_eq!((status, body.as_slice()), (206, &whole[3000..]));
    assert!(head.contains(&format!("Content-Range: bytes 3000-{}/{n}\r\n", n - 1)));
    for range in [format!("bytes={n}-{}", n + 9), format!("bytes={n}-"), "bytes=9-2".into(), "bytes=-0".into()] {
        let (status, head, body) = get(&hls, &key, Some(&range));
        assert_eq!((status, body.len()), (416, 0), "{range}");
        assert!(head.contains(&format!("Content-Range: bytes */{n}\r\n")), "{head}");
    }
    assert_eq!(get(&hls, "nope", None).0, 404);
}

#[test]
fn a_range_ending_at_the_end_is_told_the_length() {
    let (url, open, whole) = cdn(false);
    let (hls, _) = hls("boundary");
    let key = hls.add(&url, ureq::agent());
    let n = whole.len();
    let response = std::thread::scope(|s| {
        // Everything but the last segment is there; this asks for exactly up to the end of it.
        let last = s.spawn(|| get(&hls, &key, Some(&format!("bytes={}-{}", n - 600, n - 1))));
        open.send(()).unwrap();
        last.join().unwrap()
    });
    assert!(response.1.contains(&format!("/{n}\r\n")), "{}", response.1);
}

#[test]
fn segment_failure_mid_way() {
    let (url, open, whole) = cdn(true);
    let (hls, _) = hls("broken");
    let key = hls.add(&url, ureq::agent());
    assert_eq!(get(&hls, &key, Some("bytes=0-99")).0, 206);
    open.send(()).unwrap();
    for range in ["bytes=-10".to_string(), format!("bytes=0-{}", whole.len()), format!("bytes={}-", whole.len() - 1)] {
        let (status, _, body) = get(&hls, &key, Some(&range));
        assert_eq!((status, body.as_slice()), (502, &b"HLS fetch failed (404)"[..]), "{range}");
    }
    // What did arrive is still served, and a plain GET ends short.
    assert_eq!(get(&hls, &key, Some("bytes=0-99")).2, &whole[..100]);
    assert!(hls.serve(&key, None, &mut Vec::new()).is_err());
}

#[test]
fn refuses_encrypted_playlists_and_reports_a_missing_one() {
    let url = server(|p| (p == "/e.m3u8").then(|| b"#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\nseg.m4s\n".to_vec()));
    let (hls, _) = hls("encrypted");
    let (status, _, body) = get(&hls, &hls.add(&format!("{url}/e.m3u8"), ureq::agent()), None);
    assert_eq!((status, body.as_slice()), (502, &b"This track is encrypted and cannot be played"[..]));
    let (status, _, body) = get(&hls, &hls.add(&format!("{url}/gone.m3u8"), ureq::agent()), Some("bytes=0-1"));
    assert_eq!((status, body.as_slice()), (502, &b"HLS fetch failed (404)"[..]));
}

#[test]
fn keeps_eight_entries_and_deletes_the_oldest_file() {
    let url = server(|p| Some(if p == "/pl" { b"#EXTM3U\nseg\n".to_vec() } else { vec![7; 10] }));
    let (hls, dir) = hls("evict");
    let pl = format!("{url}/pl");
    let first = hls.add(&pl, ureq::agent());
    assert_eq!(get(&hls, &first, None).2, vec![7; 10]);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    let rest: Vec<String> = (0..8).map(|_| hls.add(&pl, ureq::agent())).collect();
    assert_eq!(get(&hls, &first, None).0, 404);
    assert_eq!(get(&hls, &rest[0], None).0, 200);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
}

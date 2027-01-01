//! The webview half of the helper (desktop only): YouTube and SoundCloud sign-in, SoundCloud likes and Last.fm avatars.

use super::{data_dir, post};
use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::WindowBuilder,
};
#[cfg(unix)]
use tao::platform::unix::WindowExtUnix;
#[cfg(unix)]
use wry::WebViewBuilderExtUnix;
use wry::{PageLoadEvent, WebContext, WebViewBuilder};

const YT_START: &str = "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fmusic.youtube.com%2F";
const SC_START: &str = "https://soundcloud.com/signin";
const YT_JS: &str = "JSON.stringify({v:(window.ytcfg&&ytcfg.get('VISITOR_DATA'))||null,d:(window.ytcfg&&ytcfg.get('DATASYNC_ID'))||null,l:(window.ytcfg&&ytcfg.get('LOGGED_IN'))||false})";

enum Ev {
    Tick,
    Loaded(String),
    YtScript(String),
    Reply(String),
    /// What the daemon said to the credentials.
    Posted(Result<(), String>),
    /// Spotify's page was approved, or its helper is done.
    Approved,
    Ended,
}

/// Tells the window manager this is a small dialog, not a tiled app window: a fixed size (what Wayland compositors key on) plus the dialog hint (X11 window managers).
fn dialog(window: &tao::window::Window) {
    #[cfg(unix)]
    gtk::prelude::GtkWindowExt::set_type_hint(window.gtk_window(), gtk::gdk::WindowTypeHint::Dialog);
    #[cfg(not(unix))]
    let _ = window;
}

/// Sends a SoundCloud mutation from a real page in the saved SoundCloud session: its bot protection (DataDome) answers plain HTTP clients with a captcha.
/// The window stays hidden unless DataDome asks for one; the captcha then shows in an iframe over the page (where DataDome's own script handles the
/// result) while the request is retried every few seconds. Exits 0 once SoundCloud accepts.
fn soundcloud_req(method: &str, path: &str) -> ! {
    let url = format!(
        "https://api-v2.soundcloud.com{path}?client_id={}",
        std::env::var("SC_CLIENT_ID").unwrap_or_default()
    );
    let method_js = serde_json::to_string(method).unwrap();
    let auth = serde_json::to_string(&format!("OAuth {}", std::env::var("SC_TOKEN").unwrap_or_default())).unwrap();
    let url_js = serde_json::to_string(&url).unwrap();
    let body = std::env::var("SC_BODY").ok().filter(|b| !b.is_empty());
    let (kind, data) = body.map_or_else(Default::default, |b| (",'Content-Type':'application/json'", format!(",body:{}", serde_json::to_string(&b).unwrap())));
    // DataDome's script, loaded with the page, hooks fetch and adds its own headers; the first attempt waits a moment for it.
    let send = move |delay: u32| format!(
        "(async()=>{{try{{await new Promise(r=>setTimeout(r,{delay}));const r=await fetch({url_js},{{method:{method_js},headers:{{Authorization:{auth}{kind}}},credentials:'include'{data}}});const t=await r.text();let i='';try{{i=JSON.parse(t).id||''}}catch(e){{}}window.ipc.postMessage(JSON.stringify({{s:r.status,b:t.slice(0,2000),i:String(i)}}))}}catch(e){{window.ipc.postMessage(JSON.stringify({{s:0,b:String(e)}}))}}}})()"
    );

    let event_loop = EventLoopBuilder::<Ev>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new().with_title("SoundCloud").with_visible(false).with_inner_size(tao::dpi::LogicalSize::new(480.0, 720.0)).with_resizable(false).build(&event_loop).unwrap();
    dialog(&window);
    let mut ctx = WebContext::new(Some(data_dir("soundcloud")));
    let (p, p2) = (proxy.clone(), proxy.clone());
    let builder = WebViewBuilder::new_with_web_context(&mut ctx)
        .with_url("https://soundcloud.com/")
        .with_ipc_handler(move |req| {
            let _ = p.send_event(Ev::Reply(req.body().clone()));
        })
        .with_on_page_load_handler(move |ev, url| {
            if matches!(ev, PageLoadEvent::Finished) {
                let _ = p2.send_event(Ev::Loaded(url));
            }
        });
    #[cfg(windows)]
    let webview = builder.build(&window);
    #[cfg(unix)]
    let webview = builder.build_gtk(window.default_vbox().unwrap());
    let webview = webview.unwrap();
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
        if proxy.send_event(Ev::Tick).is_err() {
            break;
        }
    });

    let (mut code, mut waited, mut captcha) = (1, 0u32, false);
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(Ev::Loaded(url)) if url.starts_with("https://soundcloud.com") => {
                waited = 0;
                let _ = webview.evaluate_script(&send(1500));
            }
            Event::UserEvent(Ev::Reply(body)) => {
                let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
                let (status, text) = (v["s"].as_u64().unwrap_or(0), v["b"].as_str().unwrap_or_default());
                let challenge = serde_json::from_str::<serde_json::Value>(text).ok().and_then(|j| j["url"].as_str().filter(|u| u.contains("captcha-delivery.com")).map(str::to_string));
                match (status, challenge) {
                    (200..=299, _) => { code = 0; if let Some(i) = v["i"].as_str().filter(|i| !i.is_empty()) { println!("id {i}") } *flow = ControlFlow::Exit }
                    (403, Some(u)) if !captcha => {
                        captcha = true;
                        waited = 0;
                        window.set_visible(true);
                        let frame = format!(
                            "(()=>{{const f=document.createElement('iframe');f.src={};f.allow='accelerometer; gyroscope; magnetometer; clipboard-write';f.style.cssText='position:fixed;inset:0;width:100%;height:100%;border:0;background:#fff;z-index:2147483647';document.body.appendChild(f)}})()",
                            serde_json::to_string(&u).unwrap()
                        );
                        let _ = webview.evaluate_script(&frame);
                    }
                    (403, Some(_)) => {} // still unsolved: the retry below asks again
                    _ => { println!("HTTP {status} {text}"); *flow = ControlFlow::Exit }
                }
            }
            Event::UserEvent(Ev::Tick) => {
                waited += 1;
                // Every retry while the captcha is open is another flagged request; DataDome escalates to an IP block.
                if captcha && waited % 15 == 0 {
                    let _ = webview.evaluate_script(&send(0));
                }
                if waited > if captcha { 180 } else { 30 } {
                    println!("{}", if captcha { "captcha not solved" } else { "timed out" });
                    *flow = ControlFlow::Exit;
                }
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => *flow = ControlFlow::Exit,
            Event::LoopDestroyed => std::process::exit(code),
            _ => {}
        }
    });
}

/// Runs `SC_SCRIPT` on soundcloud.com in the saved session, hidden, and prints what it hands to `W.done`.
fn soundcloud_run() -> ! {
    let script = format!("window.W={{done:t=>window.ipc.postMessage(t)}};{}", std::env::var("SC_SCRIPT").unwrap_or_default());
    let event_loop = EventLoopBuilder::<Ev>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new().with_visible(false).build(&event_loop).unwrap();
    let mut ctx = WebContext::new(Some(data_dir("soundcloud")));
    let (p, p2) = (proxy.clone(), proxy.clone());
    let builder = WebViewBuilder::new_with_web_context(&mut ctx)
        .with_url("https://soundcloud.com/")
        .with_ipc_handler(move |req| {
            let _ = p.send_event(Ev::Reply(req.body().clone()));
        })
        .with_on_page_load_handler(move |ev, url| {
            if matches!(ev, PageLoadEvent::Finished) {
                let _ = p2.send_event(Ev::Loaded(url));
            }
        });
    #[cfg(windows)]
    let webview = builder.build(&window);
    #[cfg(unix)]
    let webview = builder.build_gtk(window.default_vbox().unwrap());
    let webview = webview.unwrap();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(25));
        let _ = proxy.send_event(Ev::Ended);
    });
    let mut ran = false;
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(Ev::Loaded(url)) if !ran && url.starts_with("https://soundcloud.com") => {
                ran = true;
                let _ = webview.evaluate_script(&script);
            }
            Event::UserEvent(Ev::Reply(answer)) => {
                println!("{answer}");
                *flow = ControlFlow::Exit;
            }
            Event::UserEvent(Ev::Ended) => *flow = ControlFlow::Exit,
            _ => {}
        }
    });
}

/// Reads a Last.fm user's profile picture from their public page in a hidden webview: the page answers plain HTTP clients with a
/// browser challenge that a real webview passes by itself. Prints the URL and exits 0, or exits 1 after 30 s.
fn lastfm_avatar(user: &str) -> ! {
    let url = format!("https://www.last.fm/user/{}", user.replace(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'), ""));
    let event_loop = EventLoopBuilder::<Ev>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new().with_title("Last.fm").with_visible(false).build(&event_loop).unwrap();
    let mut ctx = WebContext::new(Some(data_dir("lastfm")));
    let p = proxy.clone();
    let builder = WebViewBuilder::new_with_web_context(&mut ctx).with_url(&url).with_ipc_handler(move |req| {
        let _ = p.send_event(Ev::Reply(req.body().clone()));
    });
    #[cfg(windows)]
    let webview = builder.build(&window);
    #[cfg(unix)]
    let webview = builder.build_gtk(window.default_vbox().unwrap());
    let webview = webview.unwrap();
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
        if proxy.send_event(Ev::Tick).is_err() {
            break;
        }
    });
    let (mut code, mut ticks) = (1, 0u32);
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            // The challenge page reloads into the profile, so ask every second until the picture's meta tag exists.
            Event::UserEvent(Ev::Tick) => {
                ticks += 1;
                let _ = webview.evaluate_script("(()=>{const m=document.querySelector('meta[property=\"og:image\"]');if(m&&m.content)window.ipc.postMessage(m.content)})()");
                if ticks > 30 {
                    *flow = ControlFlow::Exit;
                }
            }
            Event::UserEvent(Ev::Reply(u)) if u.starts_with("https://") => {
                println!("{u}");
                code = 0;
                *flow = ControlFlow::Exit;
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => *flow = ControlFlow::Exit,
            Event::LoopDestroyed => std::process::exit(code),
            _ => {}
        }
    });
}

/// Shows the page that `spotify::sign_in`, run as a process of its own, waits for approval on. Ends with its exit code.
pub fn spotify() -> ! {
    use std::io::BufRead;
    let started = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg("spotify-approve").stdout(std::process::Stdio::piped()).spawn());
    let mut child = started.unwrap_or_else(|e| {
        eprintln!("spotify sign-in: {e}");
        std::process::exit(1)
    });
    let mut lines = std::io::BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok);
    let Some(page) = lines.find_map(|l| Some(l.strip_prefix("Browse to: ")?.trim().to_string())) else {
        std::process::exit(child.wait().ok().and_then(|s| s.code()).unwrap_or(1))
    };

    let event_loop = EventLoopBuilder::<Ev>::with_user_event().build();
    let (approved, ended) = (event_loop.create_proxy(), event_loop.create_proxy());
    let window = sign_in_window(&event_loop, "Spotify");
    let back = format!("http://{}/", serafin_login::spotify::REDIRECT_ADDR);
    // Nothing to keep: the saved login is all Serafin uses from here on.
    let builder = WebViewBuilder::new().with_incognito(true).with_url(&page).with_navigation_handler(move |url| {
        if url.starts_with(&back) {
            let _ = approved.send_event(Ev::Approved);
        }
        true
    });
    #[cfg(windows)]
    let webview = builder.build(&window);
    #[cfg(unix)]
    let webview = builder.build_gtk(window.default_vbox().unwrap());
    let webview = webview.unwrap();
    std::thread::spawn(move || {
        lines.for_each(drop);
        let _ = ended.send_event(Ev::Ended);
    });
    event_loop.run(move |event, _, flow| {
        let _ = &webview;
        *flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(Ev::Approved) => window.set_visible(false),
            Event::UserEvent(Ev::Ended) => std::process::exit(child.wait().ok().and_then(|s| s.code()).unwrap_or(1)),
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                let _ = child.kill();
                std::process::exit(1)
            }
            _ => {}
        }
    })
}

fn sign_in_window(event_loop: &tao::event_loop::EventLoop<Ev>, service: &str) -> tao::window::Window {
    let window = WindowBuilder::new()
        .with_title(format!("Sign in to {service}"))
        .with_inner_size(tao::dpi::LogicalSize::new(480.0, 720.0))
        .with_resizable(false)
        .build(event_loop)
        .unwrap();
    dialog(&window);
    window
}

pub fn run(service: String) {
    if service == "lastfm-avatar" {
        lastfm_avatar(&std::env::args().nth(2).unwrap_or_default());
    }
    if service == "soundcloud-run" {
        soundcloud_run();
    }
    if service == "soundcloud-like" {
        let args: Vec<String> = std::env::args().skip(2).collect();
        if args.len() == 3 {
            soundcloud_req(if args[0] == "on" { "PUT" } else { "DELETE" }, &format!("/users/{}/track_likes/{}", args[1], args[2]));
        }
        eprintln!("usage: serafin-login soundcloud-like <on|off> <user id> <track id>");
        std::process::exit(2);
    }
    if service == "soundcloud-req" {
        let args: Vec<String> = std::env::args().skip(2).collect();
        if args.len() == 2 && matches!(args[0].as_str(), "PUT" | "DELETE" | "POST") {
            soundcloud_req(&args[0], &args[1]);
        }
        eprintln!("usage: serafin-login soundcloud-req <PUT|DELETE|POST> <path>   env: SC_BODY");
        std::process::exit(2);
    }
    let (start, host) = match service.as_str() {
        "youtube" => (YT_START, "https://music.youtube.com"),
        "soundcloud" => (SC_START, "https://soundcloud.com"),
        _ => {
            eprintln!("usage: serafin-login <youtube|spotify|soundcloud>");
            std::process::exit(2);
        }
    };

    let event_loop = EventLoopBuilder::<Ev>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = sign_in_window(&event_loop, if service == "youtube" { "YouTube Music" } else { "SoundCloud" });
    let mut ctx = WebContext::new(Some(data_dir(&service)));
    let builder = WebViewBuilder::new_with_web_context(&mut ctx).with_url(start);
    #[cfg(windows)]
    let webview = builder.build(&window);
    #[cfg(unix)]
    let webview = builder.build_gtk(window.default_vbox().unwrap());
    let webview = webview.unwrap();

    // Asked on a timer: SoundCloud signs in without loading a page, and YouTube Music's takes seconds to finish loading after
    // it has said who is signed in.
    let p = proxy.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(400));
        if p.send_event(Ev::Tick).is_err() {
            break;
        }
    });
    // What was last handed over, so that it isn't again if the daemon turned it down.
    let (mut ok, mut busy, mut sent) = (false, false, String::new());
    let path = format!("/auth/{service}");
    // Out of the user's way from here; the window comes back if the daemon says no.
    let mut hand_over = move |window: &tao::window::Window, secret: String, body: serde_json::Value| {
        if secret == sent {
            return false;
        }
        sent = secret;
        window.set_visible(false);
        let (p, path) = (proxy.clone(), path.clone());
        std::thread::spawn(move || p.send_event(Ev::Posted(post(&path, body))));
        true
    };
    let script = event_loop.create_proxy();
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(Ev::Tick) if !busy && service == "youtube" => {
                if webview.url().is_ok_and(|u| u.starts_with(host)) {
                    let p = script.clone();
                    let _ = webview.evaluate_script_with_callback(YT_JS, move |r| {
                        let _ = p.send_event(Ev::YtScript(r));
                    });
                }
            }
            Event::UserEvent(Ev::Tick) if !busy => {
                let all = webview.cookies().unwrap_or_default();
                if let Some(c) = all.iter().find(|c| c.name() == "oauth_token" && c.domain().is_none_or(|d| d.contains("soundcloud.com"))) {
                    busy = hand_over(&window, c.value().into(), serde_json::json!({ "token": c.value() }));
                }
            }
            Event::UserEvent(Ev::YtScript(raw)) if !busy => {
                let inner: String = serde_json::from_str(&raw).unwrap_or_default();
                let v: serde_json::Value = serde_json::from_str(&inner).unwrap_or_default();
                let cookies = webview.cookies_for_url(host).unwrap_or_default();
                let visitor = v["v"].as_str().filter(|s| !s.is_empty());
                if v["l"].as_bool().unwrap_or(false) && cookies.iter().any(|c| c.name() == "SAPISID") && visitor.is_some() {
                    let header = cookies.iter().map(|c| format!("{}={}", c.name(), c.value())).collect::<Vec<_>>().join("; ");
                    busy = hand_over(&window, header.clone(), serde_json::json!({ "cookie": header, "visitorData": visitor, "dataSyncId": v["d"] }));
                }
            }
            Event::UserEvent(Ev::Posted(Ok(()))) => {
                ok = true;
                *flow = ControlFlow::Exit;
            }
            Event::UserEvent(Ev::Posted(Err(e))) => {
                eprintln!("daemon rejected credentials: {e}");
                busy = false;
                window.set_visible(true);
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => *flow = ControlFlow::Exit,
            Event::LoopDestroyed => std::process::exit(if ok { 0 } else { 1 }),
            _ => {}
        }
    });
}

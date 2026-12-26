use eframe::egui::{self, Color32, RichText};
use serafin_engine::{Engine, Java};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

type Outcome = Result<String, String>;

const STEPS: [&str; 3] = ["Search YouTube Music", "Get the audio address", "Download the first piece"];

#[cfg(target_os = "ios")]
fn innertubex(id: &str) -> Result<Value, String> {
    use std::ffi::{c_char, CStr, CString};
    extern "C" {
        fn serafin_stream(id: *const c_char) -> *const c_char;
    }
    let id = CString::new(id).map_err(|e| e.to_string())?;
    // Kotlin allocates the answer; a test app can leak a few of them.
    let json = unsafe { CStr::from_ptr(serafin_stream(id.as_ptr())) }.to_string_lossy();
    let v: Value = serde_json::from_str(&json).map_err(|e| e.to_string())?;
    match v["error"].as_str() {
        Some(e) => Err(e.into()),
        None => Ok(v),
    }
}

#[cfg(not(target_os = "ios"))]
fn innertubex(_: &str) -> Result<Value, String> {
    Err("only on iOS".into())
}

fn engine() -> Arc<Engine> {
    let dir = PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Library/Application Support/serafin-test");
    let call = |_: &str, path: &str, _: Option<&Value>| match path.strip_prefix("/stream/") {
        Some(id) => innertubex(id),
        None => Err(format!("not in the test app: {path}")),
    };
    Engine::new(dir, PathBuf::new(), Java { call: Box::new(call), running: Box::new(|| false), has_browser: false })
}

fn check(mut done: impl FnMut(usize, Outcome)) {
    let engine = engine();
    let mut step = |i: usize, job: &mut dyn FnMut() -> Result<(String, Value), String>| {
        let at = Instant::now();
        let r = job();
        let took = at.elapsed().as_millis();
        println!("CHECK {} {}: {}", if r.is_ok() { "ok" } else { "FAILED" }, STEPS[i], r.as_ref().map_or_else(|e| e, |r| &r.0));
        done(i, r.as_ref().map(|r| format!("{} ({took} ms)", r.0)).map_err(Clone::clone));
        r.ok().map(|r| r.1)
    };
    let Some(song) = step(0, &mut || {
        let songs = engine.call("GET", "/mix/search?q=Blinding%20Lights", &Value::Null)?;
        let song = songs.get(0).ok_or("nothing found")?.clone();
        Ok((format!("{} by {}", song["title"].as_str().unwrap_or("?"), song["artists"][0].as_str().unwrap_or("?")), song))
    }) else { return };
    let Some(stream) = step(1, &mut || {
        let s = engine.call("GET", &format!("/music/stream/{}", song["id"].as_str().unwrap_or_default()), &Value::Null)?;
        Ok((format!("{}, {} s", s["mimeType"].as_str().unwrap_or("?"), s["durationSec"]), s))
    }) else { return };
    step(2, &mut || {
        let mut r = ureq::get(stream["url"].as_str().unwrap_or_default()).set("Range", "bytes=0-65535");
        for (k, v) in stream["headers"].as_object().into_iter().flatten() {
            r = r.set(k, v.as_str().unwrap_or_default());
        }
        // Never the error itself: it has the address in it.
        let r = r.call().map_err(|e| e.into_response().map_or("no connection".into(), |r| format!("refused ({})", r.status())))?;
        let mut bytes = vec![];
        std::io::Read::read_to_end(&mut r.into_reader(), &mut bytes).map_err(|e| e.kind().to_string())?;
        Ok((format!("{} kB", bytes.len() / 1024), Value::Null))
    });
    println!("CHECK finished");
}

#[derive(Default)]
struct App {
    results: Arc<Mutex<[Option<Outcome>; 3]>>,
    taps: u32,
    text: String,
    slide: f32,
}

impl App {
    fn run(&self, ctx: &egui::Context) {
        *self.results.lock().unwrap() = Default::default();
        let (results, ctx) = (self.results.clone(), ctx.clone());
        std::thread::spawn(move || {
            check(|i, r| {
                results.lock().unwrap()[i] = Some(r);
                ctx.request_repaint();
            })
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let frame = egui::Frame::new().fill(Color32::from_rgb(14, 15, 20)).inner_margin(egui::Margin { left: 24, right: 24, top: 72, bottom: 40 });
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 14.;
            ui.label(RichText::new("Serafin on iPhone").size(30.).strong().color(Color32::WHITE));
            for (name, r) in STEPS.iter().zip(self.results.lock().unwrap().iter()) {
                let (colour, text) = match r {
                    None => (Color32::GRAY, "…"),
                    Some(Ok(t)) => (Color32::from_rgb(120, 220, 150), t.as_str()),
                    Some(Err(e)) => (Color32::from_rgb(255, 120, 120), e.as_str()),
                };
                ui.label(RichText::new(*name).size(18.).color(Color32::WHITE));
                ui.label(RichText::new(text).size(15.).color(colour));
            }
            ui.separator();
            if ui.button(RichText::new("Run again").size(20.)).clicked() {
                self.run(ui.ctx());
            }
            if ui.button(RichText::new(format!("Tapped {} times", self.taps)).size(20.)).clicked() {
                self.taps += 1;
            }
            ui.add(egui::Slider::new(&mut self.slide, 0. ..=100.).text("Drag me"));
            ui.add(egui::TextEdit::singleline(&mut self.text).hint_text("Type here").font(egui::FontId::proportional(20.)));
        });
    }
}

/// eframe only logs why it couldn't start, then exits with 0.
struct Log;
impl log::Log for Log {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Warn
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            println!("{} {}: {}", r.level(), r.target(), r.args());
        }
    }
    fn flush(&self) {}
}

fn main() -> eframe::Result {
    println!("CHECK started");
    let _ = log::set_logger(&Log).map(|()| log::set_max_level(log::LevelFilter::Warn));
    // egui asks for WebGPU's default limits, and the simulator's GPU is just under them.
    let mut gpu = eframe::egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    gpu.device_descriptor = Arc::new(|a| eframe::wgpu::DeviceDescriptor { required_limits: a.limits(), ..Default::default() });
    let mut options = eframe::NativeOptions::default();
    options.wgpu_options.wgpu_setup = eframe::egui_wgpu::WgpuSetup::CreateNew(gpu);
    eframe::run_native(
        "Serafin",
        options,
        Box::new(|cc| {
            println!("CHECK window: {}", cc.wgpu_render_state.as_ref().map_or("no renderer".into(), |r| r.adapter.get_info().name));
            let app = App::default();
            app.run(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
}

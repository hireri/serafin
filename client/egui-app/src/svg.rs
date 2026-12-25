//! Textures of SVGs, in place of egui's own texture loader for them. That one renders each distinct pixel size anew on the UI
//! thread and drops every size not drawn in the last pass, so a picture that changes size, or an icon that comes and goes,
//! costs a rendering each time. Here icons keep their exact sizes, and anything larger comes in a few fixed ones the GPU scales.

use eframe::egui::{self, load::{BytesPoll, LoadError, SizedTexture, TextureLoadResult, TextureLoader, TexturePoll}, SizeHint, TextureHandle, TextureOptions, Vec2};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Pixels across up to which a picture is rendered at exactly the size asked for, to be crisp.
const EXACT: u32 = 128;
/// The sizes above that. The first is quick enough to render on the spot, and stands in while a larger one is made.
const STEPS: [u32; 3] = [256, 1024, 2048];
/// Renderings kept of one SVG; only an animated size gets anywhere near this many.
const KEEP: usize = 32;

type Key = (SizeHint, TextureOptions);

enum Entry {
    /// Being rendered on a thread, which finds its place again by this number.
    Making(u64),
    Ready { tex: TextureHandle, size: Vec2, used: u64 },
}

#[derive(Default)]
struct State {
    made: HashMap<String, HashMap<Key, Entry>>,
    ticket: u64,
}

#[derive(Default)]
struct Loader(Arc<Mutex<State>>);

pub fn install(ctx: &egui::Context) {
    ctx.add_texture_loader(Arc::new(Loader::default()));
}

/// What to render for a slot of the size `hint`.
fn step(hint: SizeHint) -> SizeHint {
    let SizeHint::Size { width, height, maintain_aspect_ratio } = hint else { return hint };
    let side = width.max(height);
    if side <= EXACT {
        return hint;
    }
    let side = STEPS.into_iter().find(|s| side <= *s).unwrap_or(STEPS[2]);
    // Square whatever the slot's shape, which may be changing too: a picture that is to be stretched is, when it is drawn.
    SizeHint::Size { width: side, height: side, maintain_aspect_ratio }
}

fn render(ctx: &egui::Context, uri: &str, bytes: &[u8], (hint, options): Key) -> Result<(TextureHandle, Vec2), LoadError> {
    let img = egui_extras::image::load_svg_bytes_with_size(bytes, hint, &Default::default()).map_err(LoadError::Loading)?;
    let size = img.source_size;
    Ok((ctx.load_texture(uri, img, options), size))
}

impl State {
    fn keep(&mut self, uri: &str, key: Key, tex: TextureHandle, size: Vec2, used: u64) {
        let m = self.made.entry(uri.to_owned()).or_default();
        if m.len() >= KEEP {
            let oldest = m.iter().filter_map(|(k, e)| if let Entry::Ready { used, .. } = e { Some((*used, *k)) } else { None }).min_by_key(|e| e.0);
            if let Some((_, k)) = oldest {
                m.remove(&k);
            }
        }
        m.insert(key, Entry::Ready { tex, size, used });
    }
}

impl TextureLoader for Loader {
    fn id(&self) -> &str {
        egui::generate_loader_id!(Loader)
    }

    fn load(&self, ctx: &egui::Context, uri: &str, mut options: TextureOptions, hint: SizeHint) -> TextureLoadResult {
        if !egui::load::has_extension(uri, "svg") {
            return Err(LoadError::NotSupported);
        }
        let (want, now) = (step(hint), ctx.cumulative_pass_nr());
        let large = |h: SizeHint| matches!(h, SizeHint::Size { width, height, .. } if width.max(height) > EXACT);
        if large(want) {
            options.mipmap_mode = Some(egui::TextureFilter::Linear);
        }
        let ready = |tex: &TextureHandle, size: Vec2| Ok(TexturePoll::Ready { texture: SizedTexture::new(tex.id(), size) });
        let making = match self.0.lock().unwrap().made.get_mut(uri).and_then(|m| m.get_mut(&(want, options))) {
            Some(Entry::Ready { tex, size, used }) => {
                *used = now;
                return ready(tex, *size);
            }
            Some(Entry::Making(_)) => true,
            None => false,
        };
        let bytes = match ctx.try_load_bytes(uri)? {
            BytesPoll::Ready { bytes, .. } => bytes,
            BytesPoll::Pending { size } => return Ok(TexturePoll::Pending { size }),
        };
        let first = match want {
            SizeHint::Size { maintain_aspect_ratio, .. } if large(want) => SizeHint::Size { width: STEPS[0], height: STEPS[0], maintain_aspect_ratio },
            _ => want,
        };
        if want != first && !making {
            let ticket = {
                let mut s = self.0.lock().unwrap();
                s.ticket += 1;
                let ticket = s.ticket;
                s.made.entry(uri.to_owned()).or_default().insert((want, options), Entry::Making(ticket));
                ticket
            };
            let (state, ctx, uri, bytes) = (self.0.clone(), ctx.clone(), uri.to_owned(), bytes.clone());
            let make = move || {
                let Ok((tex, size)) = render(&ctx, &uri, &bytes, (want, options)) else { return };
                let mut s = state.lock().unwrap();
                // Forgotten meanwhile (the theme's colours changed): this is the old picture.
                if matches!(s.made.get(&uri).and_then(|m| m.get(&(want, options))), Some(Entry::Making(t)) if *t == ticket) {
                    s.keep(&uri, (want, options), tex, size, ctx.cumulative_pass_nr());
                    drop(s);
                    ctx.request_repaint();
                }
            };
            let _ = std::thread::Builder::new().name("svg".into()).spawn(make);
        }
        if let Some(Entry::Ready { tex, size, used }) = self.0.lock().unwrap().made.get_mut(uri).and_then(|m| m.get_mut(&(first, options))) {
            *used = now;
            return ready(tex, *size);
        }
        let (tex, size) = render(ctx, uri, &bytes, (first, options))?;
        let out = ready(&tex, size);
        self.0.lock().unwrap().keep(uri, (first, options), tex, size, now);
        out
    }

    fn forget(&self, uri: &str) {
        self.0.lock().unwrap().made.remove(uri);
    }

    fn forget_all(&self) {
        self.0.lock().unwrap().made.clear();
    }

    fn byte_size(&self) -> usize {
        self.0.lock().unwrap().made.values().flat_map(HashMap::values).map(|e| if let Entry::Ready { tex, .. } = e { tex.byte_size() } else { 0 }).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const URI: &str = "bytes://test.svg";

    fn square(ctx: &egui::Context, side: u32) -> egui::TextureId {
        let hint = SizeHint::Size { width: side, height: side, maintain_aspect_ratio: false };
        match ctx.try_load_texture(URI, TextureOptions::LINEAR, hint) {
            Ok(TexturePoll::Ready { texture }) => texture.id,
            _ => panic!("not drawn"),
        }
    }

    fn setup() -> egui::Context {
        let ctx = egui::Context::default();
        install(&ctx);
        ctx.include_bytes(URI, br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect width="8" height="8" fill="#f00"/></svg>"##);
        ctx
    }

    #[test]
    fn a_picture_in_flight_is_rendered_twice_at_most() {
        let ctx = setup();
        let small = square(&ctx, 140);
        assert_eq!(small, square(&ctx, 256));
        // The large one is made on a thread; until then the small one shows.
        let mut seen = std::collections::HashSet::from([small]);
        let start = std::time::Instant::now();
        while seen.len() < 2 && start.elapsed().as_secs() < 10 {
            seen.extend((300..1000).step_by(7).map(|s| square(&ctx, s)));
        }
        assert_eq!(seen.len(), 2);
        assert_ne!(square(&ctx, 900), small);
    }

    #[test]
    fn icons_are_exact_and_kept() {
        let ctx = setup();
        let (a, b) = (square(&ctx, 20), square(&ctx, 24));
        assert_ne!(a, b);
        for _ in 0..5 {
            ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
        }
        assert_eq!((a, b), (square(&ctx, 20), square(&ctx, 24)));
        // New bytes behind the same address are drawn once the old ones are forgotten.
        ctx.forget_image(URI);
        ctx.include_bytes(URI, br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"/>"##);
        assert_ne!(a, square(&ctx, 20));
    }
}

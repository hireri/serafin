//! Phone UI: the sheet a service's own sign-in page is shown in, from setup and from Settings. The sheet is ours, glass included;
//! the page is a WebView in a window over it (`Login.kt`), moved along with it from here.

use super::sheet;
use crate::app::App;
use crate::gfx::*;
use eframe::egui::{pos2, Context};
#[cfg(any(target_os = "android", target_os = "ios"))]
use eframe::egui::{vec2, Rect};
use std::sync::{atomic::{AtomicU32, Ordering}, Mutex};

/// The service being signed in to, until its sheet is gone.
static NOW: Mutex<Option<Page>> = Mutex::new(None);

#[derive(Clone)]
struct Page {
    /// Tells apart two sign-ins to one service.
    n: u32,
    service: String,
    open: bool,
    host: String,
    polled: f64,
}

/// Called once the page has been started, from any thread.
#[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
pub fn begin(service: &str) {
    static N: AtomicU32 = AtomicU32::new(0);
    *NOW.lock().unwrap() = Some(Page { n: N.fetch_add(1, Ordering::Relaxed), service: service.into(), open: true, host: String::new(), polled: 0. });
    #[cfg(any(target_os = "android", target_os = "ios"))]
    crate::host::wake_ui();
}

const ID: &str = "login-page";

impl App {
    pub(crate) fn login_sheet(&mut self, ctx: &Context) {
        let Some(mut pg) = NOW.lock().unwrap().clone() else { return };
        let (t, now) = (self.t, ctx.input(|i| i.time));
        if pg.open && now - pg.polled > 0.15 {
            pg.polled = now;
            #[cfg(any(target_os = "android", target_os = "ios"))]
            {
                pg.open = crate::host::login_state() == 0;
                pg.host = crate::host::login_host();
            }
        }
        let was = pg.open;
        sheet::page_sheet(ctx, &t, ID, &mut pg.open, |ui, rest| {
            let r = ui.max_rect().with_max_y(ui.max_rect().min.y + rest.height());
            let p = ui.painter();
            let g = wrapped(p, &pg.host, font(13.), t.tm, r.width() - 60., 1);
            let x = r.center().x - g.size().x / 2. + 9.;
            if !pg.host.is_empty() {
                icon(ui, icon!("lock"), pos2(x - 12., r.min.y + 10.), 13., t.tm);
            }
            p.galley(pos2(x, r.min.y + 10. - g.size().y / 2.), g, t.tm);
            // On the page's own ground until it has something to show.
            crate::page::spinner(p, r.center(), 12., now as f32, t.tm);
            #[cfg(any(target_os = "android", target_os = "ios"))]
            {
                let page = Rect::from_min_max(rest.min + vec2(-8., 30.), pos2(rest.max.x + 8., rest.max.y + 4.));
                crate::host::place_login(page * ui.ctx().pixels_per_point(), (r.min.y - rest.min.y).max(0.) * ui.ctx().pixels_per_point(), was);
            }
        });
        if was && !pg.open {
            // Dismissed; a page that finished closed the sheet above.
            #[cfg(any(target_os = "android", target_os = "ios"))]
            crate::host::finish_login(false);
            self.scrobbler.login_closed(ctx, &pg.service);
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(150));
        let gone = !pg.open && !sheet::visible(ctx, ID);
        #[cfg(any(target_os = "android", target_os = "ios"))]
        if gone {
            crate::host::close_login();
        }
        // Unless another sign-in began meanwhile.
        let mut n = NOW.lock().unwrap();
        if n.as_ref().is_some_and(|n| n.n == pg.n) {
            *n = (!gone).then_some(pg);
        }
    }
}

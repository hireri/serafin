# Serafin phone UI: plan and status

Spec: `client/design/mobile-prototype.html` (411x923 CSS px frame, Pixel 9). Its CSS tokens and JS constants are the source of truth for sizes, thresholds, springs, copy.

## Architecture
- All phone code lives in `client/egui-app/src/phone/` and runs only when `phone::is_phone()` (Android, or desktop with `SERAFIN_PHONE=1`). `App::ui` branches to `App::phone_ui` right after the shared per-frame work; the desktop layout is untouched.
- Shared parts of existing components are made responsive (take a rect and an input mode) instead of being copied; desktop output must stay pixel-identical.
- Dev loop: `client/egui-app/phone-shot.sh out.png [SERAFIN_PHONE_GALLERY=layout|motion|controls]` (headless in `cage`, real content from a copy of the data dir). Gestures and real resolution are checked on the phone over adb (`android/build.sh install`).

## Mockup piece -> existing code
| Mockup | Reuse / refactor |
|---|---|
| tokens (`--s0..s3`, `--tx/tm/tf`, accent) | `theme.rs` `Theme` (`s0..s3`, `tx/tm/ax`); no new palette |
| fonts, icons | `gfx.rs` `font/font_w`, `icon!` + `assets/icons` (Phosphor); missing: moon, etc. |
| tween / spring / press | `gfx::tween`, `ease_out*`, `bezier`, `slide`, `press`, `tonal`; add critically damped + underdamped spring in `phone/motion.rs` |
| rows, tiles, shelves, mosaic | `page.rs` (`home` shelves, `plain`, `live_detail`), `gfx::paint_cover`, `list_cover` |
| Home / Library / History | `page.rs` home, `library.rs` (list model), `stats_page`, `local_page.rs`, `offline_page` |
| dock, top bar, search bar | new `phone/shell.rs`; search backend = `search_page`/palette |
| mini player | `App::mini` (app.rs) look; new swipe/pull behaviour in `phone/mini.rs` |
| expanded player, lyrics, queue | `player.rs` `player_card`, `lyrics_view`, queue block; `player/immersive.rs` portrait layout; extract shared parts |
| bubbles pill | `party_bubbles.rs` (seats, `capsule`), `party.rs` `party_button`, `party_popover` |
| sheets, toasts, confirm | `modal.rs`, `toast.rs` (add Undo), `menu.rs` items -> sheet list; new `phone/sheet.rs` |
| settings pages | `settings.rs` page builders (`row`, `block`, controls take `right`/`cy`); phone: push-nav pages + sheets |
| sleep | `sleep.rs`; new `phone/sleep_ui.rs` |

## Waves
0 audit + skeleton (done) · 1 primitives: layout+gestures / motion+surfaces / controls · 2 shell+mini / player+queue+lyrics / Home+Library+History · 3 party / settings / sleep+swipe-to-queue+polish · integration.

## Status
(updated per wave)

## Open questions

//! Serafin desktop client on egui/eframe. Layout shell only.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() -> eframe::Result {
    serafin_app::run()
}

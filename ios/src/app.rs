//! The full app on an iPhone.

mod innertubex;

#[cfg(target_os = "ios")]
fn main() {
    serafin_app::ios::run(innertubex::innertubex);
}

#[cfg(not(target_os = "ios"))]
fn main() {
    let _ = innertubex::innertubex;
    eprintln!("only on iOS; the desktop app is in client/");
}

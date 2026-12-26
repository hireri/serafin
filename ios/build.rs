//! Links InnerTubeX, built by `./gradlew -p ios/youtube linkReleaseStatic<Target>`.
fn main() {
    let target = std::env::var("TARGET").unwrap();
    let kotlin = match target.as_str() {
        "aarch64-apple-ios" => "iosArm64",
        "aarch64-apple-ios-sim" => "iosSimulatorArm64",
        _ => return,
    };
    let dir = format!("{}/youtube/build/bin/{kotlin}/releaseStatic", std::env::var("CARGO_MANIFEST_DIR").unwrap());
    println!("cargo:rerun-if-changed={dir}/libyoutube.a");
    println!("cargo:rustc-link-search=native={dir}");
    println!("cargo:rustc-link-lib=static=youtube");
    for f in ["Foundation", "CoreFoundation", "CFNetwork", "Security", "SystemConfiguration", "UIKit"] {
        println!("cargo:rustc-link-lib=framework={f}");
    }
    for l in ["objc", "c++", "z"] {
        println!("cargo:rustc-link-lib={l}");
    }
}

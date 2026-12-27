#!/usr/bin/env bash
# Builds an unsigned Serafin.ipa for a real iPhone, on Linux. `TEST=1 ./build.sh` builds the small test app instead.
#
# Needs, once: rustup target add aarch64-apple-ios; clang; xtool sdk install <Xcode 26 .xip>; and
# ios/youtube/build/bin/iosArm64/releaseStatic/libyoutube.a, which only a Mac can make (the ios workflow's youtube-iphone artifact).
#
# icons/Assets.car is icons/AppIcon.icon and icons/PurpleIcon.icon (the glass icons) compiled, with accord b61b562 (github.com/MiloLug/dine-accord) and
# icons/accord-refractivity.patch, which has it write the iOS 27 lens effect, in place of
# Apple's actool. After a change to one: accord --compile <dir> --platform iphoneos --minimum-deployment-target 15.0
# --app-icon AppIcon --include-all-app-icons --target-device iphone --target-device ipad icons/AppIcon.icon icons/PurpleIcon.icon
set -euo pipefail
cd "$(dirname "$0")"

dev=$(ls -d ~/.swiftpm/swift-sdks/darwin.artifactbundle/Developer)
export SDKROOT=$(ls -d "$dev"/Platforms/iPhoneOS.platform/Developer/SDKs/iPhoneOS[0-9]*.sdk | head -1)
export IPHONEOS_DEPLOYMENT_TARGET=15.0
rt=$(find "$dev/Toolchains" -name libclang_rt.ios.a | head -1)
lld=$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin/gcc-ld/ld64.lld

export CC_aarch64_apple_ios=clang AR_aarch64_apple_ios=llvm-ar
export CARGO_TARGET_AARCH64_APPLE_IOS_LINKER=clang
export CARGO_TARGET_AARCH64_APPLE_IOS_RUSTFLAGS="-Clink-arg=-fuse-ld=lld -Clink-arg=--ld-path=$lld -Clink-arg=-isysroot -Clink-arg=$SDKROOT -Clink-arg=$rt"
if [ -n "${TEST:-}" ]; then bin=serafin-ios plist=Info.plist ipa=Serafin-test.ipa; else bin=serafin plist=App-Info.plist ipa=Serafin.ipa; fi
cargo build --release --target aarch64-apple-ios --bin $bin "$@"

rm -rf target/ipa && mkdir -p target/ipa/Payload/Serafin.app
cp target/aarch64-apple-ios/release/$bin target/ipa/Payload/Serafin.app/
[ -n "${TEST:-}" ] || cp icons/*.png icons/Assets.car target/ipa/Payload/Serafin.app/
sed 's|^</dict>|\t<key>CFBundleSupportedPlatforms</key><array><string>iPhoneOS</string></array>\n&|' $plist > target/ipa/Payload/Serafin.app/Info.plist
(cd target/ipa && zip -qr $ipa Payload)
ls -lh "$PWD/target/ipa/$ipa"

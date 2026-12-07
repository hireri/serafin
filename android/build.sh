#!/usr/bin/env bash
# Rust .so (cargo-ndk) into jniLibs, then Gradle packages it with the Kotlin daemon host. Usage: android/build.sh [install]; VARIANT=release for what CI ships.
set -euo pipefail
cd "$(dirname "$0")/.."
SDK=${ANDROID_HOME:-$HOME/Android/Sdk}
export SERAFIN_ANDROID=1 ANDROID_HOME=$SDK ANDROID_NDK_HOME=${ANDROID_NDK_HOME:-$(ls -d "$SDK"/ndk/* | tail -1)}

(cd client && cargo ndk -P 26 -t arm64-v8a -o ../android/src/main/jniLibs build --release -p serafin --lib)
# The Spotify helper is a plain executable; shipped as a "library" because Android only lets apps exec from nativeLibraryDir.
(cd client && cargo ndk -P 26 -t arm64-v8a build --release -p serafin-login --no-default-features --features webpki-roots)
cp client/target/aarch64-linux-android/release/serafin-login android/src/main/jniLibs/arm64-v8a/libserafin_login.so
# MilkDrop: projectM and its presets, from the same sources as the desktop release (.github/workflows/release.yml). Built once.
PM=$PWD/android/build/projectm
SO=android/src/main/jniLibs/arm64-v8a/libprojectM-4.so
if [ ! -f "$SO" ] || [ ! -f "$PM/assets/.done" ]; then
  rm -rf "$PM" && mkdir -p "$PM/assets/presets" "$PM/assets/textures"
  git clone -q --depth 1 --branch v4.1.4 --recurse-submodules --shallow-submodules https://github.com/projectM-visualizer/projectm.git "$PM/src"
  git clone -q --depth 1 https://github.com/jberg/butterchurn-presets.git "$PM/presets-src"
  git clone -q --depth 1 https://github.com/projectM-visualizer/presets-milkdrop-texture-pack.git "$PM/textures-src"
  cmake -S "$PM/src" -B "$PM/cmake" -DCMAKE_TOOLCHAIN_FILE="$ANDROID_NDK_HOME/build/cmake/android.toolchain.cmake" -DANDROID_ABI=arm64-v8a -DANDROID_PLATFORM=android-26 \
    -DANDROID_STL=c++_static -DENABLE_GLES=ON -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=ON -DENABLE_PLAYLIST=OFF -DBUILD_TESTING=OFF -DBUILD_EXAMPLES=OFF \
    -DCMAKE_SHARED_LINKER_FLAGS=-Wl,-z,max-page-size=16384
  cmake --build "$PM/cmake" --parallel
  "$ANDROID_NDK_HOME"/toolchains/llvm/prebuilt/*/bin/llvm-strip -o "$SO" "$PM/cmake/src/libprojectM/libprojectM-4.so"
  while IFS= read -r n; do cp "$PM/presets-src/presets/milkdrop/${n%$'\r'}.milk" "$PM/assets/presets/"; done < scripts/butterchurn-presets.txt
  cp -r "$PM/textures-src/textures/." "$PM/assets/textures/"
  touch "$PM/assets/.done"
fi
VARIANT=${VARIANT:-debug}
# Maven repositories rate-limit CI runners (HTTP 429) and do blip; the second try resolves from what the first fetched.
./gradlew ":android:assemble${VARIANT^}" -q || { sleep 15; ./gradlew ":android:assemble${VARIANT^}" -q; }
APK=android/build/outputs/apk/$VARIANT/android-$VARIANT.apk
echo "$APK"
[ "${1:-}" = install ] && adb install -r "$APK"
exit 0

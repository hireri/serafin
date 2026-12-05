#!/usr/bin/env bash
# Rust .so (cargo-ndk) into jniLibs, then Gradle packages it with the Kotlin daemon host. Usage: android/build.sh [install]
set -euo pipefail
cd "$(dirname "$0")/.."
SDK=${ANDROID_HOME:-$HOME/Android/Sdk}
export ANDROID_HOME=$SDK ANDROID_NDK_HOME=${ANDROID_NDK_HOME:-$(ls -d "$SDK"/ndk/* | tail -1)}

(cd client && cargo ndk -P 26 -t arm64-v8a -o ../android/src/main/jniLibs build --release -p serafin --lib)
./gradlew :android:assembleDebug -q
APK=android/build/outputs/apk/debug/android-debug.apk
echo "$APK"
[ "${1:-}" = install ] && adb install -r "$APK"
exit 0

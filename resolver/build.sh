#!/usr/bin/env bash
# serafin-resolver: InnerTubeX compiled to a native program. Usage: resolver/build.sh [linuxX64|mingwX64]
# InnerTubeX publishes no Linux or Windows native artifact, so its sources (and quackjs's) are compiled here.
set -euo pipefail
cd "$(dirname "$0")"
case "$(uname -s)" in MINGW*|MSYS*) host=mingwX64 ;; *) host=linuxX64 ;; esac
target=${1:-$host}

version=$(sed -n 's/^innertubex = "\(.*\)"/\1/p' ../gradle/libs.versions.toml)
fetch() { # repo, tag, directory
  [ -d "build/src/$3/.git" ] && [ "$(git -C "build/src/$3" describe --tags 2>/dev/null)" = "$2" ] && return
  rm -rf "build/src/$3"
  git clone -q --depth 1 --branch "$2" "https://github.com/MetrolistGroup/$1" "build/src/$3"
}
fetch innertubex "$version" innertubex
quackjs=$(sed -n 's/.*com\.github\.MetrolistGroup\.quackjs:quackjs:\([0-9.]*\).*/\1/p' build/src/innertubex/build.gradle.kts)
fetch quackjs "$quackjs" quackjs

Target="$(tr '[:lower:]' '[:upper:]' <<<"${target:0:1}")${target:1}"
../gradlew -p . "linkReleaseExecutable$Target" -q
ext=kexe; [ "$target" = mingwX64 ] && ext=exe
mkdir -p build/out
cp "build/bin/$target/releaseExecutable/serafin-resolver.$ext" "build/out/serafin-resolver$([ $ext = exe ] && echo .exe || true)"
[ "$target" != "$host" ] || strip build/out/serafin-resolver* || true
ls -l build/out

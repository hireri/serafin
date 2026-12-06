#!/usr/bin/env bash
# Headless phone-UI screenshot: runs the debug build in a nested `cage` (no window appears on the desktop) and crops the 411x923 frame.
# Usage: egui-app/phone-shot.sh out.png [VAR=value ...]     e.g. SERAFIN_PHONE_GALLERY=controls  SERAFIN_SHOT_FRAMES=300
# First run: cargo build -p serafin --features testctl   (testctl skips the single-instance lock of a running Serafin).
# Real content comes from a COPY of your data dir (never the live one): the first run makes $SCRATCH/phone-data.
# Output is ~0.78x (cage's headless output is 1280x720); take real-resolution shots from the phone with adb for fine detail.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=$(realpath -m "$1"); shift
DATA=${PHONE_DATA:-${TMPDIR:-/tmp}/serafin-phone-data}
[ -d "$DATA" ] || { mkdir -p "$DATA"; cp -r "$HOME/.config/serafin/." "$DATA/"; rm -f "$DATA/daemon.json"; }
env WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 \
  METROLIST_DATA="$DATA" METROLIST_DAEMON=${METROLIST_DAEMON:-$PWD/../daemon/build/install/daemon/bin/daemon} \
  SERAFIN_PHONE=1 SERAFIN_SHOT="$OUT" SERAFIN_SHOT_FRAMES=${SERAFIN_SHOT_FRAMES:-300} "$@" \
  timeout 120 cage -- target/debug/serafin </dev/null >/dev/null 2>&1 || true
[ -s "$OUT" ] && echo "$OUT" || { echo "no screenshot" >&2; exit 1; }

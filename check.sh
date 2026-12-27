#!/usr/bin/env bash
# Build check: run before pushing and after bumping a dependency.
set -euo pipefail
cd "$(dirname "$0")"
./gradlew test :daemon:installDist
(cd client && cargo check --workspace)
# The engine and sources tests answer from recorded replies, so they need no network or accounts.
(cd client && cargo test -p serafin-engine -p serafin-sources)

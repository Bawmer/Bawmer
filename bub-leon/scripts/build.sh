#!/usr/bin/env bash
# Linux/macOS developer build: backend tests, MIDI Remote script tests, UI build, meter DSP tests (+ plugin).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT/backend" && python3 -m pip install -e ".[dev]" && python3 -m pytest -q
node "$ROOT/cubase/midi-remote/tests/script.test.js"
cd "$ROOT/desktop" && npm ci && npm run build
cd "$ROOT/plugin" && cmake -B build -DCMAKE_BUILD_TYPE=Release ${BUBLEON_NO_PLUGIN:+-DBUBLEON_BUILD_PLUGIN=OFF} \
  && cmake --build build --parallel && ctest --test-dir build --output-on-failure

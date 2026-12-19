#!/bin/sh
set -eu

cd "$(dirname "$0")/.."
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
for script in src/panel/assets/*.js; do node --check "$script"; done
node tools/check_panel.js

cargo build --locked --release
python3 tools/smoke_web.py target/release/pulsewise

#!/usr/bin/env bash
# Build the OrbiCrew workbench frontend (pure Rust -> WebAssembly, no npm).
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

if ! rustup target list --installed 2>/dev/null | grep -q '^wasm32-unknown-unknown$'; then
  echo "[orbicrew] installing wasm32-unknown-unknown target..."
  rustup target add wasm32-unknown-unknown
fi

WB_VERSION="$(awk '/^name = "wasm-bindgen"$/{f=1;next} f&&/^version/{gsub(/"/,"",$3);print $3;exit}' Cargo.lock)"
if ! command -v wasm-bindgen >/dev/null 2>&1; then
  echo "[orbicrew] wasm-bindgen CLI not found; installing wasm-bindgen-cli ${WB_VERSION}..."
  cargo install wasm-bindgen-cli --version "${WB_VERSION}" --locked
fi

echo "[orbicrew] building frontend (release, wasm32-unknown-unknown)..."
cargo build -p orbicrew-frontend --release --target wasm32-unknown-unknown

echo "[orbicrew] running wasm-bindgen..."
mkdir -p frontend/dist
wasm-bindgen --target web --out-dir frontend/dist --out-name orbicrew_frontend \
  target/wasm32-unknown-unknown/release/orbicrew_frontend.wasm

cp frontend/static/index.html frontend/dist/index.html
cp frontend/static/style.css frontend/dist/style.css

echo "[orbicrew] frontend bundle ready in frontend/dist:"
ls -lh frontend/dist

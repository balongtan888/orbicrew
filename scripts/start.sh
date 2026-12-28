#!/usr/bin/env bash
# One-command start for local use: builds what is missing, then runs OrbiCrew.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

if [ ! -f frontend/dist/index.html ] || [ ! -f frontend/dist/orbicrew_frontend_bg.wasm ]; then
  ./scripts/build_frontend.sh
fi
if [ ! -x target/release/orbicrew ]; then
  cargo build --release --bins -p orbicrew-server
fi

export ORBICREW_HOST="${ORBICREW_HOST:-0.0.0.0}"
export ORBICREW_PORT="${ORBICREW_PORT:-8000}"
export RUST_LOG="${RUST_LOG:-orbicrew_server=info,tower_http=warn}"
echo "[orbicrew] starting on http://127.0.0.1:${ORBICREW_PORT} (data dir: ${ORBICREW_DATA_DIR:-./data})"
exec ./target/release/orbicrew "$@"

#!/usr/bin/env bash
# Developer loop: debug build of the server + prebuilt WASM bundle.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

if [ ! -f frontend/dist/index.html ]; then
  ./scripts/build_frontend.sh
fi
export RUST_LOG="${RUST_LOG:-orbicrew_server=debug,tower_http=info}"
exec cargo run -p orbicrew-server --bin orbicrew "$@"

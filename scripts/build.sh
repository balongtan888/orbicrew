#!/usr/bin/env bash
# Build everything: Rust -> WASM workbench + release server binaries.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

./scripts/build_frontend.sh
echo "[orbicrew] building release binaries (orbicrew, demo_agent, example_plugin, mcp_echo_server)..."
cargo build --release --bins -p orbicrew-server
echo "[orbicrew] done:"
ls -lh target/release/orbicrew target/release/demo_agent target/release/example_plugin target/release/mcp_echo_server

#!/usr/bin/env bash
# Run the full automated acceptance suite (unit + integration tests).
# The integration tests boot real HTTP servers, SQLite databases, the real
# scheduler loop and the bundled Rust agents (demo_agent / mcp_echo_server /
# example_plugin) plus local mock endpoints for vendor protocols.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
export RUST_BACKTRACE=1

echo "==> cargo test --workspace (unit + integration, real processes, real HTTP)"
cargo test --workspace -- --test-threads=2

echo
echo "==> building release binaries"
cargo build --release --bins -p orbicrew-server

echo
echo "==> all acceptance tests passed ✅"

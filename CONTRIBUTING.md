# Contributing to OrbiCrew

Thanks for your interest in making OrbiCrew better! This project is **all Rust** —
backend (Axum + Tokio + SQLx/SQLite) and frontend (pure Rust → WebAssembly via
`wasm-bindgen`/`web-sys`, **no npm / JS framework**). Please keep that constraint
when contributing.

## Ways to contribute

- 🐛 Report bugs and reproducibility details via the issue templates.
- ✨ Request features or discuss orchestration ideas in Issues / Discussions.
- 🔌 Add a vendor / protocol adapter (see `docs/adapter-sdk.md`).
- 📝 Improve documentation, examples and translations.
- 🧪 Add tests for edge cases (routing, DAG execution, adapters, auth).

## Development setup

Prerequisites:

- Rust **stable** (1.80+; CI uses `stable`) with the `wasm32-unknown-unknown` target.
- `wasm-bindgen-cli` **matching the version in `Cargo.lock`** (currently `0.2.131`).
  `scripts/build_frontend.sh` installs it automatically if missing.
- No Node.js, no npm, no Docker required for development.

```bash
# 1. build the WASM workbench (frontend/dist)
./scripts/build_frontend.sh

# 2. run tests (unit + integration; spins up real servers/agents/mocks)
cargo test --workspace -- --test-threads=2

# 3. run in development
./scripts/dev.sh           # http://127.0.0.1:8000

# 4. build everything for release
./scripts/build.sh
```

Windows (PowerShell) users can build the frontend with `scripts/build_frontend.ps1`
and use the same Cargo commands.

## Pull request checklist

1. Fork the repo and create a topic branch (`feat/...`, `fix/...`, `docs/...`).
2. Keep commits focused; explain **what** and **why**.
3. Run `cargo test --workspace -- --test-threads=2` and, if you touched the
   workbench, `./scripts/build_frontend.sh`.
4. Add or update tests for behaviour changes. Integration tests live in
   `backend/tests/` and use the `common` harness (real server on an ephemeral port).
5. Update docs when you change APIs, config keys or the adapter protocol.
6. Never commit secrets, API keys, tokens, database files or `target/`.

## Coding guidelines

- **Rust only** in `backend/` and `frontend/`. The frontend must not introduce
  `package.json`, bundlers or JS frameworks; HTML/CSS/SVG are hand-written and
  the logic is compiled from Rust.
- Follow `rustfmt` (`cargo fmt --all`) and keep `cargo clippy` reasonably clean.
- Prefer small, focused modules; keep the scheduler core independent of vendor
  code. New vendors should be adapters, not special cases in `scheduler.rs`.
- Errors must be explicit: HTTP handlers return `ApiError` with a useful message;
  adapters return `RunResult::fail(...)` with actionable context.
- Never log secrets; secrets are stored AES-256-GCM encrypted and only decrypted
  right before invoking an adapter.
- Every adapter needs: `info()`, `check_auth()`, `submit()`, sensible `cancel()`,
  and optional `discover()`. Include a test using a mock endpoint or bundled
  binary where possible.

## Adding a new adapter

Two paths:

1. **Out-of-tree sidecar plugin (no core changes):** drop a JSON manifest and an
   executable implementing the JSON-lines protocol into `ORBICREW_PLUGINS_DIR`.
   See `docs/adapter-sdk.md` § Sidecar plugins and `examples/plugin-manifest.json`.
2. **Built-in adapter:** implement `AgentAdapter` in `backend/src/adapters/`,
   register it in `AdapterRegistry::new()`, add unit tests for parsing and an
   integration test in `backend/tests/adapters.rs`.

## Commit messages

Use short imperative subjects, e.g. `scheduler: retry failed nodes before fallback`,
`adapters: add MCP streamable HTTP support`, `docs: document plugin protocol`.

## License

By contributing you agree that your contributions are licensed under the
MIT + NO CLAUDE License (MITNC-1.0) (see `LICENSE`).

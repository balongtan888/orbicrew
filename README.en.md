# OrbiCrew — Universal AI Agent Workbench

[![CI](https://github.com/balongtan888/orbicrew/actions/workflows/ci.yml/badge.svg)](https://github.com/balongtan888/orbicrew/actions/workflows/ci.yml)
[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-red.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-1.80%2B-orange)](https://www.rust-lang.org/)
[![Frontend: Rust→WASM](https://img.shields.io/badge/frontend-Rust%20%E2%86%92%20WebAssembly-6f42c1)](frontend/)
[![No npm](https://img.shields.io/badge/npm-not%20required-success)](frontend/Cargo.toml)

**Open-source control plane for multi-agent orchestration.** Bring Codex, Claude Code, Doubao, Qwen Code, WorkBuddy, OpenCode, MCP servers, A2A agents and any custom agent into one workbench: register once, then schedule manually, route automatically, compose parallel/serial workflows, watch live progress, and recover from failures and restarts.

> **100% Rust.** Backend: Axum + Tokio + SQLx (SQLite). Frontend: pure Rust compiled to WebAssembly with `wasm-bindgen` / `web-sys` (hand-written DOM + Rust-generated SVG DAG). **No npm, no Node.js, no JS framework.**

![OrbiCrew Dashboard](docs/screenshots/dashboard.png)

## Highlights

- **Unified adapter layer** — 11 built-in adapters (6 CLI, 3 HTTP API, MCP, A2A) plus a sidecar plugin protocol. Drop a JSON manifest + executable into `ORBICREW_PLUGINS_DIR` to add an adapter **without modifying the scheduler**.
- **Central orchestrator** — persistent queue, global + per-agent concurrency slots, priority ordering; task modes `manual`, `auto`, `workflow` (custom DAG), `auto_plan` (heuristic or LLM planner); `@agent` mentions; capability inference.
- **Resilient workflows** — DAG dependency scheduling, parallel execution of non-conflicting nodes (`writes` conflict control), per-node retries, automatic hand-off/fallback to another capable agent, result aggregation, pause/resume/cancel/retry/reassign, approval gates, restart recovery of interrupted runs.
- **Collaboration** — per-task isolated workspace (`<workspace_root>/<task_id>/work`), artifact tracking, `{{nodes.<key>.result}}` context hand-off (e.g. dev → review), shared task context.
- **Observability** — every event persisted in SQLite and fanned out over WebSocket; live logs, run history, dashboard, monitor, audit log.
- **Security** — optional auth + RBAC (`viewer` / `operator` / `admin`), PBKDF2 passwords, HMAC bearer tokens, AES-256-GCM encrypted agent secrets (never returned by the API), audit log.
- **Rust/WASM workbench** — dashboard, tasks, new task (with plan preview), task detail (DAG, nodes, runs, artifacts, live logs), agents (CRUD + 11 templates + test/discover), monitor, approvals, settings, login. Dark responsive UI, hand-written CSS.

## Architecture

```
Browser (Rust→WASM)  ──REST /api/* + WebSocket /api/ws──▶  Axum server (auth, API, static)
                                                               │
                       ┌───────────────────────────────────────┼───────────────────────┐
                       ▼                                       ▼                       ▼
               Orchestrator (queue, slots, DAG,        Planner / router         EventBus (broadcast)
               retry, fallback, recovery)             caps, mentions, LLM
                       │ AgentAdapter trait (registry)
                       ├── CLIs: codex · claude_code · qwen_code · workbuddy · opencode · generic_cli
                       ├── HTTP: openai_compatible · anthropic_api · http_api
                       ├── Protocols: mcp (stdio / Streamable HTTP) · a2a (Agent Card + JSON-RPC)
                       └── Sidecar plugins (JSON-lines protocol, manifests in plugins dir)
                       │
               SQLite (WAL): users · agents · tasks · task_nodes · task_runs · task_events · approvals · audit_logs · settings
```

## Quick start

Requirements: Rust stable (1.80+), `wasm32-unknown-unknown` target, `wasm-bindgen-cli` matching `Cargo.lock` (0.2.131). The build script installs both if missing. No Node.js, no npm, no Docker needed.

```bash
git clone https://github.com/balongtan888/orbicrew.git
cd orbicrew

./scripts/build.sh     # Rust→WASM workbench + release server binaries
./scripts/start.sh     # http://127.0.0.1:8000

# tests (unit + integration: real servers, real SQLite, real bundled agents, local mocks)
cargo test --workspace -- --test-threads=2
```

Windows (PowerShell): `.\scripts\build_frontend.ps1` then `cargo build --release --bins -p orbicrew-server` and run `.\target\release\orbicrew.exe`.

### Try it in 3 minutes

1. Open `http://127.0.0.1:8000`.
2. **Agents → Add agent**: pick a template (e.g. `generic_cli`), or use the bundled deterministic demo agent for a zero-config test:
   `{"command": "/abs/path/orbicrew/target/release/demo_agent", "args": ["--mode", "echo", "{{prompt}}"]}`, capabilities `code,review,writing,research,analysis,general`.
3. Click **Test connection**.
4. **New task**: enter a goal, choose `manual` / `auto` / `auto_plan` / custom workflow, submit, and watch the DAG, runs, artifacts and live logs.

### Built-in adapters

| Adapter | Status |
| --- | --- |
| `generic_cli`, `openai_compatible`, `anthropic_api`, `http_api`, `mcp`, `a2a`, sidecar plugins | ✅ verified end-to-end with real bundled Rust agents / mock endpoints |
| `codex` (`codex exec --json`), `claude_code` (`claude -p --output-format stream-json`) | implemented, parsers unit-tested; **not verified against live accounts** in the build environment |
| `qwen_code`, `workbuddy` (`codebuddy`), `opencode` | implemented; **CLIs not installed / not logged in** in the build environment |

## Configuration

All settings are environment variables — see [`.env.example`](.env.example). Key ones:

| Variable | Default | Purpose |
| --- | --- | --- |
| `ORBICREW_DATA_DIR` | `./data` | SQLite DB, encryption key, workspaces |
| `ORBICREW_HOST` / `ORBICREW_PORT` | `0.0.0.0` / `8000` | HTTP listener |
| `ORBICREW_AUTH_ENABLED` | `false` | Enable auth + RBAC |
| `ORBICREW_ADMIN_USER` / `ORBICREW_ADMIN_PASSWORD` | `admin` / `orbicrew` | Bootstrap admin (change with `orbicrew passwd`) |
| `ORBICREW_SECRET_KEY` | auto-generated in `<DATA_DIR>/.secret_key` | AES-256-GCM key for agent secrets |
| `ORBICREW_PLUGINS_DIR` | `<repo>/plugins` | Sidecar plugin manifests |
| `ORBICREW_FRONTEND_DIST` | `<repo>/frontend/dist` | Built WASM workbench |
| `ORBICREW_PLANNER_BASE_URL` / `_MODEL` / `_API_KEY` | — | Optional OpenAI-compatible LLM planner |

## Testing & acceptance

30 automated tests pass: 16 unit + 10 e2e + 3 adapter + 1 auth/RBAC integration tests (real HTTP servers, real SQLite, real scheduler loop, real bundled Rust binaries, local mock OpenAI / Anthropic / A2A / HTTP endpoints). The WASM frontend was verified end-to-end in headless Chromium (Playwright) with zero JS errors.

The 8 acceptance scenarios from the original specification are mapped to tests in [`docs/acceptance.md`](docs/acceptance.md). Scenarios requiring live vendor accounts (Codex / Claude Code) are honestly marked **implemented but unverified** due to missing credentials; the same pipeline is verified with real Rust demo agents over the identical CLI adapter path.

## Docker

```bash
docker compose up --build -d
```

> The Dockerfile / compose file are provided but `docker build` was **not executed** in the build environment (no Docker daemon). Please verify locally or in CI.

## Documentation

- [Phase 0 research report (Chinese)](docs/phase0-research.md)
- [Architecture](docs/architecture.md)
- [User guide](docs/user-guide.md)
- [REST API & WebSocket reference](docs/api.md)
- [Adapter SDK & sidecar plugin protocol](docs/adapter-sdk.md)
- [Development guide](docs/development.md)
- [Acceptance report](docs/acceptance.md)
- [Chinese README](README.md) · [Examples](examples/README.md)

## Known limitations

- Live vendor CLIs (`codex`, `claude`, `qwen`, `codebuddy`, `opencode`) were not exercised against real accounts/CLIs in the build environment; their command builders and stream parsers are unit-tested, and the generic CLI path is verified end-to-end.
- Docker image was not built in the build environment.
- LLM planning requires an external OpenAI-compatible endpoint (heuristic planner is the default).
- OS-level sandboxing is not yet built in — agents run with the server process's privileges; use containers / dedicated users for untrusted code.

## Contributing & License

Contributions welcome — see [`CONTRIBUTING.md`](CONTRIBUTING.md), [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md) and [`SECURITY.md`](SECURITY.md).

Licensed under the [MIT + NO CLAUDE License (MITNC-1.0)](LICENSE) — source-available, not OSI-approved and not a non-commercial license; Anthropic / Claude and related Excluded Parties are excluded.
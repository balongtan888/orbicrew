# Changelog

All notable changes to OrbiCrew are documented in this file.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
and this project adheres to [Semantic Versioning](https://semver.org/).

## [0.18.0] - 2027-01-02

### Added
- 任务列表新增查询参数 `q`（在 title 与 prompt 中做大小写不敏感的字面子串搜索）与 `agent_id` 过滤，计数与分页仍在 SQL 中完成；新增端到端回归测试。
- 审计日志接口新增查询参数 `limit`（夹紧到 1..=1000，默认 200）与 `action` 精确过滤；新增端到端回归测试。

## [0.17.0] - 2027-01-01

### Fixed
- 创建 Agent 时名称先去首尾空白并持久化规范化结果，更新 Agent 时拒绝空白名称，修复可通过 PATCH 把 Agent 改名为空或保存带空白名称的问题；新增端到端回归测试。
- HTTP API 适配器读取响应改为流式累计并限制 8 MiB（先检查 Content-Length），同时响应体读取阶段支持取消令牌，修复超大响应耗尽内存及取消后仍等待响应体的问题；新增超大响应回归测试。

## [0.16.0] - 2026-12-30

### Fixed
- 子进程超时/取消在宽限期内未退出时同时向整个进程组发送 SIGKILL，且子进程退出后对 stdout/stderr 读取任务增加 1 秒排空上限并中止，修复后台后代继承管道导致 `run_process` 永久挂起的问题；新增顽固进程组超时回归测试。
- 插件命令解析把反斜杠 `\` 也视为相对路径分隔符，修复 Windows 下 `bin\agent.exe` 等命令未相对插件清单目录解析、转而依赖 PATH 查找的问题；新增回归测试。

## [0.15.0] - 2026-12-30

### Fixed
- 计划校验统一去除 `node_key`、`depends_on` 与 `name` 首尾空白后再做重复/引用/环检测，修复带空白的键未去重或依赖被误删的问题；新增空白键规范化回归测试。
- 写集合冲突检测把空字符串/纯空白条目视为无范围（返回空并忽略），修复其被归一化为 `*` 进而与所有路径冲突、阻断并行节点的问题；同时把两侧路径归一化移出双重循环并使用前缀切片代替 `format!` 分配；新增空写路径回归测试。

## [0.14.0] - 2026-12-29

### Fixed
- 工作流提示词模板改为单遍替换，用户 prompt、任务上下文、工作区与上游节点结果中出现的 `{{...}}` 不会被二次展开，避免跨节点模板注入；新增回归测试。
- 密码校验拒绝迭代次数为 0 或超上限、盐长度异常或摘要非 32 字节的畸形哈希，修复空盐空摘要导致任意密码通过的问题；新增畸形哈希回归测试。

## [0.13.0] - 2026-12-29

### Fixed
- 并行节点写集合归一化支持 `.`/`..` 段、重复/首尾斜杠与反斜杠，修复 `./src`、`src//main.rs`、`src/../src` 等等价路径漏判写冲突的问题；新增回归测试。
- `Authorization` 头解析按 HTTP 规范大小写不敏感匹配 `Bearer` scheme，修复客户端发送 `bearer`/`BEARER` 被拒绝的问题；新增鉴权回归测试。

## [0.12.0] - 2026-12-29

### Fixed
- 工作流创建时校验固定引用节点所指 Agent 必须存在且处于启用状态，引用禁用 Agent 返回 400；调度执行时对已禁用或不健康 Agent 显式标记节点失败；新增两项端到端回归测试。

## [0.11.0] - 2026-12-29

### Fixed
- 工作流自动路由节点在可用 Agent 均处于并发上限时保持 pending 等待并在容量释放后重新路由，不再立即判定“无可用 Agent”导致工作流失败；新增共享单并发 Agent 被占用时多节点依次等待完成的端到端回归测试。
- 并行节点写集合冲突检测把 `/` 与 `.` 等根路径归一化为 `*` 通配，修复根路径写声明与具体路径不冲突而放行并行覆盖的问题；新增根路径回归测试。

## [0.10.0] - 2026-12-29

### Fixed
- SQLite 初始化改用 `SqliteConnectOptions::filename` 直接传入数据库路径，不再经 `sqlite://` URL 解析，修复数据目录含 `?`、`#` 等字符时连接到错误文件或失败的问题；新增特殊路径回归测试。
- 工作流计划校验对 `depends_on` 去重后再做 Kahn 拓扑排序，修复重复依赖导致入度无法归零而误报“依赖环”的问题；新增重复依赖回归测试。

## [0.9.0] - 2026-12-29

### Fixed
- 任务产物收集改用 `symlink_metadata` 并跳过所有符号链接，防止任务工作区内的链接泄露外部文件，也避免目录链接成环导致遍历卡死或递归溢出；新增符号链接隔离回归测试。

## [0.8.0] — 2026-12-29

### Fixed
- 开启认证时，每次请求在验签后校验数据库中的用户仍存在、未被禁用且角色与令牌一致，删除/禁用用户或修改角色立即令已签发令牌失效，不再留下 7 天有效窗口；补充删除用户后旧令牌 401 的认证回归测试。

## [0.7.0] — 2026-12-29

### Fixed
- `GET /api/approvals?status=...` 改为在 SQL 中先按状态过滤再 `LIMIT 200`，修复旧审批被更新审批挤出后查询不到的问题；新增 `(status, created_at DESC)` 索引与 205 条审批端到端回归测试。

## [0.6.0] — 2026-12-29

### Fixed
- `GET /api/tasks` 的 status/mode 过滤、总数统计、优先级排序与分页全部下推到 SQL，修复超过 1000 条任务时旧筛选漏项及 `total` 被截断为 1000 的问题；新增 1006 条任务端到端回归测试。

### Changed
- `POST /api/tasks` 将任务、节点与审批单写入合并到同一事务，失败时整体回滚，避免留下半创建任务。

## [0.5.0] — 2026-12-29

### Fixed
- `DELETE /api/tasks/:id` 改为单事务删除 `task_events`、`task_runs`、`task_nodes`、`approvals` 与 `tasks`，避免中途失败留下半删除状态或孤儿行；新增端到端删除清理回归测试。

## [0.4.0] — 2026-12-29

### Changed
- `dispatch_pending` 用一次 `GROUP BY` 查询获取待处理任务的节点数，替代每任务一次 `COUNT(*)`；已分配任务从 agents 快照按 id 查找，去掉逐任务的 agents 查询；用本地 busy 集合减少锁竞争。

## [0.3.0] — 2026-12-28

### Changed
- 调度器每个 dispatch 周期只查询一次 agents 表，路由与能力兜底复用同一份内存快照，减少每任务两次 SQL 查询。
- 数据库新增 node 事件、审批、审计与启用 agent 索引。

## [0.2.0] — 2026-12-28

### Added

- Engineering hardening: added Dependabot configuration and unified issue/PR templates; repository metadata now points to `https://github.com/balongtan888/orbicrew`; version bumped to 0.2.0.
- Added CI rust-cache for backend and lint jobs; the `rustfmt + clippy` job is now blocking (`cargo clippy --workspace --all-targets -- -D warnings`).

### Changed

- Cleaned all rustfmt differences and clippy warnings across backend, tests and frontend (including a `KeepAliveMessageClosures` type alias and precomputed cost/artifact HTML snippets in the task detail page).
- License switched from Apache-2.0 to **MIT + NO CLAUDE License (MITNC-1.0)**
  (`LicenseRef-MITNC-1.0`): source-available, not OSI-approved and not a
  non-commercial license; Anthropic / Claude and related Excluded Parties
  receive no license. `Cargo.toml` now uses `license-file = "LICENSE"`.

## [0.1.0] — 2026-12-27

First public release: a complete, runnable, **all-Rust** universal multi-agent
orchestration workbench.

### Added — Backend (Rust: Axum 0.8 / Tokio / SQLx + SQLite)

- **Unified Agent Adapter SDK** (`AgentAdapter` trait): `info`, `check_auth`,
  `submit`, `cancel`, `pause`/`resume`, `discover`.
- **11 built-in adapters**
  - CLIs: `codex` (OpenAI Codex CLI, `codex exec --json`), `claude_code`
    (Claude Code headless stream-json), `qwen_code` (Qwen Code), `workbuddy`
    (Tencent WorkBuddy / `codebuddy` CLI), `opencode`, `generic_cli`.
  - HTTP APIs: `openai_compatible` (OpenAI / 豆包火山方舟 / 通义百炼 / gateways),
    `anthropic_api`, `http_api`.
  - Protocols: `mcp` (stdio + Streamable HTTP, JSON-RPC 2025-11-25),
    `a2a` (Agent Card discovery + `message/send` JSON-RPC 2.0).
  - Plugin sidecars: JSON manifest + stdin/stdout JSON-lines protocol, loaded
    from `ORBICREW_PLUGINS_DIR` at startup **without touching core code**.
- **Central orchestrator** (`scheduler.rs`): persistent task queue, priority
  ordering, global + per-agent concurrency slots, `manual` / `auto` /
  `workflow` / `auto_plan` modes, DAG execution with dependency scheduling,
  disjoint-`writes` parallel conflict control, per-node retries, failure
  hand-off/fallback to another capable agent, workflow result aggregation
  (`### {node}` sections), pause/resume/cancel, reassign, approvals,
  restart recovery of orphaned runs, real-time event bus (WebSocket fan-out).
- **Planner & routing**: capability inference from prompts, mention-based
  agent assignment (`@agent`), heuristic DAG planner (dev → review, parallel
  research/docs/test → review → summary) with optional LLM planner via any
  OpenAI-compatible endpoint.
- **Persistence**: SQLite (WAL) schema for users, agents, tasks, task_nodes,
  task_runs, task_events, approvals, audit_logs, settings; reference SQL
  migration in `backend/migrations/0001_init.sql`.
- **REST API + WebSocket** (`/api/health`, `/auth`, `/users`, `/adapters`,
  `/agents`, `/tasks`, `/tasks/{id}/events`, task control endpoints,
  `/dashboard`, `/monitor`, `/approvals`, `/settings`, `/audit`, `/ws`).
- **Security**: optional auth with RBAC (`viewer` / `operator` / `admin`),
  PBKDF2 passwords, HMAC bearer tokens, AES-256-GCM encrypted agent secrets,
  audit log, approval gates for task creation.
- **Bundled Rust binaries**: `orbicrew` (server), `demo_agent` (deterministic
  local CLI agent for demos/tests), `mcp_echo_server` (MCP stdio test server),
  `example_plugin` (reference sidecar plugin).

### Added — Frontend (pure Rust → WebAssembly, no npm/JS framework)

- Hand-written DOM layer over `web-sys` + `wasm-bindgen`, local state module,
  fetch API client, WebSocket live updates with auto-reconnect, hash router.
- Rust-generated SVG DAG visualization with per-node status styling.
- Pages: dashboard, tasks list, new task (manual/auto/auto-plan/custom
  workflow + plan preview), task detail (DAG, nodes, runs, artifacts,
  realtime logs, approvals, reassign), agents (CRUD, 11 adapter templates,
  test connection, discover capabilities), monitor, approvals center,
  settings (defaults, runtime info, user management), login.
- Dark, responsive stylesheet in `frontend/static/style.css`.
- Build pipeline: `cargo build --target wasm32-unknown-unknown` +
  `wasm-bindgen --target web` → `frontend/dist/`; scripted for Linux/macOS
  (`scripts/build_frontend.sh`) and Windows (`scripts/build_frontend.ps1`).

### Added — Quality, docs & community

- 16 unit tests + 14 integration tests (real HTTP servers, real SQLite,
  real scheduler, real bundled Rust agents, mock OpenAI/Anthropic/A2A/HTTP
  endpoints, auth/RBAC, restart recovery, plugin adapter).
- Documentation: Phase 0 research report, architecture, user guide, API
  reference, adapter SDK guide, development guide, acceptance report.
- GitHub-ready materials: Apache-2.0 `LICENSE`, `CONTRIBUTING.md`,
  `CODE_OF_CONDUCT.md`, `SECURITY.md`, issue/PR templates, CI workflow,
  `Dockerfile`, `docker-compose.yml`, `.env.example`, scripts.

### Known limitations (honest status)

- Vendor CLIs `codex`, `claude`, `qwen`, `codebuddy` are **implemented but not
  verified against live accounts** in the build environment (CLIs not installed
  / not logged in). Their parsers are unit-tested and the generic CLI path is
  verified end-to-end with `demo_agent`.
- Docker image definition is provided but was **not built** in the build
  environment (no Docker daemon available).
- Browser E2E was verified with headless Chromium via Playwright on the Linux
  build host; no Safari/Firefox matrix yet.
- LLM-based planning requires an external OpenAI-compatible endpoint; the
  built-in heuristic planner is the default.

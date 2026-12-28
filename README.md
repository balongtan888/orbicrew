# OrbiCrew 多智能体工作台

[![CI](https://github.com/balongtan888/orbicrew/actions/workflows/ci.yml/badge.svg)](https://github.com/balongtan888/orbicrew/actions/workflows/ci.yml)
[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-red.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-1.80%2B-orange)](https://www.rust-lang.org/)
[![Frontend: Rust→WASM](https://img.shields.io/badge/frontend-Rust%20%E2%86%92%20WebAssembly-6f42c1)](frontend/)
[![No npm](https://img.shields.io/badge/npm-not%20required-success)](frontend/Cargo.toml)

**开源 · 统一多智能体控制、调度与协作工作台。** 把 Codex、Claude Code、豆包、通义千问、WorkBuddy、OpenCode、MCP、A2A 以及任意自定义 Agent，统一接入、统一调度、统一协作、统一观测。

> 全程 **Rust**：后端 Axum + Tokio + SQLx(SQLite)；前端 **纯 Rust → WebAssembly**（`wasm-bindgen` / `web-sys` 手写 DOM，**不使用 npm、Node.js 或任何 JS 框架**）。

![OrbiCrew Dashboard](docs/screenshots/dashboard.png)

| 任务详情（DAG / 执行记录 / 实时日志） | 智能体管理（11 种适配器模板） |
| --- | --- |
| ![Task detail](docs/screenshots/task-detail.png) | ![Agents](docs/screenshots/agents.png) |

---

## 目录

- [核心特性](#核心特性)
- [系统架构](#系统架构)
- [快速开始](#快速开始)
- [内置适配器](#内置适配器)
- [调度与协作能力](#调度与协作能力)
- [工作台界面](#工作台界面)
- [配置项](#配置项)
- [安全与权限](#安全与权限)
- [测试与验收](#测试与验收)
- [Docker 部署](#docker-部署)
- [项目结构](#项目结构)
- [当前状态与已知限制](#当前状态与已知限制)
- [参与贡献](#参与贡献)
- [许可证](#许可证)

---

## 核心特性

- 🔌 **统一 Agent 接入层**：11 个内置适配器（6 个 CLI、3 个 HTTP API、MCP、A2A）+ Sidecar 插件协议；插件只需放置 JSON 清单与可执行文件，**无需修改核心调度代码**。
- 🧠 **中央智能调度引擎**：
  - 4 种任务模式：`manual`（指定 Agent）、`auto`（按能力/优先级/健康度自动路由）、`workflow`（自定义 DAG）、`auto_plan`（自动拆解任务并规划工作流）。
  - 任务理解与能力推断、`@agent` 提及指派、启发式 DAG 规划器（可选接入任意 OpenAI 兼容 LLM 规划器）。
  - 全局并发 + 单 Agent 并发槽位控制、优先级队列、持久化任务队列。
  - DAG 依赖调度、**无写冲突的节点并行执行**、节点级重试、失败自动 **fallback / 交接给其他 Agent**、工作流结果自动汇总。
  - 任务暂停 / 恢复 / 取消 / 重试 / 重新指派，人工**审批门禁**（创建前审批）。
  - **重启恢复**：服务重启后自动将中断的运行标记失败并给出原因，可一键重跑或改派。
  - 全链路事件持久化 + WebSocket 实时推送。
- 🤝 **多 Agent 协作**：任务工作区隔离、共享工作空间与产物追踪、`{{nodes.<key>.result}}` 上下游上下文传递、开发→审查→汇总工作流、审批与反馈闭环。
- 🛡️ **安全与权限**：可选认证 + RBAC（`viewer` / `operator` / `admin`）、PBKDF2 密码、HMAC 会话令牌、AES-256-GCM 加密存储 Agent 凭据（API 不回显明文）、审计日志、审批流。
- 🔐 **厂商接入**：Codex、Claude Code、Qwen Code、WorkBuddy、OpenCode、通用 CLI、OpenAI 兼容端点（OpenAI / 火山方舟豆包 / 百炼通义 / 网关）、Anthropic Messages API、通用 HTTP API、MCP、A2A。
- 🖥️ **纯 Rust WASM 工作台**：总览、任务、新建任务（含计划预览与 DAG 预览）、任务详情（流程图、节点、执行记录、产物、实时日志、审批）、智能体管理、运行监控、审批中心、系统设置、登录页；Rust 手写 SVG 拓扑图；暗色响应式界面。
- 🧪 **真实集成测试**：30 个自动化测试（16 单元 + 14 集成），集成测试会启动真实 HTTP 服务、真实 SQLite、真实调度循环、真实 Rust Agent 进程（`demo_agent`、`mcp_echo_server`、`example_plugin`）与本地 Mock 厂商端点。
- 📦 **开箱即用**：一条命令构建前端与后端、一键启动脚本、Dockerfile、docker-compose、CI 工作流、完整文档与 GitHub 社区模板。

---

## 系统架构

```
                     ┌──────────────────────────────────────────────┐
   Browser  ───────▶ │  Rust → WebAssembly Workbench (frontend/)    │
   (no npm)          │  DOM · Router · REST client · WS · SVG DAG   │
                     └───────────────┬──────────────────────────────┘
                                     │ REST /api/*  +  WebSocket /api/ws
                     ┌───────────────▼──────────────────────────────┐
                     │  Axum HTTP server (backend/)                  │
                     │  auth middleware · REST API · WS · static     │
                     └───────────────┬──────────────────────────────┘
        ┌────────────────────────────┼──────────────────────────────┐
        ▼                            ▼                              ▼
┌───────────────┐         ┌──────────────────┐          ┌──────────────────┐
│ Orchestrator  │◀──────▶ │  Planner/Router  │          │  EventBus        │
│ queue · slots │         │  caps · mentions │          │  (broadcast)     │
│ DAG · retry   │         │  heuristic / LLM │          └──────────────────┘
│ fallback ·    │         └──────────────────┘
│ recovery      │
└───────┬───────┘
        │ AgentAdapter trait (AdapterRegistry)
        ├── CLI adapters: codex · claude_code · qwen_code · workbuddy · opencode · generic_cli
        ├── HTTP adapters: openai_compatible · anthropic_api · http_api
        ├── Protocol adapters: mcp (stdio / Streamable HTTP) · a2a (Agent Card + JSON-RPC)
        └── Plugin adapters: sidecar JSON-lines manifests in ORBICREW_PLUGINS_DIR
                     ┌──────────────────────────────────────────────┐
                     │ SQLite (WAL): users · agents · tasks ·        │
                     │ task_nodes · task_runs · task_events ·        │
                     │ approvals · audit_logs · settings             │
                     └──────────────────────────────────────────────┘
```

- **任务工作区**：每个任务拥有独立目录 `<workspace_root>/<task_id>/work`，作为 Agent 的 `cwd`；运行期间新产生/修改的文件自动收集为 `artifacts`。
- **事件流**：每个状态变化写入 `task_events` 表并通过 WebSocket 广播 `{"type":"event","event":{...}}`，前端断线 3 秒自动重连。

---

## 快速开始

### 环境要求

- Rust **stable**（1.80+），已安装 `wasm32-unknown-unknown` target（脚本会自动补装）；`wasm-bindgen-cli` 版本需与 `Cargo.lock` 一致（当前 `0.2.131`，脚本会自动安装）。
- **不需要** Node.js / npm / 数据库服务 / Docker。
- Linux / macOS 使用 Bash 脚本；Windows 可使用 PowerShell 构建前端 + 同样的 Cargo 命令。

### 一键构建与启动（Linux / macOS）

```bash
git clone https://github.com/balongtan888/orbicrew.git
cd orbicrew

./scripts/build.sh      # 构建 Rust→WASM 前端 + Release 后端二进制
./scripts/start.sh      # 启动服务，默认 http://127.0.0.1:8000
```

或者直接 `./scripts/start.sh`（缺少构建产物时会自动先构建）。

Windows PowerShell（构建前端）：

```powershell
cd orbicrew
.\scripts\build_frontend.ps1
cargo build --release --bins -p orbicrew-server
.\target\release\orbicrew.exe
```

### 首次使用（3 分钟）

1. 打开 `http://127.0.0.1:8000`。
2. 进入 **智能体 → 添加智能体**：
   - 选择适配器模板（如 `generic_cli`、`codex`、`claude_code`、`openai_compatible`、`mcp`…）；
   - 若想零配置体验，直接使用仓库自带的确定性演示 Agent：
     ```json
     {"command": "/绝对路径/orbicrew/target/release/demo_agent", "args": ["--mode", "echo", "{{prompt}}"]}
     ```
     能力标签填 `code,review,writing,research,analysis,general`。
3. 点击 **测试连接** 确认健康状态。
4. 进入 **新建任务**：输入目标 → 选择 `手动指定` / `自动路由` / `智能规划` / `自定义工作流` → 创建。
5. 在任务详情页查看 DAG、执行记录、产物与实时日志；在总览页查看统计、实时事件与系统资源。

### 用 curl 验证（无界面）

```bash
# 健康检查
curl -s http://127.0.0.1:8000/api/health

# 注册一个 generic_cli 智能体（demo_agent）
curl -s -X POST http://127.0.0.1:8000/api/agents -H 'Content-Type: application/json' -d '{
  "name": "Demo Agent",
  "vendor": "OrbiCrew",
  "adapter_type": "generic_cli",
  "config": {"command": "'"$PWD"'/target/release/demo_agent", "args": ["--mode", "echo", "{{prompt}}"]},
  "capabilities": ["code", "review", "writing", "general"],
  "concurrency_limit": 2,
  "priority": 8
}'

# 创建任务（替换 <AGENT_ID>）
curl -s -X POST http://127.0.0.1:8000/api/tasks -H 'Content-Type: application/json' -d '{
  "title": "Hello OrbiCrew",
  "prompt": "请用一句话介绍 OrbiCrew",
  "mode": "manual",
  "agent_id": "<AGENT_ID>"
}'

# 查询任务 / 事件 / 总览
curl -s http://127.0.0.1:8000/api/tasks/<TASK_ID>
curl -s "http://127.0.0.1:8000/api/tasks/<TASK_ID>/events"
curl -s http://127.0.0.1:8000/api/dashboard
```

更多示例见 [`examples/README.md`](examples/README.md)（Sidecar 插件、OpenAI 兼容端点、MCP、A2A、自定义工作流）。

### 命令行参数

```text
orbicrew                       启动服务
orbicrew passwd <user> <pw>    创建或重置本地用户密码（如 admin）
orbicrew --version             输出版本号
orbicrew --help                输出帮助
```

---

## 内置适配器

| 适配器类型 | 名称 | 接入方式 | 状态 |
| --- | --- | --- | --- |
| `codex` | OpenAI Codex CLI | `codex exec --json` 官方 JSONL 事件流 | 已实现；解析器有单元测试；**未用真实登录账号验证** |
| `claude_code` | Anthropic Claude Code | `claude -p --output-format stream-json` | 已实现；解析器有单元测试；**未用真实登录账号验证** |
| `qwen_code` | 阿里通义 Qwen Code CLI | `qwen -p "..."` | 已实现；**未安装 CLI 未验证** |
| `workbuddy` | 腾讯 WorkBuddy (`codebuddy` CLI) | `codebuddy -p "..."` | 已实现；**未安装 CLI 未验证** |
| `opencode` | OpenCode CLI | `opencode run <prompt> --format json` | 已实现；本机有 CLI 但**未登录验证** |
| `generic_cli` | 通用 CLI Agent | 任意可执行文件，参数模板或 stdin | ✅ 已测试（真实子进程端到端） |
| `openai_compatible` | OpenAI 兼容 Chat Completions | OpenAI / 火山方舟豆包 / 百炼通义 / 任意网关 | ✅ 已测试（本地 Mock HTTP 端点） |
| `anthropic_api` | Anthropic Messages API | `POST /v1/messages` | ✅ 已测试（本地 Mock HTTP 端点） |
| `http_api` | 通用 HTTP API | 自定义 URL / 方法 / Body 模板 / JSON 路径提取 | ✅ 已测试（本地 Mock HTTP 端点） |
| `mcp` | MCP Tool Agent | stdio 子进程或 Streamable HTTP，JSON-RPC 2.0（initialize → tools/list → tools/call） | ✅ 已测试（真实 `mcp_echo_server` 子进程） |
| `a2a` | A2A Agent | Agent Card 发现 + `message/send` JSON-RPC 2.0 | ✅ 已测试（本地 Mock A2A 服务） |
| 插件（manifest 定义） | Sidecar Plugin | JSON 清单 + stdin/stdout JSON 行协议 | ✅ 已测试（真实 `example_plugin` 子进程，无需改核心代码） |

> 所有厂商适配器统一实现 `AgentAdapter` trait；凭据存放在 `secrets` 字段（AES-256-GCM 加密，API 不回显明文）。本仓库**不包含任何 API Key**，也不内置任何商业接口调用。

---

## 调度与协作能力

### 任务模式

| 模式 | 说明 |
| --- | --- |
| `manual` | 固定由指定 Agent 执行（可携带能力要求仅作记录） |
| `auto` | 按提示推断或显式指定能力标签，在健康、空闲、未禁用的 Agent 中按 **能力匹配 → 优先级 → 并发槽位** 选择；失败时优先 **fallback** 给其他合格 Agent，否则按重试次数重试 |
| `workflow` | 使用 `nodes` 定义 DAG（也可留空走自动规划）：`depends_on` 依赖、`required_capabilities` 路由、`writes` 写范围冲突控制、节点级重试与 fallback |
| `auto_plan` | 调用内置启发式规划器（或已配置的 LLM 规划器）自动拆分节点并生成工作流 |

### 工作流节点字段

```json
{
  "node_key": "review",
  "name": "代码审查",
  "prompt": "请审查以下结果：\n{{nodes.dev.result}}",
  "agent_id": null,
  "required_capabilities": ["review"],
  "depends_on": ["dev"],
  "writes": ["review/"],
  "max_retries": 1
}
```

- 提示词模板变量：`{{prompt}}`、`{{task_id}}`、`{{context}}`、`{{workspace}}`、`{{nodes.<node_key>.result}}`。
- **并行**：无依赖关系的节点会同时启动；若两个运行中节点的 `writes` 冲突（完全相等、包含关系或 `*`）则自动串行。
- **汇总**：全部节点完成后，任务结果按节点顺序聚合为 `### {节点名}\n\n{结果}`；任一节点失败则任务失败并保留错误。
- **审查反馈**：`review` 节点通过 `{{nodes.dev.result}}` 读取开发结果；工作流聚合结果回写任务 Result 并可在工作台复制/回溯。

### 状态机

- 任务：`waiting_approval → pending → running ⇄ paused → completed | failed | cancelled`
- 节点：`pending → running → completed | failed | cancelled`（`skipped` 预留）
- 运行记录（run）：记录每次尝试的 Agent、适配器、退出码、耗时、成本、Tokens、错误、产物与结果摘要。
- 重启恢复：`running` 的任务/节点/运行会被标记为 `failed`（`interrupted by server restart — retry to run again`），可重试或改派。

---

## 工作台界面

- **总览**：任务统计、最近任务、实时事件流（WebSocket 动态刷新）、使用统计、系统资源（CPU/内存/负载）、快捷入口。
- **任务**：按状态筛选、取消/暂停/恢复/重试/审批/删除。
- **新建任务**：4 种模式、智能体选择、能力标签、超时/重试/审批开关、示例提示、自定义工作流 JSON 模板、**生成执行计划预览**。
- **任务详情**：状态与操作区、审批横幅、执行结果、原始任务描述、**SVG DAG 流程图**、节点卡片（Agent/尝试/耗时/路由原因/错误/结果/产物）、任务信息、执行记录表、实时日志面板（增量拉取 + WS 推送）。
- **智能体**：卡片（状态、能力、并发、优先级、健康信息、统计、加密凭据键）、添加/编辑（11 种适配器 JSON 模板）、测试连接、发现能力、启用/禁用、删除。
- **监控**：活动任务、实时事件、智能体负载、系统资源。
- **审批**：待处理 / 已处理审批卡片，批准 / 拒绝。
- **设置**：默认超时/重试/自动路由/全局并发、运行时信息、用户管理（认证开启时）。
- **登录**：认证开启时的令牌登录页。

前端完全由 Rust 编译为 WASM：`frontend/src/{lib,dom,api,state,ws,router,dag}.rs` + `frontend/src/pages/*.rs` + 静态 `index.html` / `style.css`。

---

## 配置项

通过环境变量配置（参见 [`.env.example`](.env.example)）：

| 变量 | 默认值 | 说明 |
| --- | --- | --- |
| `ORBICREW_DATA_DIR` | `./data` | 数据目录：SQLite、密钥文件、任务工作区 |
| `DATABASE_URL` | `sqlite://<DATA_DIR>/orbicrew.db` | SQLite 连接串 |
| `ORBICREW_WORKSPACE_ROOT` | `<DATA_DIR>/workspaces` | 任务工作区根目录 |
| `ORBICREW_PLUGINS_DIR` | `<仓库>/plugins` | Sidecar 插件清单目录（`*.json`） |
| `ORBICREW_FRONTEND_DIST` | `<仓库>/frontend/dist` | WASM 工作台静态资源目录 |
| `ORBICREW_HOST` / `ORBICREW_PORT` | `0.0.0.0` / `8000` | HTTP 监听地址 |
| `ORBICREW_AUTH_ENABLED` | `false` | 是否启用认证与 RBAC |
| `ORBICREW_ADMIN_USER` / `ORBICREW_ADMIN_PASSWORD` | `admin` / `orbicrew` | 首次启动种子管理员（启用认证时） |
| `ORBICREW_SECRET_KEY` | 自动生成 `<DATA_DIR>/.secret_key` | 加密 Agent 凭据的主密钥（AES-256-GCM） |
| `ORBICREW_DEFAULT_TIMEOUT` | `600` | 默认任务超时（秒，可在设置页修改） |
| `ORBICREW_DEFAULT_RETRIES` | `1` | 默认最大重试次数（可在设置页修改） |
| `ORBICREW_PLANNER_BASE_URL` / `_MODEL` / `_API_KEY` | 无 | 可选 LLM 规划器（OpenAI 兼容接口）；未配置时用启发式规划器 |
| `RUST_LOG` | `orbicrew_server=info,tower_http=warn` | tracing 日志过滤 |

运行时可在 **系统设置** 页调整：`default_timeout_sec`、`default_max_retries`、`auto_route_enabled`、`max_global_concurrency`。

---

## 安全与权限

- 认证默认**关闭**（本地单用户便捷使用）；对外部署请设置 `ORBICREW_AUTH_ENABLED=true`，并用 `orbicrew passwd admin <新密码>` 修改默认管理员密码。
- 角色权限：
  - `viewer`：只读（GET）。
  - `operator`：可创建/控制任务、管理智能体。
  - `admin`：额外可管理用户与修改系统设置。
- 凭据：`secrets` 使用 AES-256-GCM 加密落库；API 仅返回 `secret_keys` 与 `has_secrets`；日志与错误信息不输出明文密钥。
- 审计日志：记录任务创建、审批、智能体创建、设置变更等敏感操作（`/api/audit`）。
- Agent 以服务进程权限运行（CLI 子进程 / MCP 服务 / HTTP 调用 / 插件）。仅注册可信 Agent 与插件；需要强隔离时请在容器或独立用户下运行。详见 [`SECURITY.md`](SECURITY.md)。

---

## 测试与验收

```bash
./scripts/acceptance.sh
# 等价于
cargo test --workspace -- --test-threads=2
```

**当前结果（2026-12-27，本机 Linux x86_64，Rust 1.100.1）：**

| 测试集 | 数量 | 结果 |
| --- | --- | --- |
| 单元测试（`orbicrew-server --lib`） | 16 | ✅ 全部通过 |
| 集成测试 `tests/e2e.rs`（真实 HTTP + SQLite + 调度器 + demo_agent） | 10 | ✅ 全部通过 |
| 集成测试 `tests/adapters.rs`（MCP / OpenAI / Anthropic / A2A / HTTP API / 混合路由） | 3 | ✅ 全部通过 |
| 集成测试 `tests/auth.rs`（认证 + RBAC + 审计） | 1 | ✅ 全部通过 |
| 前端 WASM 构建（`cargo build --release --target wasm32-unknown-unknown` + `wasm-bindgen`） | — | ✅ 成功（`frontend/dist`） |
| 浏览器端到端（Headless Chromium/Playwright：添加 Agent → 测试连接 → 创建任务 → 完成 → 各页面/刷新） | — | ✅ 通过，0 JS 错误 |

**需求 8 项验收对照**（完整证据与日志见 [`docs/acceptance.md`](docs/acceptance.md)）：

| 验收项 | 自动化测试 | 状态 |
| --- | --- | --- |
| 1. 指定 Codex 执行 | 适配器 `codex` 已实现（解析器单元测试）；**真实 Codex 账号未验证**；同类路径用 `generic_cli` + `demo_agent` 真实验证 | ⚠️ 已实现未验证（缺登录）+ ✅ 通用链路已验证 |
| 2. 指定 Claude Code 执行 | 适配器 `claude_code` 已实现（解析器单元测试）；**本机未安装 CLI**；同一工作台查看过程与结果由通用链路验证 | ⚠️ 已实现未验证 + ✅ 工作台已验证 |
| 3. 两个 Agent 并行执行 | `workflow_parallel_nodes_then_dag_aggregation`（两个节点时间区间重叠）+ 并发槽位单元测试 | ✅ |
| 4. 开发 + 审查，审查反馈给开发 | `workflow_dev_review_pipeline_handoff`、`workflow_parallel_nodes_then_dag_aggregation`（`{{nodes.dev.result}}` 注入审查提示词，产物追踪） | ✅ |
| 5. 未指定 Agent 自动路由 | `auto_routing_by_capability_and_priority`、`auto_route_can_pick_protocol_and_cli_agents_by_capability` | ✅ |
| 6. 失败记录原因并按策略重试或交接 | `failure_retry_then_success`（重试）、`failure_handoff_fallback_to_another_agent`（fallback 交接） | ✅ |
| 7. 重启恢复历史与执行记录 | `restart_recovery_marks_interrupted_then_reassign_completes`（新 Orchestrator 恢复中断任务，可改派重跑；配置/历史留存 SQLite） | ✅ |
| 8. 自定义 Adapter 无需修改核心 | `plugin_sidecar_adapter_needs_no_core_changes`（manifest 注册 → 健康检查 → 发现能力 → 执行任务） | ✅ |

---

## Docker 部署

```bash
docker compose up --build -d      # http://localhost:8000
# 或
docker build -t orbicrew:local .
docker run -p 8000:8000 -v orbicrew_data:/data orbicrew:local
```

- 多阶段构建：`rust:1.85-bookworm` 构建 WASM 前端与后端 → `debian:bookworm-slim` 运行（非 root 用户、内置健康检查）。
- 数据卷 `/data`：SQLite 数据库、加密密钥、任务工作区、插件清单目录。
- ⚠️ **说明**：`Dockerfile` 与 `docker-compose.yml` 已提供，但构建环境中没有 Docker 守护进程，**未实际执行 `docker build`**；请在本地或 CI 中验证。

---

## 项目结构

```text
orbicrew/
├── Cargo.toml                    # Cargo workspace（backend + frontend）
├── Cargo.lock
├── backend/
│   ├── Cargo.toml                # orbicrew-server（lib + 4 bins）
│   ├── migrations/0001_init.sql  # 参考 SQL schema（运行时自动幂等建表）
│   ├── src/
│   │   ├── main.rs               # 入口、CLI、优雅关闭
│   │   ├── lib.rs                # Axum Router、静态资源与 API 挂载
│   │   ├── config.rs             # 环境变量配置
│   │   ├── db.rs                 # SQLite 初始化、schema、seed、审计
│   │   ├── models.rs             # 数据模型
│   │   ├── crypto.rs             # AES-GCM / PBKDF2 / HMAC 令牌
│   │   ├── events.rs             # 事件广播总线
│   │   ├── routing.rs            # 能力推断、Agent 选择、写冲突
│   │   ├── planner.rs            # 启发式/LLM 任务规划、DAG 校验
│   │   ├── scheduler.rs          # 中央调度器（队列/槽位/DAG/重试/fallback/恢复）
│   │   ├── state.rs              # AppState
│   │   ├── api/                  # REST + WebSocket + 认证中间件
│   │   ├── adapters/             # Adapter SDK 与 11 个适配器 + 插件加载
│   │   └── bin/                  # demo_agent / example_plugin / mcp_echo_server
│   └── tests/                    # 集成测试（common harness + e2e/adapters/auth）
├── frontend/
│   ├── Cargo.toml                # orbicrew-frontend（cdylib + rlib, wasm-bindgen/web-sys）
│   ├── src/                      # lib/dom/api/state/ws/router/dag + pages/*
│   └── static/                   # index.html、style.css
├── docs/                         # 调研报告、架构、用户手册、API、Adapter SDK、开发、验收
├── examples/                     # Sidecar 插件 manifest 与接入示例（CLI/OpenAI 兼容/MCP/A2A/工作流）
├── scripts/                      # build_frontend.sh/.ps1、build.sh、start.sh、dev.sh、acceptance.sh
├── .github/                      # CI workflow、Issue/PR 模板
├── Dockerfile / docker-compose.yml / .env.example / LICENSE / CHANGELOG.md ...
```

### 文档索引

- [Phase 0 开源项目与厂商接入调研报告](docs/phase0-research.md)
- [架构设计](docs/architecture.md)
- [用户使用手册](docs/user-guide.md)
- [REST API 与 WebSocket 参考](docs/api.md)
- [Agent Adapter 开发指南（SDK 与 Sidecar 插件协议）](docs/adapter-sdk.md)
- [开发者指南](docs/development.md)
- [验收测试报告（真实结果与限制说明）](docs/acceptance.md)
- [English README](README.en.md)

---

## 当前状态与已知限制

**已完成并经过测试**

- 后端全部模块、11 个适配器 + 插件协议、调度引擎、REST/WS API、认证与权限、SQLite 持久化、重启恢复。
- 纯 Rust→WASM 前端全部页面、WASM 打包、真实 Chromium 浏览器端到端验证（0 JS 错误）。
- 30 个自动化测试全部通过；Release 二进制（`orbicrew`、`demo_agent`、`example_plugin`、`mcp_echo_server`）构建成功。

**已实现但未验证（缺少账号 / CLI / 环境）**

- `codex`、`claude_code`、`qwen_code`、`workbuddy`、`opencode` 真实 CLI 端到端：本机 `codex` 未登录、`claude` / `qwen` / `codebuddy` 未安装、无任何厂商 API Key；适配器命令构造与输出解析以单元测试和通用 CLI 链路验证。
- Docker 镜像构建：构建环境无 Docker，未实跑 `docker build`。
- LLM 规划器：需外部 OpenAI 兼容端点，默认使用启发式规划器。

**尚未实现 / 后续路线**

- 浏览器端 Firefox / Safari 兼容性测试矩阵（当前仅 Linux Headless Chromium 验证）。
- OS 级强沙箱（当前依赖进程权限 / 工作区隔离；建议容器化运行）。
- 更多厂商 CLI 的实机回归测试（欢迎在 Issues 中提供登录环境或反馈）。

---

## 参与贡献

欢迎 Issue、Discussion 与 Pull Request！请先阅读 [`CONTRIBUTING.md`](CONTRIBUTING.md) 与 [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md)，安全问题请按 [`SECURITY.md`](SECURITY.md) 私下报告。

如果 OrbiCrew 对你有帮助，欢迎 Star ⭐ 与分享。

## 许可证

[MIT + NO CLAUDE License（MITNC-1.0）](LICENSE) © OrbiCrew Contributors —— 源码可用（Source Available）协议，非 OSI 标准开源、非 Non-Commercial，明确排除 Anthropic / Claude 及相关主体
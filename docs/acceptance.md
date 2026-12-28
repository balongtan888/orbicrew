# 验收测试报告（真实运行结果）

> 运行日期：2026-12-27（UTC+8）
> 环境：Linux x86_64（云主机，2 vCPU / 4 GB RAM，无 Docker），Rust 1.100.1，wasm-bindgen 0.2.131，Headless Chromium + Playwright
> 项目版本：OrbiCrew 0.1.0（全程 Rust）

本报告记录**实际执行过的命令与真实结果**，不做任何虚构。所有测试代码位于 `backend/src/**`（单元测试）与 `backend/tests/**`（集成测试），可随时用 `./scripts/acceptance.sh` 复跑。

---

## 1. 自动化测试总览

执行命令：

```bash
cargo test --workspace -- --test-threads=2
```

结果：

| 测试目标 | 通过 / 总数 | 说明 |
| --- | --- | --- |
| `orbicrew-server` 单元测试（`--lib`） | **16 / 16** | 适配器解析、路由、规划器、加密、写冲突等 |
| `tests/e2e.rs` | **10 / 10** | 启动真实 HTTP 服务 + SQLite + 调度循环 + 真实 Rust `demo_agent` 子进程 |
| `tests/adapters.rs` | **3 / 3** | MCP stdio（真实 `mcp_echo_server`）、OpenAI/Anthropic/A2A/HTTP Mock 端点、混合路由 |
| `tests/auth.rs` | **1 / 1** | 认证 + RBAC + 审计日志 |
| **合计** | **30 / 30 ✅** | 0 失败 |

单元测试（16）：

```
adapters::a2a::tests::extracts_artifact_text ... ok
adapters::a2a::tests::extracts_failed_state ... ok
adapters::claude_code::tests::detects_error_result ... ok
adapters::claude_code::tests::parses_stream_json_events ... ok
adapters::codex::tests::parses_official_jsonl_events ... ok
adapters::codex::tests::parses_error_event ... ok
adapters::http_api::tests::json_path_extracts ... ok
crypto::tests::secrets_roundtrip ... ok
planner::tests::dev_review_plan_assigns_mentions ... ok
planner::tests::parallel_plan_has_three_and_summary ... ok
planner::tests::rejects_cycle ... ok
routing::tests::infers_capabilities ... ok
routing::tests::picks_capability_match_over_priority ... ok
routing::tests::respects_concurrency_and_exclusions ... ok
routing::tests::writes_conflict_works ... ok
crypto::tests::password_and_token ... ok
```

集成测试（14）：

```
tests/e2e.rs
  manual_task_echo_and_dev_artifact ... ok
  auto_routing_by_capability_and_priority ... ok
  workflow_parallel_nodes_then_dag_aggregation ... ok
  workflow_dev_review_pipeline_handoff ... ok
  failure_retry_then_success ... ok
  failure_handoff_fallback_to_another_agent ... ok
  approvals_pause_resume_and_cancel ... ok
  restart_recovery_marks_interrupted_then_reassign_completes ... ok
  realtime_event_bus_publishes_websocket_payloads ... ok
  plugin_sidecar_adapter_needs_no_core_changes ... ok

tests/adapters.rs
  mcp_stdio_adapter_calls_tools ... ok
  vendor_http_protocol_adapters_against_mock_endpoints ... ok
  auto_route_can_pick_protocol_and_cli_agents_by_capability ... ok

tests/auth.rs
  auth_enabled_login_and_rbac ... ok
```

集成测试的真实性说明：每个测试都通过 `backend/tests/common/mod.rs` 启动一个监听 `127.0.0.1:0` 的**真实 Axum 服务器**、独立临时目录中的**真实 SQLite 数据库**、**真实 Tokio 调度循环**，并通过 HTTP API 驱动；Agent 为仓库内编译出的真实二进制（`demo_agent`、`mcp_echo_server`、`example_plugin`）；厂商协议测试使用**本地真实 HTTP Mock 服务**（axum）验证请求/响应、鉴权头与解析。

---

## 2. 需求 8 项验收对照

| # | 验收要求 | 对应自动化测试 | 结果 | 真实证据 / 说明 |
| --- | --- | --- | --- | --- |
| 1 | 指定 Codex 执行 | `adapters::codex::tests::*`（解析器单测）+ `manual_task_echo_and_dev_artifact`（同一 CLI 适配器路径，真实子进程） | ⚠️ 已实现未验证（缺 Codex 登录）+ ✅ 通用链路已验证 | 本机 `codex` CLI 0.139.0 存在但**未登录**，无凭据无法真实调用；`codex exec --json` 命令构造与官方 JSONL 事件解析通过单元测试；`generic_cli` 真实子进程端到端通过（手动指定 Agent → 执行 → 结果/事件/产物） |
| 2 | 指定 Claude Code 执行 | `adapters::claude_code::tests::*` + `manual_task_echo_and_dev_artifact`（工作台查看过程与结果） | ⚠️ 已实现未验证（CLI 未安装）+ ✅ 工作台已验证 | 本机未安装 `claude` CLI；`claude -p --output-format stream-json` 适配器已实现并有解析单测；工作台任务详情页（DAG、执行记录、实时日志、结果）经真实浏览器验证 |
| 3 | 两个 Agent 并行执行不同任务 | `workflow_parallel_nodes_then_dag_aggregation` | ✅ 通过 | 两个无依赖节点（dev、docs，`writes` 不冲突）同一时间区间重叠执行（断言 `dev_start < docs_end && docs_start < dev_end`，各 sleep 700ms）；另有 Agent 并发槽位单元测试 `respects_concurrency_and_exclusions` |
| 4 | Codex 开发 + Claude Code 审查，审查结果反馈给开发 | `workflow_dev_review_pipeline_handoff`、`workflow_parallel_nodes_then_dag_aggregation` | ✅ 通过 | 工作流节点 `review` 提示词含 `{{nodes.dev.result}}`，审查节点实际收到开发输出（断言审查结果包含 `[dev]` 与「代码审查结论：通过（LGTM）」）；dev 节点写入工作区的 `demo_output_*.md` 被追踪为任务 `artifacts`；任务结果为 `### 节点名` 分节聚合 |
| 5 | 未指定 Agent 的任务自动路由 | `auto_routing_by_capability_and_priority`、`auto_route_can_pick_protocol_and_cli_agents_by_capability` | ✅ 通过 | 提示词「请做代码审查…」推断 `review` 能力并路由到优先级最高的 Reviewer；显式 `required_capabilities:["writing"]` 路由到 Writer；混合 CLI + A2A 场景中调研类提示词自动路由到 A2A Agent 并成功执行 |
| 6 | Agent 失败：记录原因并按策略重试或交接其他 Agent | `failure_retry_then_success`、`failure_handoff_fallback_to_another_agent` | ✅ 通过 | ① `demo_agent --mode fail-once`：首次退出码 3 失败 → 记录 `task.retrying` → 第二次成功，`attempt>=2`，runs 为 `failed(exit 3)` + `completed`；② 失败 Agent（高优先级）自动 **fallback** 给另一合格 Agent，事件含 `task.fallback`，`tried_agents` 记录两者，最终由 Good 完成 |
| 7 | 关闭并重启 OrbiCrew，历史任务/配置/执行记录恢复 | `restart_recovery_marks_interrupted_then_reassign_completes` + 浏览器刷新验证 | ✅ 通过 | 运行中任务在**新的 Orchestrator 实例**启动（模拟重启）后自动标记为 `failed`，错误为 `interrupted by server restart — retry to run again`；随后 `POST /api/tasks/{id}/reassign` 改派健康 Agent 并自动重跑完成；SQLite 持久化配置/历史；真实浏览器刷新后任务列表仍显示 1 条记录 |
| 8 | 新增自定义 Adapter 无需修改核心调度引擎 | `plugin_sidecar_adapter_needs_no_core_changes` | ✅ 通过 | 在插件目录写入 `example_sidecar.json` 清单 → 启动后 `/api/adapters` 自动出现 `example_sidecar` → 测试连接 `healthy` → `discover` 返回 `plugin:echo`/`plugin:summary` → 手动任务成功执行并产出 `[sidecar] processed: … example_plugin` 结果与实时 log 事件；**未改动或重新编译核心调度代码** |

> 另有覆盖项：`approvals_pause_resume_and_cancel` 验证审批（批准后执行、拒绝后取消）、单并发排队任务的暂停/恢复、运行中任务取消防 `task.cancelled` 事件；`vendor_http_protocol_adapters_against_mock_endpoints` 验证 OpenAI 兼容 / Anthropic / A2A / HTTP API 四类 HTTP 适配器的真实网络请求、凭据加密不回显与 Token 统计；`auth_enabled_login_and_rbac` 验证 401/403/200 权限矩阵与审计日志。

---

## 3. 真实浏览器端到端验证（前端 Rust→WASM）

**构建**：

```bash
./scripts/build_frontend.sh
# cargo build -p orbicrew-frontend --release --target wasm32-unknown-unknown
# wasm-bindgen --target web --out-dir frontend/dist --out-name orbicrew_frontend ...
```

产物（`frontend/dist/`）：`index.html`、`style.css`、`orbicrew_frontend.js`（34 KB）、`orbicrew_frontend_bg.wasm`（658 KB）。

**验证方式**：启动 `target/release/orbicrew`（`ORBICREW_DATA_DIR=/tmp/orbicrew-release`，`ORBICREW_PORT=18124`），使用 Playwright 驱动 Headless Chromium（`/usr/local/bin/chromium`）执行：

1. 打开首页 → 等待 WASM 启动、侧边栏 7 个导航项渲染、总览标题「工作台总览」。
2. 进入「智能体」→ 点击「添加智能体」→ 填写表单（名称、适配器 `generic_cli`、配置 JSON、能力标签、并发 2、优先级 8）→ 保存 → 出现智能体卡片 `Demo Rust Agent`。
3. 点击「测试连接」→ toast 显示 `连接测试 · 健康：…/demo_agent found`。
4. 进入「新建任务」→ 填写标题/提示词 → 选择「手动指定」→ 选择 Demo Rust Agent → 点击「创建任务」。
5. 跳转任务详情 → 显示标题、状态徽章「已完成」、结果 `[demo_agent] echo: 请用一句话介绍 OrbiCrew`、执行记录、实时日志。
6. 返回任务列表（1 条）、总览（统计 `1 / 0 / 1 / 0`）；依次打开监控、审批、设置页面均正常渲染。
7. 刷新页面（`goto /#/tasks`）→ 任务列表仍显示 1 条（启动路径 + 数据持久化正常）。

**结果**：

```
nav items: 7
h1: 工作台总览
agent cards: 1 | Demo Rust Agent
toast(test): 连接测试 · 健康：`…/target/debug/demo_agent` found
mode options: ['自动路由 — 按能力与健康度自动选择最合适 Agent', '手动指定 — 固定由某个 Agent 执行', '智能规划 — 自动拆解为多 Agent 工作流（DAG）', '自定义工作流 — 使用下方 JSON 定义节点']
detail title: UI 浏览器端到端验证 | status: 已完成
result: [demo_agent] echo: 请用一句话介绍 OrbiCrew
monitor h1: 运行监控
approvals h1: 审批中心
settings h1: 系统设置
after reload rows: 1
JS ERRORS: none
```

同一脚本在调试构建与 **Release 构建**上均通过，浏览器控制台 **0 个 JS 错误**；侧边栏显示「实时连接正常」（WebSocket 已连接）。截图见 `docs/screenshots/`。

---

## 4. Release 构建产物

```bash
cargo build --release --bins -p orbicrew-server
```

| 二进制 | 大小 | 用途 |
| --- | --- | --- |
| `target/release/orbicrew` | 14 MB | 主服务（API + 调度器 + 静态工作台） |
| `target/release/demo_agent` | 468 KB | 确定性本地 CLI 演示/测试 Agent（echo/dev/review/research/write/sleep/fail/fail-once） |
| `target/release/example_plugin` | 604 KB | Sidecar 插件参考实现 |
| `target/release/mcp_echo_server` | 627 KB | MCP stdio JSON-RPC 测试服务（echo/upper/slow） |
| `frontend/dist/orbicrew_frontend_bg.wasm` | 658 KB | 纯 Rust 编译的工作台前端 |

快速冒烟（Release 二进制）：

```
GET /api/health → {"service":"orbicrew","status":"ok","uptime_sec":1,"version":"0.1.0"}
GET /            → 200（index.html）
GET /orbicrew_frontend_bg.wasm → 200
```

---

## 5. 未验证项与如实说明（受环境限制）

| 项目 | 原因 | 已做的替代验证 |
| --- | --- | --- |
| Codex 真实执行 | 本机 `codex` CLI 存在但**未登录**，无账号凭据 | 命令构造 + 官方 JSONL 解析单测；同路径 `generic_cli` 真实子进程端到端 |
| Claude Code 真实执行 | 本机**未安装** `claude` CLI | stream-json 解析单测（含 error 事件）；工作台链路端到端 |
| Qwen Code / WorkBuddy 真实执行 | CLI 未安装、无账号 | 适配器实现 + 通用 CLI 路径验证 |
| OpenCode 真实执行 | CLI 已装（1.4.6）但未登录 | 通用 CLI 路径验证 |
| 豆包 / 通义 / OpenAI / Anthropic 真实 API | 无任何厂商 API Key，且不应未经授权调用商业接口 | 本地 Mock HTTP 端点真实网络请求验证（请求形状、Bearer/x-api-key 头、响应解析、Token 统计） |
| Docker 构建 | 本机无 Docker 守护进程 | `Dockerfile`/`docker-compose.yml` 静态审查；脚本与构建步骤与本地已验证步骤一致 |
| Firefox / Safari 浏览器 | 本机仅提供 Chromium | Chromium Headless 全流程 0 JS 错误 |
| LLM 规划器 | 无外部 OpenAI 兼容端点 | 内置启发式规划器与 DAG 校验单元测试；`preview_plan` API 可用 |

---

## 6. 复跑指引

```bash
# 1) 全部自动化测试（约 10 秒）
./scripts/acceptance.sh

# 2) 构建并启动服务
./scripts/build.sh
ORBICREW_PORT=8000 ./scripts/start.sh

# 3) 浏览器访问
#    http://127.0.0.1:8000
#    按 README「首次使用（3 分钟）」添加 demo_agent 并创建任务

# 4) 查看实时事件（可选）
curl -N "http://127.0.0.1:8000/api/ws"   # WebSocket 端点，建议用浏览器 DevTools 或 ws 客户端
```
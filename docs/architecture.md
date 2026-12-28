# 架构设计

OrbiCrew 是一个**单二进制、单进程、零外部服务依赖**的多智能体控制平面：Rust 后端（Axum + Tokio + SQLx/SQLite）内嵌调度器与事件总线，同时托管纯 Rust 编译的 WebAssembly 工作台。本文档描述实际代码结构（`backend/src`、`frontend/src`）中的关键设计。

---

## 1. 总览

```
┌────────────────────────────────────────────────────────────────────────┐
│ Browser (Rust → WASM, frontend/)                                       │
│   dom.rs · api.rs · state.rs · ws.rs · router.rs · dag.rs · pages/*    │
└───────────────┬────────────────────────────────────┬───────────────────┘
                │ fetch /api/* (Bearer token)        │ WebSocket /api/ws?token=
┌───────────────▼────────────────────────────────────▼───────────────────┐
│ Axum Router (backend/src/lib.rs)                                       │
│   CORS · TraceLayer · auth_mw (RBAC) · nest("/api") · ServeDir(dist)   │
│   api/{auth,agents,tasks,misc,ws}.rs                                   │
└───────────────┬────────────────────────────────────────────────────────┘
                │
┌───────────────▼───────────────┐   ┌─────────────────┐   ┌──────────────┐
│ Orchestrator (scheduler.rs)   │──▶│ EventBus        │──▶│ /api/ws      │
│  queue · slots · DAG · retry  │   │ broadcast 2048  │   └──────────────┘
│  fallback · approvals · recov │   └─────────────────┘
└───────┬───────────┬───────────┘
        │           │
        │           ▼
        │   ┌──────────────────────────────────────────────┐
        │   │ Planner & Router (planner.rs, routing.rs)    │
        │   │ capability inference · mentions · heuristic  │
        │   │ DAG planner · optional LLM planner           │
        │   └──────────────────────────────────────────────┘
        ▼
┌────────────────────────────────────────────────────────────────────────┐
│ AdapterRegistry (adapters/mod.rs) — AgentAdapter trait                 │
│  process.rs (subprocess runner) · cli.rs · simple.rs (qwen/wb/opencode)│
│  codex.rs · claude_code.rs · openai.rs · anthropic.rs · http_api.rs    │
│  mcp.rs (stdio + Streamable HTTP) · a2a.rs · plugin.rs (sidecars)      │
└────────────────────────────────────────────────────────────────────────┘
        │
┌───────▼────────────────────────────────────────────────────────────────┐
│ SQLite (WAL, sqlx)  db.rs                                              │
│  users · agents · tasks · task_nodes · task_runs · task_events ·       │
│  approvals · audit_logs · settings                                     │
└────────────────────────────────────────────────────────────────────────┘
```

**关键原则**

1. **DB 即事实源**：任务状态、节点、每次运行、事件、审批、设置全部落 SQLite；进程内存只保存活跃句柄（`active`、`task_handles`、`agent_running`、`wf_writes`）。
2. **适配器与核心解耦**：调度器只依赖 `AgentAdapter` trait 与 `AdapterRegistry`，不包含任何厂商分支；新增 Adapter（内置或 Sidecar 插件）不影响调度逻辑。
3. **单写者调度**：`Orchestrator::run_loop` 是唯一调度入口，每轮从 DB 读取 `pending` 任务并派发，使用 `Notify` 立即唤醒或 1 秒轮询兜底。
4. **可恢复**：启动时 `recover_interrupted()` 清理上次进程遗留的 `running` 运行/节点/任务。

---

## 2. 数据模型（`db.rs` / `models.rs`）

| 表 | 关键字段 | 说明 |
| --- | --- | --- |
| `users` | id, username, password_hash, role, disabled, created_at | RBAC 用户；密码 PBKDF2-HMAC-SHA256 (60k) |
| `agents` | id, name, vendor, kind, adapter_type, config, secrets_enc, secret_keys, capabilities, concurrency_limit, priority, enabled, health, health_detail, last_health_at, stats… | 智能体注册表；`secrets_enc` 为 AES-256-GCM 密文；`secret_keys` 仅存键名 |
| `tasks` | id, title, prompt, mode, status, priority, required_capabilities, agent_id, max_retries, timeout_sec, attempt, requires_approval, routing_reason, result, error, session_id, context, cost_usd, tokens, tried_agents, timestamps | 任务主表；`mode ∈ manual/auto/workflow/auto_plan`（`auto_plan` 入库为 `workflow`） |
| `task_nodes` | id, task_id, node_key, name, prompt, agent_id, required_capabilities, depends_on, writes, status, result, error, attempt, max_retries, order_index, session_id, routing_reason, tried_agents, timestamps | 工作流 DAG 节点 |
| `task_runs` | id, task_id, node_id, agent_id, adapter_type, status, exit_code, error, result_excerpt, cost_usd, tokens, started_at, finished_at, duration_ms, artifacts | 每次执行尝试的审计记录 |
| `task_events` | id (autoincrement), ts, task_id, node_id, agent_id, kind, level, message, data | 追加式事件日志（前端增量拉取 + WS） |
| `approvals` | id, task_id, node_id, kind, title, description, payload, status, created_at, decided_at, decided_by, note | 审批记录（`pending/approved/rejected`） |
| `audit_logs` | id, ts, actor, action, resource_type, resource_id, detail | 审计日志 |
| `settings` | key, value, updated_at | 运行时设置：`default_timeout_sec`、`default_max_retries`、`auto_route_enabled`、`max_global_concurrency` |

索引：`idx_tasks_status(status, priority, created_at)`、`idx_nodes_task`、`idx_runs_task`、`idx_events_task`、`idx_events_ts`。
Schema 在启动时通过 `db::init_pool` **幂等执行**（`CREATE TABLE/INDEX IF NOT EXISTS`），参考 SQL 见 `backend/migrations/0001_init.sql`。

---

## 3. 调度引擎（`scheduler.rs`）

### 3.1 结构

```rust
pub struct Orchestrator {
    pool: SqlitePool,
    settings: Settings,
    bus: EventBus,
    registry: Arc<AdapterRegistry>,
    http: reqwest::Client,
    active: StdMutex<HashMap<String, Arc<ActiveRun>>>,   // run_id → 取消/暂停控制
    task_handles: Mutex<HashMap<String, JoinHandle<()>>>, // task_id → 执行协程
    agent_running: StdMutex<HashMap<String, i64>>,        // 每 Agent 运行中计数
    wf_writes: StdMutex<HashMap<String, Vec<(String, Vec<String>)>>>, // 任务内运行中节点的 writes
    wake: Notify,
    shutdown: AtomicBool,
}
```

- `start()` 启动 `run_loop`：先 `recover_interrupted()`，然后循环 `dispatch_pending()` + `select!(wake.notified(), sleep(1s))`。
- `dispatch_pending()` 读取 `status='pending' ORDER BY priority DESC, created_at ASC LIMIT 50`，对每个任务检查：
  - `mode == workflow` → `run_workflow`（并发执行 DAG 节点）；
  - 否则 → `run_single`（单 Agent 执行）。
- **全局并发**：`max_global_concurrency`（设置页可调）；**单 Agent 并发**：`agents.concurrency_limit`。超限任务保持 `pending` 等待下次调度。
- **RAII Guard**：`SlotGuard`（归还 `agent_running`）、`ActiveGuard`（移除 `active`）、`WritesGuard`（释放节点 `writes` 声明），保证取消/panic 时计数不泄漏。

### 3.2 单 Agent 执行（`run_single`）

1. 解析 `agent_id`：手动模式使用指定 Agent；自动模式调用 `select_for(required, exclude)`。
   - 若无任何合格 Agent（`has_capable_agent == false`）或全部被排除/不可用 → 任务失败并给出原因。
   - 若合格 Agent 只是忙碌 → 任务保持 `pending`，等待槽位（不误判失败）。
2. 更新任务 `running`、`attempt += 1`、`started_at`；发起 `task.started` 事件。
3. `execute_attempt()`：解密 secrets → `registry.create(adapter_type, config, secrets)` → 在任务工作区 `cwd` 下调用 `adapter.submit(req, tx)`；同时消费 `AdapterEvent`（`Log/LogErr/Raw/Status/Artifact`）写入事件流；写入 `task_runs` 记录；超时会触发 `adapter.cancel()`。
4. 成功：写入 `result`、`session_id`、累加 `cost_usd/tokens`、Agent 统计、`task.completed` 事件。
5. 失败：
   - `mode == auto`：先尝试 **fallback** —— 用 `tried_agents` 排除已失败 Agent，`select_for` 找到其他合格 Agent 则 `status='pending'`、`agent_id=alt`、`routing_reason="fallback: …"`，发 `task.fallback` 事件。
   - 否则若 `attempt <= max_retries`：`status='pending'`，发 `task.retrying` 事件。
   - 否则：`status='failed'`、`error=原因`，发 `task.failed` 事件。
6. 通过 `task_handles` 移除自身并 `wake()`。

### 3.3 工作流执行（`run_workflow`）

- 节点状态初始 `pending`；循环检查：
  - 所有节点 `completed` → `aggregate_workflow()` 按节点顺序拼接 `### {name}\n\n{result}`，任务完成并写 `result`；
  - 任一节点 `failed` → 任务失败（错误来自节点）；
  - 任一节点 `cancelled` → 任务取消；
  - 否则挑选**可运行节点**：`status == pending`、所有 `depends_on` 均 `completed`、Agent 有并发槽位、且其 `writes` 不与同任务其他 `running` 节点的 `writes` 冲突（`writes_conflict`：`*` 通配、前缀/包含关系视为冲突）。可运行节点**并行**以 `tokio::spawn(run_node)` 启动。
- 节点执行 `run_node`：
  - 解析 Agent（指定或按 `required_capabilities` 路由）；
  - `render_node_prompt()` 替换 `{{prompt}}`、`{{task_id}}`、`{{context}}`、`{{workspace}}`、`{{nodes.<key>.result}}`；
  - `execute_attempt()` 与单任务相同；成功写节点 `result`、发 `node.completed`；
  - 失败：自动路由节点可 fallback 给其他 Agent（节点级 `node.fallback`），否则按节点 `max_retries` 重试（`node.retrying`），耗尽则节点失败（`node.failed`）。
- 每次节点状态变化 `wake()` 唤醒主循环继续推进 DAG。
- 任务结束后检查是否有**子代理总结**节点（规划器生成的 `summary`）——由规划阶段决定。

### 3.4 控制操作

| 方法 | 行为 |
| --- | --- |
| `cancel_task` | 终态（completed/failed/cancelled）返回错误；否则置 `cancelled`、取消节点、调用所有活跃 adapter 的 `cancel()`、发 `task.cancelled`、唤醒调度 |
| `pause_task` | `pending` → 直接 `paused`；`running` → 调用 adapter `pause()`（不支持则报错），置 `paused`，发 `task.paused` |
| `resume_task` | 仅 `paused`；有活跃句柄 → `running`，否则 `pending` 重新排队；发 `task.resumed` |
| `retry_task` | 仅 `failed/cancelled`；重置 `pending`、清 error/attempt/tried_agents，失败节点重置；发 `task.retried` |
| `reassign_task` | 仅单 Agent 任务且非 running；改为 `manual` + 新 `agent_id`、重置状态 `pending`；发 `task.reassigned` |
| `decide_approval` | 仅 `pending` 审批；批准 → 任务从 `waiting_approval` 变 `pending` 并唤醒（`task.approved`）；拒绝 → 任务 `cancelled`（`task.rejected`） |

### 3.5 重启恢复

`recover_interrupted()` 在 `run_loop` 启动时执行一次：

- `task_runs.status='running'` → `failed`，`error='interrupted by server restart'`；
- `task_nodes.status='running'` → `failed`，同样的错误；
- `tasks.status='running'` → `failed`，`error='interrupted by server restart — retry to run again'`，写 `finished_at`。

历史任务、节点、运行记录、事件、配置全部保留；用户可通过「重试」或「重新指派」继续执行。

### 3.6 事件与 WebSocket

- `Orchestrator::emit(EmitEvent)` 写入 `task_events` 并 `bus.publish({"type":"event","event":{...}})`；事件类型包括：`task.created/started/completed/failed/cancelled/paused/resumed/retried/retried/reassigned/approved/rejected/fallback/retrying`、`node.started/completed/failed/retrying/fallback/cancelled`、`log`、`status`、`agent.event` 等。
- `api/ws.rs`：`GET /api/ws?token=…`（升级 WebSocket，认证开启时校验 token）将 `EventBus` 广播转发给客户端；前端 `ws.rs` 断线 3 秒重连，`router.rs` 收到事件后 200ms 防抖刷新当前页面。

---

## 4. 路由与规划

### 4.1 能力路由（`routing.rs`）

- `normalize_caps`：去空格、小写、去重。
- `infer_capabilities(prompt)`：关键词推断（如「审查/review」→ `review`、「开发/实现/代码/fix」→ `code`、「调研/资料」→ `research`、「整理/报告/文档」→ `writing`、「分析/评估/对比」→ `analysis`、「测试/test」→ `test`、「计划/规划/排期」→ `planning`、「安全」→ `security`）。
- `select_agent(agents, required, running, exclude)`：
  1. 过滤 `enabled=1`、未在 `exclude`、`health != "unhealthy"`、并发未达上限（`running < concurrency_limit`）；
  2. 若 `required` 非空，过滤至少匹配一个能力的 Agent；
  3. 排序：能力匹配数降序 → `priority` 降序 → 历史成功任务数/成功率 → 名称稳定排序；
  4. 返回选中 Agent 与可读的路由原因（`routing_reason`）。
- `has_capable_agent` 区分「没有合格 Agent」与「有但都忙」（后者等待而非失败）。
- `planner::assign_agent_by_role` 支持提示词中的 `@agent` 提及／角色关键词（按主能力 `caps.first()` 关键词匹配 review/dev 等）。

### 4.2 任务规划（`planner.rs`）

- `plan_task(http, settings, prompt, agents)`：
  - 若配置了 `ORBICREW_PLANNER_BASE_URL` + `_MODEL`（可选 `_API_KEY`），先调用 LLM 规划（JSON 输出），失败则回退启发式；
  - `heuristic_plan(prompt, agents)`：根据提示词中的意图关键词生成节点，例如含「开发」与「审查」→ `dev → review`（必要时追加 `summary`）；含多个并行意图（如调研 + 文档 + 测试）→ 并行节点汇入 `review`/`summary`；否则单节点。
- `validate_plan_nodes`：校验 `node_key` 唯一、`depends_on` 引用存在、无环（拓扑排序），并补全默认名称/顺序。
- `POST /api/tasks/plan` 提供 `preview_plan` 给前端「生成执行计划」预览。

---

## 5. 适配器层（`adapters/`）

- **`process.rs`**：统一子进程运行器 —— `ProcessSpec { program, args, cwd, env, stdin_text, timeout_sec }`，流式读取 stdout/stderr 为日志事件，支持 `ProcessControl`（取消令牌 + 暂停/恢复信号）、超时、退出码。
- **`AgentAdapter` trait**：`info()`、`check_auth()`、`discover()`、`submit(RunRequest, tx)`、`cancel()`、`pause()`、`resume()`、`resource_status()`。不支持的操作用默认实现返回明确错误，不伪造能力。
- **模板变量**（`base_vars`）：`{{prompt}}`、`{{task_id}}`、`{{node_id}}`、`{{workspace}}`、`{{run_dir}}`、`{{context}}`、`{{session_id}}`。
- **内置适配器**：
  - `codex.rs`：`codex exec --json`，解析官方 JSONL 事件（含 error 事件、token 统计）；
  - `claude_code.rs`：`claude -p --output-format stream-json --verbose`，`--resume` 续会话、权限模式、工具白名单；
  - `simple.rs`：`qwen_code`（`qwen -p`）、`workbuddy`（`codebuddy -p`）、`opencode`（`opencode run <prompt> --format json`）；
  - `cli.rs`：`generic_cli`（任意命令、参数模板或 stdin、成功退出码、`env`、密钥注入为 `ORBICREW_SECRET_*`）；
  - `openai.rs`：`openai_compatible`（`base_url` + `path` + `model`，Bearer `api_key`，解析 `choices[0].message.content` 与 usage）；
  - `anthropic.rs`：`anthropic_api`（`POST /v1/messages`，`x-api-key` + `anthropic-version`）；
  - `http_api.rs`：任意 HTTP JSON（body 模板、响应 JSON 路径提取、headers/secrets 透传）；
  - `mcp.rs`：stdio 子进程或 Streamable HTTP，`initialize → tools/list → tools/call`，协议版本 `2025-11-25`；
  - `a2a.rs`：拉取 Agent Card（`{base_url}/.well-known/agent-card.json` 或 `agent_card_url`）→ `message/send` JSON-RPC 2.0 → 提取 parts/artifacts/status；
  - `plugin.rs`：Sidecar 插件（`plugins/*.json` 清单 + JSON-lines 协议）。
- **凭据**：`api/agents.rs` 中 `encrypt_secrets` 用 `crypto::encrypt_json`（AES-256-GCM，key = SHA-256("orbicrew:v1:" + secret_key)）加密整个 secrets 对象；调用时在调度器内解密并只传给对应 adapter。

---

## 6. 认证与权限（`api/auth.rs`）

- 中间件 `auth_mw`：
  - `auth_enabled=false` 或非 `/api` 路径、`/api/health`、`/api/auth/login` → 放行；
  - 从 `Authorization: Bearer <token>` 或 `?token=`（WebSocket 使用）取令牌；
  - 校验 HMAC-SHA256 签名与过期时间 → 失败 401；
  - 权限等级：`viewer=1`（GET/HEAD）、`operator=2`（写操作）、`admin=3`（`/api/users*`、`/api/settings` 写、`/api/audit` 非 GET）；不足返回 403。
  - 注入 `AuthCtx { username, role }` 供审计与审批记录使用。
- 登录：`POST /api/auth/login` → `{token, auth_enabled, user}`；`GET /api/auth/me` 返回当前身份（认证开启且无令牌时 401，前端据此显示登录页）。
- Token 由 `crypto::make_token` 生成（payload + 过期时间 + HMAC 签名）。

---

## 7. 前端（`frontend/`，纯 Rust → WASM）

- **入口** `lib.rs`：`#[wasm_bindgen(start)] start()` —— 安装 panic hook、渲染 `SHELL`（侧边栏 + 视图容器）、在 `document` 上注册事件委托（`click` / `change` / `keydown`），`boot_after_auth()` 调 `/api/auth/me` 决定进入登录页或主界面并连接 WebSocket、启动路由。
- **模块**：
  - `dom.rs`：`by_id`、`set_html`、`esc`、`attr`、输入读取、时间/金额/耗时格式化（`chrono` wasmbind 本地时区）。
  - `api.rs`：基于 `web_sys::window().fetch_with_request` 的 `get/post/put/patch/delete`，自动附带 `Authorization: Bearer`，401 清除本地令牌返回错误。
  - `state.rs`：`thread_local! AppState`（token、路由、任务/智能体/审批缓存、任务详情与增量事件游标）；`localStorage` 键 `orbicrew_token`。
  - `ws.rs`：`WebSocket` 连接 `/api/ws?token=`，自动重连（3 秒），`type=="event"` 交给 `router::on_live_event`。
  - `router.rs`：hash 路由（`#/dashboard`、`#/tasks`、`#/tasks/new`、`#/tasks/{id}`、`#/agents`、`#/monitor`、`#/approvals`、`#/settings`），每 10 秒 tick 刷新当前页，事件驱动 200ms 防抖刷新。
  - `dag.rs`：拓扑分层布局 + 贝塞尔连线 + 箭头 marker + 状态配色（`dag-st-{status}`）生成内联 SVG。
  - `pages/*.rs`：`dashboard`、`tasks`、`new_task`、`task_detail`、`agents`、`monitor`、`approvals`、`settings`、`login`；所有 HTML 通过 Rust 字符串模板生成，统一经 `esc()` 转义。
- **样式**：`frontend/static/style.css` 手写暗色主题（无 Tailwind/预处理器），响应式断点 1280/1024/860px。
- **构建**：`scripts/build_frontend.sh`（Linux/macOS）与 `scripts/build_frontend.ps1`（Windows）：
  1. `cargo build -p orbicrew-frontend --release --target wasm32-unknown-unknown`
  2. `wasm-bindgen --target web --out-dir frontend/dist --out-name orbicrew_frontend <wasm>`
  3. 复制 `frontend/static/{index.html,style.css}` 到 `frontend/dist/`
  4. 后端检测 `ORBICREW_FRONTEND_DIST/index.html` 存在即 `ServeDir` 托管并对未知路径回退 `index.html`；否则返回内置 `no_frontend` 提示页。

---

## 8. 扩展点

| 扩展点 | 方式 | 是否需要改核心 |
| --- | --- | --- |
| 新 Agent（Sidecar 插件） | `plugins/*.json` 清单 + JSON-lines 协议可执行文件 | ❌ 不需要 |
| 新 Agent（内置适配器） | 实现 `AgentAdapter` 并 `AdapterRegistry::register` | 仅注册一行 |
| LLM 规划器 | 配置 `ORBICREW_PLANNER_BASE_URL/_MODEL/_API_KEY`（OpenAI 兼容） | ❌ 不需要 |
| 新通知/集成 | 订阅 `/api/ws` 或轮询 `/api/tasks/{id}/events` | ❌ 不需要 |
| 调度策略调整 | 设置页 `auto_route_enabled`、`max_global_concurrency`、超时/重试 | ❌ 不需要 |
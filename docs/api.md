# API 参考（REST + WebSocket）

- 基础路径：`http://<host>:<port>/api`
- 请求/响应体均为 JSON（`Content-Type: application/json`）
- 错误格式：`{"detail": "错误说明"}`，HTTP 状态码 `400 / 401 / 403 / 404 / 409 / 500`
- 认证（`ORBICREW_AUTH_ENABLED=true` 时）：
  - `Authorization: Bearer <token>`（WebSocket 可用 `?token=<token>`）
  - 角色等级：`viewer`（只读 GET）、`operator`（可写任务/智能体）、`admin`（`/api/users*`、`/api/settings` 写、`/api/audit` 非 GET）
  - 豁免：`GET /api/health`、`POST /api/auth/login`
- 时间字段均为 ISO-8601 字符串（本地时区带偏移，如 `2026-12-27T22:51:56+08:00`）。

---

## 1. 认证与用户

| 方法 | 路径 | 权限 | 说明 |
| --- | --- | --- | --- |
| POST | `/auth/login` | 公开 | 登录，返回 `{token, auth_enabled, user}`；认证关闭时返回本地 admin 令牌 |
| GET | `/auth/me` | 任意已认证 | `{auth_enabled, authenticated, username, role}`；认证开启且无令牌时 401 |
| GET | `/users` | admin | `{users: [{id, username, role, disabled, created_at}]}` |
| POST | `/users` | admin | 创建用户 `{username, password, role}` → 200 `{id, username, role}` |
| DELETE | `/users/{id}` | admin | 删除用户 → `{deleted: id}`（不能删除自己） |

```bash
curl -X POST http://127.0.0.1:8000/api/auth/login \
  -H 'Content-Type: application/json' \
  -d '{"username":"admin","password":"orbicrew"}'
# → {"token":"...","auth_enabled":true,"user":{"username":"admin","role":"admin"}}
```

---

## 2. 适配器与智能体

| 方法 | 路径 | 权限 | 说明 |
| --- | --- | --- | --- |
| GET | `/adapters` | viewer | `{adapters: AdapterInfo[]}`（`type`, `name`, `description`, `capabilities`, `config_schema`, `secrets_schema`） |
| GET | `/agents` | viewer | `{agents: Agent[]}`（含计算状态 `status`: `online/busy/unknown/error/disabled`、`running`、`stats`） |
| POST | `/agents` | operator | 创建智能体 → 201 `{agent}` |
| GET | `/agents/{id}` | viewer | `{agent}` |
| PATCH | `/agents/{id}` | operator | 部分更新（字段同创建；`secrets` 传入则重新加密覆盖）→ `{agent}` |
| DELETE | `/agents/{id}` | operator | `{deleted: id}` |
| POST | `/agents/{id}/test-connection` | operator | `{agent_id, health, auth:{installed, authenticated, detail}}`，并更新 `health`/`health_detail` |
| POST | `/agents/{id}/discover` | operator | 调用 `adapter.discover()` 并合并能力标签 → `{agent_id, discovered, capabilities, added}` |

### 创建智能体请求体

```json
{
  "name": "Demo Agent",
  "vendor": "OrbiCrew",
  "kind": "cli",
  "adapter_type": "generic_cli",
  "description": "本地演示 Agent",
  "config": {
    "command": "/abs/path/target/release/demo_agent",
    "args": ["--mode", "echo", "{{prompt}}"],
    "prompt_via": "arg",
    "success_exit_codes": [0],
    "env": {},
    "capabilities": []
  },
  "secrets": {},
  "capabilities": ["code", "review", "writing", "research", "analysis", "general"],
  "concurrency_limit": 2,
  "priority": 8,
  "enabled": true
}
```

- `secrets` 必须是对象（键值为字符串），落库前 AES-256-GCM 加密；响应仅返回 `secret_keys` 与 `has_secrets`。
- `concurrency_limit` 默认 1（最小 1），`priority` 默认 5，`enabled` 默认 `true`。
- 各适配器 `config` 字段见 `GET /api/adapters` 的 `config_schema` 与 [`adapter-sdk.md`](adapter-sdk.md)。

---

## 3. 任务

| 方法 | 路径 | 权限 | 说明 |
| --- | --- | --- | --- |
| POST | `/tasks/plan` | operator | 仅预览计划：`{prompt}` → `Plan {source, explanation, nodes[]}`（不落库） |
| POST | `/tasks` | operator | 创建任务 → 201 `{task: TaskDetail}` |
| GET | `/tasks` | viewer | 查询参数 `status`, `mode`, `limit`(1–500, 默认 100), `offset` → `{tasks, total, limit, offset}` |
| GET | `/tasks/{id}` | viewer | `{task: TaskDetail}` |
| GET | `/tasks/{id}/events` | viewer | 查询参数 `after_id`, `limit` → `{events, after_id}`（增量拉取） |
| DELETE | `/tasks/{id}` | operator | 仅终态（completed/failed/cancelled）可删 → `{deleted: id}` |
| POST | `/tasks/{id}/cancel` | operator | `{ok, task_id, action:"cancel"}` |
| POST | `/tasks/{id}/pause` | operator | 暂停（queued 直接暂停；running 需 adapter 支持 pause/resume） |
| POST | `/tasks/{id}/resume` | operator | 恢复暂停的任务 |
| POST | `/tasks/{id}/retry` | operator | 仅 failed/cancelled 可重试（重置 attempt/tried_agents 与失败节点） |
| POST | `/tasks/{id}/reassign` | operator | `{agent_id}`：仅单 Agent 任务且非 running，改为手动指派并重新排队 |
| POST | `/tasks/{id}/approve` | operator | `{note?}`：批准该任务待处理审批并开始执行 |
| POST | `/tasks/{id}/reject` | operator | `{note?}`：拒绝并把任务置为 cancelled |

### 创建任务请求体（`TaskCreate`）

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `prompt` | string | **必填**，任务目标 |
| `title` | string? | 省略时取 prompt 首行前 40 字符 |
| `mode` | string | `manual` / `auto` / `workflow` / `auto_plan`（默认 `auto`） |
| `agent_id` | string? | `manual` 必填；必须存在且启用 |
| `required_capabilities` | string[] | `auto` 模式能力要求；为空时由 prompt 推断 |
| `priority` | int? | 默认 0（调度按降序） |
| `timeout_sec` | int? | 5–7200，默认取设置 `default_timeout_sec` |
| `max_retries` | int? | 0–10，默认取设置 `default_max_retries` |
| `requires_approval` | bool | `true` 时任务进入 `waiting_approval` 并生成审批单 |
| `context` | object | 附加上下文，可在模板中用 `{{context}}` |
| `nodes` | NodeIn[]? | `workflow` 自定义节点（为空则自动规划） |

**NodeIn**

```json
{
  "node_key": "review",
  "name": "代码审查",
  "prompt": "请审查以下开发结果：\n{{nodes.dev.result}}",
  "agent_id": null,
  "required_capabilities": ["review"],
  "depends_on": ["dev"],
  "writes": ["review/"],
  "max_retries": 1
}
```

- `mode=auto_plan` 或 `mode=workflow` 且提供 `nodes` → 校验/规范化后以 `workflow` 落库。
- 节点 `depends_on` 必须引用存在的 `node_key`，不得成环（否则 400）。
- `draft` 字段不存在——`/tasks/plan` 仅预览。

### 任务详情（TaskDetail）主要字段

```json
{
  "id": "task_…", "title": "…", "prompt": "…", "mode": "manual|auto|workflow",
  "status": "waiting_approval|pending|running|paused|completed|failed|cancelled",
  "priority": 0, "required_capabilities": [], "agent_id": "agent_…", "agent_name": "…",
  "max_retries": 1, "timeout_sec": 600, "attempt": 1, "requires_approval": false,
  "routing_reason": "…", "result": "…", "error": null, "session_id": null,
  "context": {}, "cost_usd": 0.0, "tokens": 0, "tried_agents": [],
  "created_at": "…", "started_at": "…", "finished_at": "…",
  "nodes": [{"id","node_key","name","prompt","agent_id","agent_name","required_capabilities","depends_on","writes","status","result","error","attempt","max_retries","order_index","session_id","routing_reason","tried_agents","started_at","finished_at"}],
  "runs": [{"id","task_id","node_id","agent_id","adapter_type","status","exit_code","error","result_excerpt","cost_usd","tokens","started_at","finished_at","duration_ms","artifacts":["demo_output_123.md"]}],
  "approvals": [{"id","task_id","kind","title","description","payload","status","created_at","decided_at","decided_by","note"}],
  "artifacts": ["demo_output_123.md"],
  "workspace": "/data/workspaces/task_…/work",
  "active": 0
}
```

### 事件对象（`/tasks/{id}/events` 与 WebSocket）

```json
{
  "id": 42, "ts": "2026-12-27T22:51:56+08:00",
  "task_id": "task_…", "node_id": null, "agent_id": "agent_…",
  "kind": "task.completed", "level": "info",
  "message": "task completed (35 chars)", "data": {"result_preview": "…"}
}
```

常见 `kind`：`task.created`、`task.started`、`task.completed`、`task.failed`、`task.retrying`、`task.fallback`、`task.cancelled`、`task.paused`、`task.resumed`、`task.retried`、`task.reassigned`、`task.approved`、`task.rejected`、`node.started`、`node.completed`、`node.failed`、`node.retrying`、`node.fallback`、`log`、`status`、`agent.event`。
`level`：`info` / `warn` / `error`。

---

## 4. 总览、监控、审批、设置、审计

| 方法 | 路径 | 权限 | 响应摘要 |
| --- | --- | --- | --- |
| GET | `/health` | 公开 | `{service:"orbicrew", status:"ok", uptime_sec, version}` |
| GET | `/system` | viewer | 版本、平台、架构、CPU 数、系统资源、规划器配置、认证开关、运行时长 |
| GET | `/dashboard` | viewer | `{version, uptime_sec, counts{total,pending,running,paused,waiting_approval,completed,failed,cancelled,tasks_today}, agents{total,enabled,healthy,busy}, usage{cost_usd,tokens}, pending_approvals, recent_tasks, recent_events, system{platform,arch,cpu_count,loadavg,memory_total_mb,memory_available_mb,memory_used_percent}, planner_configured}` |
| GET | `/monitor` | viewer | `{agents, active_tasks, recent_events, system, uptime_sec, version}` |
| GET | `/approvals` | viewer | `{approvals: [...]}`（可带查询筛选，默认全部/最近） |
| POST | `/approvals/{id}/approve` | operator | `{note?}`；批准并唤醒任务 |
| POST | `/approvals/{id}/reject` | operator | `{note?}`；拒绝并取消任务 |
| GET | `/settings` | viewer | `{settings: {default_timeout_sec, default_max_retries, auto_route_enabled, max_global_concurrency}, runtime: {version, auth_enabled, data_dir, workspace_root, plugins_dir, planner_configured, planner_model}}` |
| PUT | `/settings` | admin | 更新 `{default_timeout_sec?, default_max_retries?, auto_route_enabled?, max_global_concurrency?}` → 同 GET |
| GET | `/audit` | viewer（非 GET 需 admin，实际仅 GET） | `{logs: [{id, ts, actor, action, resource_type, resource_id, detail}]}`（最近 200 条） |

> 在 `auth_enabled=true` 时，非 GET 的 `/api/audit` 与 `/api/settings` 写操作要求 `admin`；`operator` 调用返回 403。

---

## 5. WebSocket `/api/ws`

- 连接：`ws://<host>:<port>/api/ws`（认证开启时 `ws://<host>:<port>/api/ws?token=<token>`）。
- 服务端单向推送 `EventBus` 广播的 JSON 文本帧：

```json
{"type": "event", "event": {"id": 43, "ts": "…", "task_id": "task_…", "node_id": null, "agent_id": "agent_…", "kind": "log", "level": "info", "message": "[demo_agent] echo: …", "data": {}}}
```

- 前端 `ws.rs` 断线后 3 秒自动重连；`/tasks/{id}/events?after_id=` 用于断线期间补齐漏掉的事件。

---

## 6. 快速调用示例

```bash
BASE=http://127.0.0.1:8000/api

# 1. 查看可用适配器
curl -s $BASE/adapters | jq '.adapters[].type'

# 2. 创建智能体
AGENT=$(curl -s -X POST $BASE/agents -H 'Content-Type: application/json' -d '{
  "name":"Demo Agent","adapter_type":"generic_cli",
  "config":{"command":"'"$PWD"'/target/release/demo_agent","args":["--mode","echo","{{prompt}}"]},
  "capabilities":["code","review","writing","general"],"priority":8,"concurrency_limit":2
}' | jq -r '.agent.id')

# 3. 测试连接
curl -s -X POST $BASE/agents/$AGENT/test-connection -H 'Content-Type: application/json' -d '{}' | jq

# 4. 创建自动路由任务
TASK=$(curl -s -X POST $BASE/tasks -H 'Content-Type: application/json' -d '{
  "prompt":"请写一段产品介绍并整理成文档","mode":"auto"
}' | jq -r '.task.id')

# 5. 轮询结果 / 增量事件
curl -s $BASE/tasks/$TASK | jq '.task | {status, result, error}'
curl -s "$BASE/tasks/$TASK/events?after_id=0" | jq '.events[] | {kind, message}'

# 6. 工作流（DAG）任务
curl -s -X POST $BASE/tasks -H 'Content-Type: application/json' -d '{
  "prompt":"给配置模块增加环境变量校验","mode":"workflow",
  "nodes":[
    {"node_key":"dev","name":"开发","prompt":"{{prompt}}","required_capabilities":["code"],"writes":["src/"]},
    {"node_key":"review","name":"审查","prompt":"请审查：\n{{nodes.dev.result}}","required_capabilities":["review"],"depends_on":["dev"]}
  ]
}' | jq '.task.id'

# 7. 审批任务
curl -s -X POST $BASE/tasks -H 'Content-Type: application/json' -d '{
  "prompt":"需要审批的任务","mode":"manual","agent_id":"'"$AGENT"'","requires_approval":true
}' | jq '.task | {id, status}'
curl -s -X POST $BASE/tasks/$TASK/approve -H 'Content-Type: application/json' -d '{"note":"ok"}' | jq
```
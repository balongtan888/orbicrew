# Agent Adapter 开发指南（SDK 与 Sidecar 插件协议）

OrbiCrew 的核心调度器只认识一个抽象：`AgentAdapter`。任何 Agent —— 本地 CLI 子进程、HTTP API、MCP 服务、A2A 远程 Agent、或你自定义的 Sidecar 插件 —— 只要实现这个接口，就可以被统一注册、路由、调度、重试与观测。

**两种扩展方式：**

| 方式 | 适用场景 | 是否修改/重新编译核心 |
| --- | --- | --- |
| **A. Sidecar 插件**（推荐第三方） | 任意语言编写的可执行文件 + JSON 清单放入 `plugins/` 目录 | ❌ 完全不需要 |
| **B. 内置适配器**（贡献给主仓库） | 实现 `AgentAdapter` trait 并注册到 `AdapterRegistry` | 新增一个模块 + 一行注册 |

---

## 1. 核心抽象（`backend/src/adapters/mod.rs`）

```rust
#[async_trait]
pub trait AgentAdapter: Send + Sync {
    fn info(&self) -> AdapterInfo;
    async fn check_auth(&self) -> AuthStatus;
    async fn discover(&self) -> Vec<String> { Vec::new() }
    async fn submit(&self, req: RunRequest, tx: UnboundedSender<AdapterEvent>) -> RunResult;
    async fn cancel(&self) -> Result<(), String> { Err("cancel is not supported by this adapter".into()) }
    async fn pause(&self) -> Result<(), String> { Err("pause is not supported by this adapter".into()) }
    async fn resume(&self) -> Result<(), String> { Err("resume is not supported by this adapter".into()) }
    async fn resource_status(&self) -> Value { json!({}) }
}
```

| 类型 | 字段 |
| --- | --- |
| `AdapterInfo` | `type`（唯一适配器类型 ID，JSON 键 `type`）、`name`、`description`、`capabilities: Vec<Capability>`、`config_schema`（JSON Schema，前端模板/校验用）、`secrets_schema` |
| `Capability` | `submit`、`cancel`、`pause_resume`、`stream_logs`、`session_resume`、`discover`、`health_check`、`cost_report`、`structured_output` |
| `RunRequest` | `task_id`、`node_id: Option<String>`、`prompt`、`workspace`（工作目录 cwd）、`run_dir`（运行目录）、`timeout_sec: u64`、`config`（解密后的 JSON 配置，来自 `agents.config`）、`secrets`（解密后的 JSON 凭据）、`context`、`session_id: Option<String>` |
| `RunResult` | `success: bool`、`output: String`、`error: Option<String>`、`exit_code: Option<i32>`、`session_id: Option<String>`、`cost_usd: Option<f64>`、`tokens: Option<i64>`、`raw: Option<Value>` |
| `AdapterEvent` | `Log(String)`、`LogErr(String)`、`Raw(Value)`、`Status(String)`、`Artifact(String)` —— 通过 `tx` 实时发送，最终进入 `task_events` 与 WebSocket |
| `AuthStatus` | `installed: bool`、`authenticated: bool`、`detail: String`（`AuthStatus::ok / not_installed / unknown`） |

**设计约定**

- 不支持的操作用默认实现返回明确错误，**不要伪造能力**；在 `info().capabilities` 中如实声明。
- `submit()` 必须自己处理 `timeout_sec` 与取消（可使用 `tokio::select!` + `CancellationToken`）；失败返回 `RunResult::fail("可诊断信息")`。
- 输出写入 `output`；不要打印/泄漏 `secrets`。
- 执行过程中的可读日志、状态、错误通过 `tx.send(AdapterEvent::…)` 推送。

### 模板变量（`base_vars`）

`generic_cli` 等适配器的 `args`、`env`、HTTP adapter 的 `body`、`arguments` 等字符串支持：

| 变量 | 含义 |
| --- | --- |
| `{{prompt}}` | 渲染后的任务/节点提示词 |
| `{{task_id}}` / `{{node_id}}` | 任务 / 节点 ID |
| `{{workspace}}` | 任务工作区绝对路径（也是子进程 cwd） |
| `{{run_dir}}` | 本次运行目录 |
| `{{context}}` | 任务 `context` JSON 字符串 |
| `{{session_id}}` | 会话 ID（若已存在） |

---

## 2. 内置适配器配置速查

### 2.1 `generic_cli` — 通用 CLI Agent

| 配置键 | 默认 | 说明 |
| --- | --- | --- |
| `command` | 必填 | 可执行文件名或绝对路径 |
| `args` | `["{{prompt}}"]` | 参数模板数组 |
| `prompt_via` | `"arg"` | `arg`（参数模板）或 `stdin`（提示词写入标准输入） |
| `env` | `{}` | 额外环境变量（值支持模板） |
| `success_exit_codes` | `[0]` | 视为成功的退出码列表 |
| `capabilities` | `[]` | `discover()` 时声明的能力标签 |

`secrets` 中每个键值会注入为环境变量 `ORBICREW_SECRET_<KEY>`（大写）。退出码不在成功列表 → 失败，错误包含 stderr 摘要。

### 2.2 `codex` — OpenAI Codex CLI

- 调用：`codex exec --json [--model <m>] [--sandbox <read-only|workspace-write|danger-full-access>] [extra_args…] <prompt>`（真实命令构造见 `backend/src/adapters/codex.rs`）。
- `config`：`command`（默认 `codex`）、`model`、`sandbox`、`extra_args: string[]`、`output_schema_path`。
- `secrets`：`OPENAI_API_KEY`（可选，Codex 也可用自身登录态 `~/.codex`）。
- 解析官方 JSONL 事件流：文本/推理/工具调用/错误事件；会话 ID 用于续跑。

### 2.3 `claude_code` — Anthropic Claude Code

- 无头模式：`claude -p --output-format stream-json --verbose`；支持 `--permission-mode`、`--dangerously-skip-permissions`、`--include-partial-messages`、`--model`、`--append-system-prompt`、`--allowed-tools`、`--resume <session_id>`、`extra_args`。
- `config`：`command`（默认 `claude`）、`permission_mode`（`default/acceptEdits/plan/bypassPermissions`）、`dangerously_skip_permissions`、`include_partial`、`model`、`append_system_prompt`、`allowed_tools`、`extra_args`。
- 解析 stream-json 事件（assistant/result/error），检测 `is_error`。

### 2.4 `qwen_code` / `workbuddy` / `opencode`（`simple.rs`）

| 适配器 | 默认命令与参数 | 配置键 |
| --- | --- | --- |
| `qwen_code` | `qwen -p <prompt>` | `command`、`args`、`extra_args` |
| `workbuddy` | `codebuddy -p <prompt>` | `command`、`args`、`extra_args` |
| `opencode` | `opencode run <prompt> --format json` | `command`、`args`、`extra_args` |

- 「发现能力」通过执行 `<command> --help`/`--version` 并检查安装状态。
- 输出为纯文本或 JSON 时统一提取为 `output`。

### 2.5 `openai_compatible` — OpenAI 兼容 Chat Completions

常用于：OpenAI、**火山方舟（豆包）**、**阿里百炼（通义千问）**、本地 vLLM/Ollama、各类网关。

| 配置键 | 默认 | 说明 |
| --- | --- | --- |
| `base_url` | `https://api.openai.com/v1` | 服务根地址（豆包：`https://ark.cn-beijing.volces.com/api/v3`；百炼：`https://dashscope.aliyuncs.com/compatible-mode/v1`） |
| `path` | `/chat/completions` | 追加路径 |
| `model` | 必填 | 模型或方舟 Endpoint ID |
| `system_prompt` / `temperature` / `max_tokens` / `extra_body` | — | 可选请求参数 |
| `price_input_per_million` / `price_output_per_million` | — | 可选，用于成本估算 |

`secrets`：`{"api_key": "sk-..."}`（以 `Authorization: Bearer` 发送）。响应解析 `choices[0].message.content` 与 `usage`。

### 2.6 `anthropic_api` — Anthropic Messages API

| 配置键 | 默认 | 说明 |
| --- | --- | --- |
| `base_url` | `https://api.anthropic.com` | 服务地址（路径 `/v1/messages`） |
| `model` | 必填 | 例如 `claude-sonnet-4-5` |
| `max_tokens` | `2048` | 最大输出 token |
| `anthropic_version` | `2023-06-01` | 请求头 `anthropic-version` |
| `system_prompt` | — | 可选系统提示 |

`secrets`：`{"api_key": "sk-ant-..."}`（请求头 `x-api-key`）。

### 2.7 `http_api` — 通用 HTTP API Agent

| 配置键 | 说明 |
| --- | --- |
| `url` | 必填，请求地址 |
| `method` | `POST`（默认）/ `GET` / `PUT` / `PATCH` |
| `headers` | 额外请求头对象 |
| `body` | JSON 请求体模板（默认 `{"prompt":"{{prompt}}"}`），字符串字段支持模板变量 |
| `response_path` | 点分 JSON 路径（如 `data.result`、`choices.0.message.content`），省略则返回整个 JSON |

`secrets` 中的键值会作为 HTTP 请求头发送（如 `{"Authorization": "Bearer …"}`）。

### 2.8 `mcp` — MCP 工具 Agent

| 配置键 | 默认 | 说明 |
| --- | --- | --- |
| `transport` | `stdio` | `stdio` 或 `http`（Streamable HTTP） |
| `command` / `args` / `env` | — | stdio 模式的 MCP 服务进程 |
| `url` / `headers` | — | http 模式的端点与请求头 |
| `tool` | tools/list 第一个 | 要调用的工具名 |
| `arguments` | 自动推断 | JSON 参数模板（支持 `{{prompt}}` 等）；省略时按工具 `inputSchema` 的 `prompt/query/text/input/message/task` 属性或唯一属性推断 |
| `protocol_version` | `2025-11-25` | `initialize` 协议版本 |

流程：`initialize` → `notifications/initialized` → `tools/list` → `tools/call`；提取 `content[].text`，`isError=true` 视为失败。测试可用仓库自带 `mcp_echo_server`（工具：`echo`、`upper`、`slow`）。

### 2.9 `a2a` — Agent2Agent 协议

| 配置键 | 说明 |
| --- | --- |
| `agent_card_url` | Agent Card 完整 URL；或使用 `base_url`（自动请求 `{base_url}/.well-known/agent-card.json`） |
| `url` | 可选，覆盖 RPC 端点（默认取 Agent Card 的 `url` 或 `supportedInterfaces[0].url`） |
| `rpc_method` | 默认 `message/send` |
| `headers` | 可选请求头 |

`secrets` 会作为额外请求头（如 `Authorization`）。发送 JSON-RPC 2.0 `message/send`（`message.parts[0] = {kind:"text", text: prompt}`）；从 `result.parts` / `result.status.message.parts` / `result.artifacts[].parts` 提取文本；`status.state` 为 `failed/rejected/canceled` 时判失败。

---

## 3. Sidecar 插件协议（无需改核心）

### 3.1 清单文件（`plugins/*.json`）

启动时 OrbiCrew 扫描 `ORBICREW_PLUGINS_DIR`（默认 `<仓库>/plugins`）下所有 `*.json`：

```json
{
  "type": "example_sidecar",
  "name": "Example Sidecar Agent",
  "description": "Reference out-of-tree plugin",
  "command": ["/absolute/path/to/example_plugin"],
  "capabilities": ["submit", "stream_logs", "health_check", "discover"],
  "config_schema": {"type": "object", "properties": {"prefix": {"type": "string", "default": "[example_plugin]"}}},
  "secrets_schema": {"type": "object"}
}
```

| 字段 | 必填 | 说明 |
| --- | --- | --- |
| `type` | ✅ | 唯一适配器类型 ID（会出现在 `GET /api/adapters`） |
| `name` / `description` | ✅ / 否 | 展示信息 |
| `command` | ✅ | 可执行文件与参数数组；相对路径以清单所在目录解析 |
| `capabilities` | 否 | `submit`、`cancel`、`pause_resume`、`stream_logs`、`session_resume`、`discover`、`health_check`、`cost_report`、`structured_output` |
| `config_schema` / `secrets_schema` | 否 | JSON Schema，前端添加智能体时展示 |

### 3.2 调用协议

OrbiCrew **每次调用启动一个插件进程**（cwd = 清单所在目录），写入**一行 JSON** 到 stdin，然后读取 stdout 的**多行 JSON**。

**请求（stdin 单行）**

| `action` | 触发时机 | 请求形状 |
| --- | --- | --- |
| `submit` | 执行任务/节点 | `{"action":"submit","request":{RunRequest}}`（`request` 字段同 §1，含 `config`、`secrets`） |
| `check_auth` | 测试连接 / 健康检查 | `{"action":"check_auth","config":{...},"secrets":{...}}` |
| `discover` | 发现能力按钮 | `{"action":"discover","config":{...},"secrets":{...}}` |

**响应（stdout，每行一个 JSON 对象）**

```json
{"event":"log","message":"sidecar started for task task_123"}
{"event":"status","message":"processing prompt"}
{"event":"result","success":true,"output":"...","error":null,"session_id":"plugin-task_123","cost_usd":0.0,"tokens":0}
```

- 进度事件：`{"event":"log"| "status" | "raw" | "artifact", "message": "..."}`（`artifact` 可带 `"path"`）。
- 最终结果：**最后一行** `{"event":"result", ...}`，字段对应 `RunResult`（`success` 必填，`output/error/exit_code/session_id/cost_usd/tokens` 可选）。
- `check_auth` 响应：`{"installed": true, "authenticated": true, "detail": "..."}`。
- `discover` 响应：`{"capabilities": ["plugin:echo", "plugin:summary"]}`（字符串数组）。
- 非零退出、超时（默认 30s 检查 / 任务的 `timeout_sec`）或无法解析 result 行 → 本次调用失败并返回可读错误。

### 3.3 参考实现

仓库自带 `backend/src/bin/example_plugin.rs`（Rust，约 80 行），完整实现了三种 action。最小骨架：

```rust
use std::io::{BufRead, Write};
use serde_json::{json, Value};

fn main() {
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).unwrap();
    let req: Value = serde_json::from_str(line.trim()).unwrap();
    let out = std::io::stdout();
    let mut out = out.lock();
    match req["action"].as_str().unwrap_or("submit") {
        "check_auth" => writeln!(out, "{}", json!({"installed": true, "authenticated": true, "detail": "ready"})).unwrap(),
        "discover"   => writeln!(out, "{}", json!({"capabilities": ["custom:demo"]})).unwrap(),
        _ => {
            let prompt = req["request"]["prompt"].as_str().unwrap_or("");
            writeln!(out, "{}", json!({"event":"log","message":"working..."})).unwrap();
            writeln!(out, "{}", json!({"event":"result","success":true,"output": format!("handled: {prompt}")})).unwrap();
        }
    }
}
```

### 3.4 接入步骤（零核心改动）

```bash
cargo build --release --bins -p orbicrew-server
cp examples/plugin-manifest.json plugins/example_sidecar.json
# 编辑 command[0] 为 /abs/path/target/release/example_plugin
./scripts/start.sh
curl -s http://127.0.0.1:8000/api/adapters | grep example_sidecar
# 之后在「智能体 → 添加智能体」中选择 example_sidecar，或 POST /api/agents 指定 adapter_type
```

集成测试 `plugin_sidecar_adapter_needs_no_core_changes` 即按此流程自动验证。

---

## 4. 编写内置适配器（贡献到主仓库）

1. 在 `backend/src/adapters/` 新建 `my_agent.rs`，实现 `AgentAdapter` 与 `pub fn info() -> AdapterInfo`（可参考 `http_api.rs` 或 `simple.rs`）。
2. 在 `adapters/mod.rs` 声明 `pub mod my_agent;` 并在 `AdapterRegistry::register_builtins()` 中添加一行：

   ```rust
   let info = my_agent::info();
   self.register(info, factory(|c, s| my_agent::MyAgentAdapter::new(c, s)));
   ```
3. 为命令构造/输出解析写单元测试（`#[cfg(test)] mod tests`）。
4. 在 `backend/tests/adapters.rs` 添加集成测试（本地 Mock 端点或仓库内置二进制）。
5. 更新本文件与 `README.md` 的适配器矩阵、`CHANGELOG.md`。

**检查清单**

- [ ] `check_auth()` 不发起付费/有副作用的调用（最多 `--version`/`--help` 或检查密钥非空）。
- [ ] `submit()` 遵守 `timeout_sec`，取消令牌触发时尽快返回。
- [ ] 不记录 secrets；错误信息不包含 secrets 明文。
- [ ] `info().capabilities` 与实际实现一致。
- [ ] 对未知/新增的流式事件做兼容（透传 raw 日志，不 panic）。
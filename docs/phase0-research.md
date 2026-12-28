# OrbiCrew Phase 0 — 开源项目与厂商官方接入能力调研报告

- 调研日期：2026-12-27
- 调研人：OrbiCrew 项目组（AI 首席架构师 / 系统工程师）
- 调研方法：公开官方文档、官方仓库、社区实测文章检索；**并在本机（Linux，Python 3.12 / Node 22）对已安装的 Codex CLI 0.139.0、OpenCode 1.4.6 做了 `--help` 与登录态实测**。（技术路线确定后，最终实现采用 **全 Rust**：Axum/Tokio/SQLx + 纯 Rust→WASM 前端，见第 5 节）
- 结论先行：**OrbiCrew 不重复造轮子，也不套用重型 LLM 编排框架**。核心调度对象是「外部 Agent 进程 / 远程 Agent」而不是 LLM 调用图，因此采用 **Rust + Axum + Tokio + SQLx(SQLite) + 自研轻量 DAG 调度器 + 统一 Adapter SDK**；前端 **纯 Rust → WebAssembly（wasm-bindgen/web-sys 手写 DOM，无 npm/JS 框架）**；协议层 **REST + WebSocket**，适配器覆盖 **Codex CLI、Claude Code、Qwen Code、WorkBuddy（codebuddy CLI）、OpenCode、通用 CLI、OpenAI 兼容 API（含豆包方舟 / 通义千问 / DashScope）、Anthropic API、通用 HTTP、MCP、A2A、Sidecar 插件**。

---

## 1. 调研范围

| 类别 | 调研对象 |
|---|---|
| Agent 编排 / 工作流框架 | LangGraph、CrewAI、Microsoft AutoGen / Microsoft Agent Framework、OpenAI Agents SDK、Claude Agent SDK、Pydantic AI、Google ADK |
| 多 Agent 管理 / 并行工作台 | Vibe Kanban、Claude Squad、ccmanager、Conductor、Nimbalyst、Emdash、Orca、Paradev(Superset)、Sculptor |
| MCP 网关 / 管理 | MCPHub (@samanhapy/mcphub)、mcp-hub、MCP Gateway (Rust)、mcpo / Supergateway、mcp-manager-gateway |
| 协议 | MCP、A2A、ACP (Agent Client Protocol)、Codex App Server / MCP Server、OpenAI 兼容 API、Anthropic Messages API |
| 厂商接入 | OpenAI Codex CLI、Anthropic Claude Code、字节豆包（火山方舟）、阿里通义千问（Qwen Code / 百炼）、腾讯 WorkBuddy、OpenCode、其他 MCP / HTTP Agent |

---

## 2. 已有开源项目调研

### 2.1 Agent 工作流 / 多智能体框架

| 项目 | 定位 | 许可证 | 可复用点 | 不采用为主引擎的原因 |
|---|---|---|---|---|
| **LangGraph** 1.3.x | 有状态图编排运行时 | MIT | 检查点 / `interrupt()` 人工审批 / 可恢复执行的设计思想 | 编排的是 LLM 节点与工具调用，不是「把外部 Codex/Claude 进程当黑盒 Agent 调度」；引入后复杂度高（[对比](https://fp8.co/articles/crewai-vs-langgraph-vs-autogen-multi-agent-orchestration)） |
| **CrewAI** 1.15.x | 角色化 Crew + Flow | MIT | 角色/任务抽象、流程事件 | 同样偏 LLM 内部编排；对 CLI 进程的并发限制、日志流、取消控制并不对口 |
| **AutoGen** | 对话式多 Agent | MIT（已归档，官方建议迁移 Microsoft Agent Framework） | 事件驱动思想 | 已停止维护（[来源](https://freakyjolly.com/crewai-vs-langgraph/)） |
| **Microsoft Agent Framework** 1.29 | Python/.NET 工作流 + Agent | MIT | 工作流检查点、审批 | 绑定 Azure/.NET 生态较多，且本机为 Python 轻量部署 |
| **OpenAI Agents SDK** 0.27 | Handoff / 工具调用封装 | MIT | Handoff 语义 | OpenAI 优先，不适合统一管理多厂商 CLI Agent（[来源](https://www.betterclaw.io/blog/ai-agent-frameworks)） |
| **Claude Agent SDK** | Claude 专属 harness | MIT | 会话恢复语义 | 仅 Claude 生态 |
| **Pydantic AI** 2.80 | 类型安全 Agent 框架 | MIT | — | 面向 LLM 调用而非外部进程调度 |
| **Google ADK** 2.16 | Agent 开发套件 | Apache-2.0 | A2A 一等公民 | Gemini-first |

**结论**：OrbiCrew 的调度层是「**进程级 / 协议级**任务编排器」，核心需求是任务 DAG、并发槽位、子进程生命周期、JSONL 日志流、取消/重试/交接、断点恢复。这些用 ~1000 行自研 `core/scheduler.py` + 数据库状态机即可实现且完全可控；框架层面只**借鉴** LangGraph 的检查点与人工审批思想，**不引入**其运行时依赖（符合「不要为了使用某个技术而引入不必要的复杂度」）。

### 2.2 AI Coding Agent 管理 / 并行工作台

| 项目 | 形态 | 支持 Agent | 许可证 | 借鉴点 / 不足 |
|---|---|---|---|---|
| **Vibe Kanban** | Web 看板 + worktree | 10+ CLI Agent | Apache-2.0 | 看板 + worktree + diff 体验值得借鉴；定位仍是 coding 任务看板，无统一 Adapter SDK、能力路由、运维统计 |
| **Claude Squad** | TUI + tmux + worktree | Claude Code / Codex / Gemini / Aider 等 | **AGPL-3.0**（不复制其代码） | 终端体验好；无 Web 工作台 / API |
| **ccmanager** | CLI 会话管理器 | Claude Code、Codex、Gemini、Copilot、Cline、OpenCode、Kimi 等 | 见 npm 包 | 会话状态检测（busy/waiting/idle）值得参考（[来源](https://www.npmjs.com/package/ccmanager?activeTab=readme)） |
| **Conductor / Nimbalyst / Emdash / Orca / Paradev** | 桌面 / Web 工作台 | 多 CLI | 混合（专有 / MIT / Apache-2.0 / ELv2） | 验证了「worktree 隔离 + 并行会话」是刚需；多为桌面端或单机，缺少服务端统一调度与多厂商 API/协议适配（[来源](https://agentvera.dev/en/blog/best-tools-parallel-ai-coding-agents/)） |

**结论**：现有产品大多聚焦「**并行跑多个 coding agent 的会话管理器**」，缺少：① 统一 Adapter SDK 与能力声明；② 任务级 DAG、自动路由、失败交接；③ REST/WebSocket API-first 的可集成架构；④ 非 coding Agent（MCP / A2A / OpenAI 兼容 API / 豆包 / 通义 / WorkBuddy）的统一纳管。→ **这就是 OrbiCrew 的差异化定位**。

### 2.3 MCP 生态 / 网关

社区已有大量成熟 MCP 网关：[MCPHub (@samanhappy/mcphub)](https://www.npmjs.com/package/@samanhappy/mcphub)、[mcp-hub](https://www.npmjs.com/package/mcp-hub?activeTab=readme)、Rust 版 [MCP Gateway](https://crates.io/crates/mcp-gateway)、[mcp-manager-gateway](https://pypi.org/project/mcp-manager-gateway/1.6.8/) 等，均支持 stdio / Streamable HTTP / SSE 聚合与鉴权。

**结论**：**不重复造 MCP 网关**。OrbiCrew 只实现 MCP **Client Adapter**（连接单个 stdio / Streamable HTTP MCP Server，`tools/list` → 能力发现，`tools/call` → 任务执行），需要聚合多个 MCP Server 时可直接把外部网关 URL 填给 MCP Adapter 的 `url` 字段。

### 2.4 协议调研结论

| 协议 | 现状（2026-12） | OrbiCrew 用法 |
|---|---|---|
| **MCP** | 2025-11-25 稳定版；2026-07-28 RC 改为无状态核心、新增 `server/discover`（[时间线](https://hidekazu-konishi.com/entry/mcp_specification_version_timeline.html)）。JSON-RPC 2.0，传输：stdio + Streamable HTTP（[规范](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports)） | MCP Adapter：stdio 子进程 + Streamable HTTP |
| **A2A** | v1.0（2026-03 发布），Linux Foundation / AAIF 托管；Agent Card 位于 `/.well-known/agent-card.json`；JSON-RPC / gRPC / HTTP+JSON 三种绑定（[规范](https://a2a-protocol.org/v1.0.1/specification/)） | A2A Adapter：读取 Agent Card → 发送 `message/send` |
| **ACP (Agent Client Protocol)** | Zed 发起，编辑器↔Coding Agent 的 stdio JSON-RPC 协议；`initialize` → `session/new` → `session/prompt` → `session/update`；Claude Code / Codex 通过官方适配包支持，Gemini CLI / Qwen Code / opencode / TRAE CLI 原生支持（[说明](https://contenox.com/guides/what-is-acp/)、[支持列表](https://www.agentrq.com/blog/which-coding-agents-support-acp-agent-client-protocol)） | 作为 CLI Adapter 的进阶协议（Phase 4 落地）；本阶段先实现各 CLI 的官方 headless 模式 |
| **Codex App Server / MCP Server** | 双向 JSON-RPC 2.0 over stdio，线程/轮次/审批/流式事件；官方建议自动化用 `codex exec` 或 Codex SDK（[官方文章](http://www.shturl.cc/107528963d2b9bb5d4dad9c7244aab32)） | Phase 2 用 `codex exec --json`；App Server 作为 Phase 4 增强（支持审批交互） |
| **OpenAI 兼容 API** | 火山方舟 `base_url=https://ark.cn-beijing.volces.com/api/v3`（[文档](https://docs.volcengine.com/docs/82379/1330626?lang=zh)）；百炼 DashScope 兼容 `/compatible-mode/v1` | OpenAI-Compatible Adapter（一个适配器覆盖豆包、通义、OpenAI 及任何兼容网关） |
| **Anthropic Messages API** | `/v1/messages` | Anthropic API Adapter |

---

## 3. 厂商官方接入能力逐项调查（核心）

> 原则：**只用官方接口 / 官方 CLI / 官方 SDK / 官方扩展机制**。不破解登录、不绕过授权、不违反服务条款。无法接入的明确标记「待适配」。

### 3.1 OpenAI Codex CLI

- **官方仓库**：`openai/codex`（Rust + TS，Apache-2.0）
- **非交互执行**：`codex exec "prompt"`（别名 `codex e`）
  - `--json`：stdout 输出 **JSONL 事件流**，事件类型：`thread.started`、`turn.started`、`turn.completed`、`turn.failed`、`item.*`、`error`；item 类型含 `agent_message`、`reasoning`、`command_execution`、`file_change`、`mcp_tool_call`、`web_search`、`plan_update`（[官方文档](http://www.shturl.cc/bbcee205333bbc555f94f74a5a1f0b25)）
  - `-o, --output-last-message <FILE>`：最终回复写入文件
  - `--output-schema <FILE>`：JSON Schema 结构化输出
  - `-C, --cd <DIR>` 工作目录；`-s, --sandbox read-only|workspace-write|danger-full-access`；`--skip-git-repo-check`
  - 会话恢复：`codex exec resume <session_id>`；`thread_id` 在首个 `thread.started` 事件中返回
- **进阶集成**：`codex app-server`（双向 JSON-RPC，支持审批请求 `execCommandApproval` / `applyPatchApproval`、会话历史）；`codex mcp-server`（实验性 MCP 服务）
- **本机实测**（2026-12-27）：
  - `codex --version` → `codex-cli 0.139.0`
  - `codex login status` → `Not logged in`（未登录，**不具备真实调用条件**）
  - `codex exec --help` 确认上述 `--json`、`-o`、`--output-schema`、`--skip-git-repo-check`、`-C`、`-s` 参数均存在
- **OrbiCrew 接入方案**：`codex` 适配器 → `codex exec --json --skip-git-repo-check -C <workspace> -o <last_msg_file> -`（prompt 走 stdin），解析 JSONL 映射为统一事件；`thread_id` 存入 `session_id` 供恢复。
- **状态**：适配器已实现；**命令构造 / 解析经单测**；真实登录态验收需用户在本机 `codex login` 后执行 `orbicrew codex-auth-check`（或 Agent 测试连接）。

### 3.2 Anthropic Claude Code

- **官方文档**：`claude -p` / `--print` 无头模式（[Headless docs](https://docs.anthropic.com/en/docs/claude-code/headless)）
  - `--output-format text | json | stream-json`（`json` 含 `result`、`session_id`、`total_cost_usd`、`is_error`）
  - `--json-schema` 结构化输出（`structured_output` 字段）
  - `--verbose --include-partial-messages` 流式 token
  - `--continue` / `--resume <session_id>` 会话续接；`--allowedTools`；`--append-system-prompt`
  - 退出码非 0 表示失败；`is_error=true` 表示 API 级错误（如未登录/限流）
- **安装与授权**：npm `@anthropic-ai/claude-code`（专有商业许可）；需要 Anthropic 账号 OAuth 或 `ANTHROPIC_API_KEY`。本机**未安装、未登录**。
- **OrbiCrew 接入方案**：`claude_code` 适配器 → `claude -p --output-format stream-json --verbose --include-partial-messages --permission-mode <mode>`，解析 NDJSON 中的 `system/init`（session_id）、`assistant`、`result` 事件。
- **状态**：适配器已实现；命令构造 / 事件解析经单测（基于官方文档事件形态）；真实调用需用户安装并登录 Claude Code 后验证。

### 3.3 字节跳动 豆包（火山方舟）

- **官方 API**：火山方舟 Ark 模型 API，**OpenAI SDK 兼容**：`base_url="https://ark.cn-beijing.volces.com/api/v3"`，`model="doubao-seed-2-2-turbo-261215"`（示例），`ARK_API_KEY` 鉴权；官方 SDK `arkruntime`（[文档](https://docs.volcengine.com/docs/82379/1330626?lang=zh)）
- **限制**：豆包个人版 App / 桌面端**没有开放官方 API**；不得逆向或绕过。若必须在桌面端操作，只能另建 **GUI 自动化适配器**（本阶段不做，标记「待适配 / 稳定性低」）。
- **OrbiCrew 接入方案**：通过 **OpenAI-Compatible Adapter** 注册为 `doubao`（provider=doubao），能力标签 `chat/general/research/writing`。
- **状态**：适配器已实现（通用 OpenAI 兼容）；本机无 `ARK_API_KEY`，未做真实计费调用验证。

### 3.4 阿里 通义千问（Qwen Code / 百炼 DashScope）

- **官方开源 Agent CLI**：`QwenLM/qwen-code`（Apache-2.0，npm `@qwen-code/qwen-code`，Node 22+）
  - `qwen -p "..."` 无头模式；`qwen serve`（HTTP+SSE，ACP 协议 Daemon，默认 `127.0.0.1:4170`）；官方 Python/TS/Java SDK；兼容 Anthropic / Gemini / OpenAI 协议；Qwen OAuth 每日 2000 次免费额度（[文档](https://qwenlm.github.io/qwen-code-docs/zh/blog/quickstart/thinks-like-a-programmer/)、[npm](https://www.npmjs.com/package/@qwen-code/qwen-code)）
- **模型 API**：阿里云百炼 DashScope 提供 OpenAI 兼容接口（`https://dashscope.aliyuncs.com/compatible-mode/v1`，模型名 `qwen-*`）
- **OrbiCrew 接入方案**：`qwen_code` CLI 适配器（`qwen -p`）+ OpenAI-Compatible Adapter（DashScope）。
- **状态**：适配器已实现；本机未安装 `qwen` CLI，未做真实调用验证。

### 3.5 腾讯 WorkBuddy

- **官方文档**：
  - WorkBuddy Enterprise CLI：`codebuddy`，`codebuddy -p "查询"` 无头执行；`codebuddy -c` 继续最近会话；`codebuddy -r <session-id>` 恢复；`codebuddy mcp`；`codebuddy daemon`（[CLI 参考](https://cloud.tencent.com/document/product/1831/137026)）
  - WorkBuddy Code Agent SDK：TypeScript `@tencent-ai/agent-sdk` / Python `codebuddy_agent_sdk`，`permissionMode`: default / acceptEdits / plan / bypassPermissions（[快速开始](https://cloud.tencent.com/document/product/1831/137023)、[SDK 参考](https://www.tencentcloud.com/document/product/1316/84478)）
  - WorkBuddy 开放平台：OpenAPI 创建任务后通过 **ACP 通道（SSE 长连接 + JSON-RPC 2.0）** 对话（[OpenAPI](https://open.workbuddy.cn/docs/openapi)）
  - 注意：npm 上的 `workbuddy-cli` 为**社区第三方**包，非官方；仅作为备选，不作为首选接入。
- **OrbiCrew 接入方案**：`workbuddy` 适配器（默认调用 `codebuddy -p` 无头 CLI，可配置 command 指向 SDK 封装或社区 CLI）；WorkBuddy 开放平台 ACP 通过 **A2A/ACP 适配器**（Phase 4）。
- **状态**：适配器已实现（CLI 路径）；本机未安装 `codebuddy`，未做真实调用验证；开放平台 ACP 待适配。

### 3.6 OpenCode（开源，本机已装）

- `opencode run "msg" --format json`（JSON 事件流）、`opencode acp`（ACP stdio server）、`opencode serve`（headless HTTP server）。本机 `opencode 1.4.6` 实测 `--help` 可用（[官网](https://opencode.ai/docs)）。
- **OrbiCrew 接入方案**：通用 CLI Adapter（`opencode run`）或 ACP Adapter。
- **状态**：本机 CLI 已安装，未验证登录。

### 3.7 其他 Agent

- **MCP 工具型 Agent**：MCP Adapter。stdio 子进程 JSON-RPC：`initialize` → `tools/list` → `tools/call`；或 Streamable HTTP（POST JSON-RPC）。
- **A2A Agent**：A2A Adapter。`GET /.well-known/agent-card.json` → `POST` JSON-RPC `message/send`（`params.message.parts[].text`）。
- **OpenAI / Anthropic API Agent**：OpenAI-Compatible Adapter / Anthropic API Adapter（支持自定义 base_url、model、system prompt、api_key 引用）。
- **通用 HTTP API**：配置 `url / method / headers / body_template / response_path`。
- **通用 CLI**：`command` 可执行文件 + 参数模板 + 超时 + 工作目录；用户自定义任何本地 Agent。
- **桌面 GUI / 浏览器 Agent**：本阶段**待适配**（需要 GUI 自动化基础设施；接口已预留 `kind=gui/browser`）。

### 3.8 适配器落地矩阵（最终状态）

| 适配器 | 协议/方式 | 能力声明 | 本机真实调用验证 | 状态标记 |
|---|---|---|---|---|
| `codex` | Codex CLI `exec --json` | submit/cancel/logs/session_resume/cost(tokens) | 未登录（CLI 0.139.0 存在） | 已实现未验证（缺账号） |
| `claude_code` | Claude Code `-p --output-format stream-json` | 同上 | CLI 未安装 | 已实现未验证（缺 CLI+账号） |
| `qwen_code` | Qwen Code `-p` | submit/cancel/logs | CLI 未安装 | 已实现未验证 |
| `workbuddy` | `codebuddy -p` | submit/cancel/logs | CLI 未安装 | 已实现未验证 |
| `opencode` | `opencode run --format json` | submit/cancel/logs | CLI 1.4.6 已装，未登录 | 已实现未验证 |
| `generic_cli` | 任意子进程 CLI | submit/cancel/logs | **已用真实子进程端到端验证** | **已完成并测试** |
| `openai_compatible` | OpenAI Chat Completions | submit/logs/cost | 本地 Mock 端点集成测试通过（无真实 API Key） | **已完成并测试（Mock）** / 真实厂商未验证 |
| `anthropic_api` | Anthropic Messages API | submit/cost | 本地 Mock 端点集成测试通过（无真实 API Key） | **已完成并测试（Mock）** / 真实厂商未验证 |
| `http_api` | 通用 HTTP JSON | submit | 本地 Mock 端点集成测试通过 | **已完成并测试** |
| `mcp` | MCP stdio / Streamable HTTP | discover/submit/logs | 真实 `mcp_echo_server` 子进程集成测试通过 | **已完成并测试** |
| `a2a` | A2A Agent Card + JSON-RPC | discover/submit | 本地 Mock A2A 服务集成测试通过 | **已完成并测试** |
| GUI / Browser | — | — | — | 待适配 |

---

## 4. 许可证核对

> 技术路线变更说明：项目最终按需求**全程采用 Rust**（后端 Axum/Tokio/SQLx，前端纯 Rust→WASM），原 Python/FastAPI + React 选型已放弃，下表按实际依赖核对。

| 依赖 / 参考项目 | 许可证 | 用法 | 兼容性结论 |
|---|---|---|---|
| axum 0.8 / tower-http 0.6 | MIT | HTTP 服务、静态资源、CORS、Trace | ✅ 兼容 Apache-2.0 |
| tokio 1 / tokio-util 0.7 | MIT | 异步运行时、取消令牌 | ✅ |
| sqlx 0.8（SQLite, runtime-tokio） | MIT / Apache-2.0 | 数据库访问 | ✅ |
| serde / serde_json | MIT / Apache-2.0 | 序列化 | ✅ |
| reqwest 0.12（rustls-tls） | MIT / Apache-2.0 | HTTP 客户端（含纯 Rust TLS） | ✅ |
| aes-gcm / sha2 / hmac / pbkdf2 / rand / base64 / hex | MIT / Apache-2.0 | 凭据加密、密码哈希、令牌、随机数 | ✅ |
| uuid / chrono / thiserror / tracing / async-trait | MIT / Apache-2.0 | 通用基础库 | ✅ |
| wasm-bindgen / js-sys / web-sys 0.3 | MIT / Apache-2.0 | 纯 Rust 前端 → WebAssembly、DOM/WebSocket/Fetch 绑定 | ✅ |
| wasm-bindgen-cli 0.2.131 | MIT / Apache-2.0 | WASM 打包工具（与 Cargo.lock 版本匹配） | ✅ |
| LangGraph / CrewAI / AutoGen / Vibe Kanban / MCP 生态工具 | MIT / Apache-2.0 | **仅调研借鉴，不引入运行时代码** | ✅ 无代码复制 |
| Claude Squad | **AGPL-3.0** | 不复制任何代码 | ⚠️ 已规避 |
| openai/codex、QwenLM/qwen-code、opencode | Apache-2.0 / MIT | 仅通过子进程调用官方 CLI，不复制代码 | ✅ |
| A2A Protocol / MCP 规范 | Apache-2.0 / 开放规范 | 按公开协议实现（JSON-RPC 2.0） | ✅ |
| 各商业产品名称/商标（Codex、Claude、豆包、通义千问、WorkBuddy 等） | 商标 | 仅在适配器元数据与文档中做兼容性说明，不冒用；README 注明非官方集成 | 遵守商标规范 |

**本项目许可证：Apache-2.0**（含专利授权；与全部直接/间接依赖兼容，Cargo 依赖树全部为 MIT / Apache-2.0 / BSD 类宽松许可）。

> 依赖许可证复核方法：`cargo tree --workspace` 查看全部传递依赖，`cargo metadata` / `cargo deny`（可选）可在 CI 中复核。

---

## 5. 最终技术选型（可执行，全 Rust）

| 层 | 选型 | 决策理由 |
|---|---|---|
| 后端语言 / 框架 | **Rust**（edition 2021，stable）+ **Axum 0.8** + **Tokio** + tower-http | 用户明确要求全程 Rust；单二进制交付、无 GC、异步子进程/HTTP/WebSocket 生态成熟 |
| 数据库 | **SQLx 0.8 + SQLite（WAL）**，启动时幂等建表；`backend/migrations/0001_init.sql` 为参考 schema | 单机免运维；任务/节点/运行/事件/审批/审计/设置全量持久化，重启可恢复；SQL 方言单一 |
| 队列 / 调度 | **进程内 Tokio 调度器 + DB 状态机**（`scheduler.rs::Orchestrator`） | 不引入 Redis/NATS/Temporal；SQLite 即事实源；`active`/`task_handles`/`agent_running` 槽位表 + `Notify` 唤醒 |
| 工作流引擎 | **自研任务 DAG**（`task_nodes.depends_on`），支持并行、串行、依赖、节点重试、fallback、写冲突串行化、结果聚合；规划器支持启发式 + 可选 LLM | 外部 Agent 是黑盒进程；节点即「派发给某 Agent 的子任务」；零额外依赖 |
| 通信 | REST（`/api/*`）+ **WebSocket**（`/api/ws` 实时事件广播） | 标准、成熟、易集成；前端断线自动重连 |
| Adapter SDK | `AgentAdapter` async trait（`adapters/mod.rs`）+ `Capability` 能力声明 + `AdapterRegistry` + **Sidecar 插件 JSON 清单/JSON-lines 协议**（`plugins/*.json`） | 新增自定义 Adapter **无需改核心调度引擎**；内置 11 个适配器 |
| 凭据管理 | **AES-256-GCM**（`aes-gcm`）加密 `secrets`，主密钥来自 `ORBICREW_SECRET_KEY` 或 `<data>/.secret_key`（0600）；API 只回 `secret_keys` | 密文入库，不落日志、不回显明文 |
| 认证授权 | HMAC-SHA256 签名 Bearer Token + **PBKDF2-HMAC-SHA256**（60k 迭代）密码哈希 + RBAC `admin/operator/viewer` + 审计日志；默认免登录，`ORBICREW_AUTH_ENABLED=true` 开启 | 零外部 IdP 依赖；Axum 中间件统一鉴权 |
| 前端 | **纯 Rust → WebAssembly**：`wasm-bindgen` + `web-sys` + `js-sys` + `wasm-bindgen-futures` 手写 DOM/Fetch/WebSocket/Hash Router；**Rust 手写 SVG DAG**；静态 `index.html` + 手写 `style.css` | 满足全程 Rust、**不使用 npm/Node/JS 框架**；`cargo build --target wasm32-unknown-unknown` + `wasm-bindgen --target web` 打包 |
| 内置测试工具 | 同仓库 Rust 二进制：`demo_agent`（确定性 CLI 演示/测试 Agent）、`mcp_echo_server`（MCP stdio 测试服务）、`example_plugin`（Sidecar 插件参考实现） | 无外部账号也能端到端真实运行验证 |
| 部署 | 单二进制 `orbicrew` + `frontend/dist` 静态托管；`scripts/build.sh` / `start.sh` / `dev.sh` / `acceptance.sh` + `build_frontend.ps1`；`Dockerfile` 多阶段 + `docker-compose.yml` | 跨平台；本机无 Docker，镜像未实跑，已如实标注 |
| CI | GitHub Actions：`cargo test --workspace` + release 构建 + WASM 前端构建；fmt/clippy 作为参考检查 | 开源项目标配 |

### 5.1 与「禁止重复造轮子」的对照

- ✅ 复用：Axum / Tokio / SQLx / tower-http / reqwest / wasm-bindgen / web-sys / 各厂商官方 CLI 与 API / MCP 与 A2A 公开协议
- ✅ 不造：MCP 网关、Agent 模型运行时、容器编排（Compose）、向量数据库、前端框架
- 🔨 必造（无成熟替代或替代过重）：统一 Adapter SDK、能力路由、跨厂商任务 DAG 调度器、Sidecar 插件协议、统一工作台（Rust/WASM）

### 5.2 目录结构（实际）

```
orbicrew/
├── Cargo.toml / Cargo.lock           # Cargo workspace（members: backend, frontend）
├── backend/                          # crate orbicrew-server
│   ├── src/{main,lib,config,db,models,crypto,events,routing,planner,scheduler,state}.rs
│   ├── src/api/{mod,auth,agents,tasks,misc,ws}.rs
│   ├── src/adapters/{mod,process,cli,simple,codex,claude_code,openai,anthropic,http_api,mcp,a2a,plugin}.rs
│   ├── src/bin/{demo_agent,example_plugin,mcp_echo_server}.rs
│   ├── migrations/0001_init.sql
│   └── tests/{common/mod.rs,e2e.rs,adapters.rs,auth.rs}
├── frontend/                         # crate orbicrew-frontend（cdylib + rlib）
│   ├── src/{lib,dom,api,state,ws,router,dag}.rs
│   ├── src/pages/{mod,dashboard,tasks,new_task,task_detail,agents,monitor,approvals,settings,login}.rs
│   └── static/{index.html,style.css}
├── docs/ · examples/ · scripts/ · .github/ · Dockerfile · docker-compose.yml · README.md ...
```

---

## 6. 风险与未决项（含实际验证状态）

1. **厂商账号授权**：Codex / Claude Code / 通义 / WorkBuddy / OpenCode 的真实调用都需要用户侧账号登录或 API Key；构建环境无任何厂商凭据（`codex` 未登录、`claude`/`qwen`/`codebuddy` 未安装）。验收中「真实 Codex/Claude 执行」以 **同一 `generic_cli` 子进程路径 + 真实 Rust `demo_agent`** 完成端到端证明；厂商适配器的命令构造与流式事件解析用官方文档样本做单元测试，并明确标注「已实现未验证（缺账号/CLI）」。
2. **事件格式漂移**：CLI 的 JSONL 事件字段会随版本变化。适配器对未知事件**透传为 raw 日志**而不崩溃，解析失败降级为纯文本日志。
3. **Claude Code 许可证**：为专有商业软件，只通过官方 CLI 调用，不分发、不复制其代码。
4. **OpenAI 兼容 / Anthropic / A2A / HTTP API**：本环境无真实 API Key，已全部用**本地 Mock HTTP 端点**完成真实网络请求的集成测试（请求形状、鉴权头、响应解析、Token/成本统计）；接入真实厂商只需替换 `base_url` 与 `secrets.api_key`。
5. **Desktop GUI Agent（豆包 App 等）**：无官方接口，**待适配**；不破解。
6. **Docker 验证**：本机无 Docker，`Dockerfile`/`docker-compose.yml` 已提供并通过静态审查，需在具备 Docker 的机器上补一次 `docker build` 实跑。
7. **OS 级沙箱**：当前通过「任务独立工作区 + 进程权限」隔离，尚未集成容器/namespace 级沙箱；文档已注明生产环境建议容器化运行（列入后续路线）。
8. **前端浏览器矩阵**：已用 Linux Headless Chromium（Playwright）完成真实浏览器端到端验证；Firefox/Safari 尚未纳入 CI。

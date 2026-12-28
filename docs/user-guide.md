# 用户使用手册

本手册面向使用 OrbiCrew 工作台的用户：从安装启动、接入智能体、创建任务到查看结果与处理异常。

---

## 1. 启动与访问

```bash
# 方式一：一键构建 + 启动（推荐）
./scripts/build.sh
./scripts/start.sh

# 方式二：只启动（首次会自动构建缺失产物）
./scripts/start.sh

# 方式三：Docker（需 Docker 环境）
docker compose up --build -d
```

默认访问地址：`http://127.0.0.1:8000`。侧边栏底部显示 **WebSocket 状态**（实时连接正常 / 重连中）与版本号。

停止服务：终端 `Ctrl+C`（优雅关闭，调度器停止派发新任务；正在运行的任务下次启动时按「重启恢复」处理）。

> 数据默认保存在仓库下 `data/`（`orbicrew.db`、`.secret_key`、`workspaces/`），删除该目录即可重置。可通过 `ORBICREW_DATA_DIR` 修改。

---

## 2. 界面导航

| 页面 | 用途 |
| --- | --- |
| **总览** | 统计卡（任务、运行中、已完成、失败等）、最近任务、实时事件流、使用统计（成本/Tokens/运行时长）、系统资源、快捷操作 |
| **任务** | 任务表：按状态筛选；行内操作：取消 / 暂停 / 恢复 / 重试 / 审批 / 拒绝 / 删除 |
| **新建任务** | 填写目标并选择模式，创建或先预览执行计划 |
| **智能体** | 注册、编辑、测试连接、发现能力、启用/禁用、删除智能体 |
| **监控** | 活动任务、实时事件流、智能体负载、系统资源 |
| **审批** | 待处理与已处理审批，批准/拒绝 |
| **设置** | 调度默认值、运行时信息、用户管理（认证开启时） |

---

## 3. 接入智能体

进入 **智能体 → ＋ 添加智能体**。表单字段：

- **名称**（必填）、**厂商/来源**、**适配器类型**（必选，自动填充推荐配置模板）、**描述**。
- **配置 JSON**：因适配器而异（切换适配器类型会填入模板，可修改）。
- **凭据 JSON**（可选）：如 `{"api_key": "sk-..."}`；保存后 AES-256-GCM 加密存储，**不会回显**，仅显示已保存的键名。
- **能力标签**：逗号分隔（如 `code, review, writing, research, analysis, general`），是自动路由与工作流节点匹配的依据。
- **并发上限**（默认 1）、**优先级**（默认 5，越高越优先）、**启用**。

保存后点击卡片上的：

- **测试连接**：检查 CLI 是否存在/可认证或 API 配置是否完整，更新健康状态（在线/异常/未知）。
- **发现能力**：对支持的适配器调用 `discover()` 并合并能力标签。
- **编辑 / 禁用 / 删除**。

### 3.1 零配置体验：demo_agent

仓库自带的 Rust 演示 Agent（`target/release/demo_agent`）支持 `--mode echo|dev|review|research|write|sleep|fail|fail-once`、`--sleep-ms`、`--tag`。

```
适配器类型：generic_cli
配置 JSON：{"command": "/绝对路径/orbicrew/target/release/demo_agent", "args": ["--mode", "echo", "{{prompt}}"]}
能力标签：code, review, writing, research, analysis, general
```

可用于验证：`dev` 模式会在任务工作区写入 `demo_output_*.md`（被追踪为产物）；`fail-once` 配合 `--fail-once-file /tmp/marker` 可模拟首次失败后重试成功。

### 3.2 接入 Codex / Claude Code

- **Codex**：先在本机完成 `codex` 登录（或提供 `OPENAI_API_KEY` 凭据）。适配器类型 `codex`，配置可留空：`{}`（默认命令 `codex`，可选 `model`、`sandbox`、`extra_args`）。测试连接会检查 CLI 与登录态。
- **Claude Code**：先在本机完成 `claude` 登录。适配器类型 `claude_code`，配置如 `{"permission_mode": "acceptEdits"}`（可选 `model`、`allowed_tools`、`append_system_prompt`）。

> ⚠️ 构建环境未配置真实厂商账号，上述两个适配器「已实现未验证」；命令构造与事件解析已单测。请在具备登录态的环境中使用「测试连接」确认。

### 3.3 接入兼容 OpenAI 的模型（豆包 / 通义千问 / OpenAI）

适配器类型 `openai_compatible`，例如：

```json
// 豆包（火山方舟）
{"base_url": "https://ark.cn-beijing.volces.com/api/v3", "path": "/chat/completions", "model": "<你的推理接入点 ID>"}
// 通义千问（阿里百炼 OpenAI 兼容模式）
{"base_url": "https://dashscope.aliyuncs.com/compatible-mode/v1", "path": "/chat/completions", "model": "qwen-plus"}
// OpenAI
{"base_url": "https://api.openai.com/v1", "path": "/chat/completions", "model": "gpt-4o-mini"}
```

凭据 JSON：`{"api_key": "sk-..."}`。测试连接只需密钥非空即可（不会发起计费请求）。

### 3.4 接入 MCP / A2A / 自定义脚本

- **MCP**：`{"transport":"stdio","command":"/abs/path/mcp_echo_server","tool":"upper","arguments":{"text":"{{prompt}}"}}`，或 `{"transport":"http","url":"http://..."}`。
- **A2A**：`{"base_url":"http://remote-agent:9999"}`（自动读取 `/.well-known/agent-card.json`）。
- **任意脚本**：`generic_cli`，`command` 指向可执行文件；`prompt_via` 设为 `stdin` 可通过标准输入传提示词；退出码非 0 视为失败。
- **Sidecar 插件**：把 JSON 清单放入 `plugins/` 目录并重启服务即可在适配器列表出现（见 `docs/adapter-sdk.md`）。

---

## 4. 创建任务

进入 **新建任务**：

1. **标题**（可选）与 **任务目标（Prompt）**（必填）。可点击示例提示快速填充。
2. 选择 **执行模式**：
   - **自动路由（auto）**：不指定 Agent；系统根据提示词推断能力（或使用你填写的「能力要求」）选择最合适的 Agent。失败时自动 fallback 给其他合格 Agent，否则按重试次数重试。
   - **手动指定（manual）**：从下拉框选择具体 Agent。
   - **智能规划（auto_plan）**：提交时自动拆解为多 Agent 工作流（DAG）。
   - **自定义工作流（workflow）**：在「工作流节点 JSON」中定义节点（见下）。
3. 可选参数：**能力要求**（自动模式）、**优先级**、**超时（秒）**、**最大重试次数**、**需要人工审批**。
4. 点击 **生成执行计划** 可预览规划结果（不创建任务）；点击 **▶ 创建任务** 创建并开始调度。

### 自定义工作流 JSON 示例

```json
[
  {"node_key": "dev", "name": "开发实现", "prompt": "请实现需求：{{prompt}}", "required_capabilities": ["code"], "writes": ["src/"]},
  {"node_key": "docs", "name": "编写文档", "prompt": "请编写使用文档：{{prompt}}", "required_capabilities": ["writing"], "writes": ["docs/"]},
  {"node_key": "review", "name": "代码审查", "prompt": "请审查以下开发结果：\n{{nodes.dev.result}}\n参考文档：\n{{nodes.docs.result}}", "required_capabilities": ["review"], "depends_on": ["dev", "docs"]}
]
```

- `depends_on`：前置节点 `node_key`；无依赖节点并行执行。
- `writes`：声明写范围（如 `src/`、`docs/`、`*`）；运行中节点 `writes` 冲突时后启动的节点会等待，避免并发写冲突。
- 可指定 `agent_id` 强制某节点由固定 Agent 执行（否则按 `required_capabilities` 自动路由）。
- 节点提示词可用 `{{prompt}}`、`{{nodes.<key>.result}}`、`{{workspace}}`、`{{context}}`、`{{task_id}}`。

---

## 5. 任务详情与操作

- **状态徽章**：待审批 / 待调度 / 运行中 / 已暂停 / 已完成 / 失败 / 已取消。
- **操作按钮**（根据状态显示）：取消、暂停、恢复、重试（失败/取消后）、重新指派、删除（终态）。
- **重新指派**：下拉选择另一智能体 → 点击「重新指派」；任务改为手动指派并重新排队（仅单 Agent 任务、非运行中）。
- **审批横幅**：任务带审批时显示，可填写备注后「批准并执行」或「拒绝」。
- **执行结果**：最终结果或错误原因。
- **工作流 / DAG 流程图**：Rust 生成的 SVG 拓扑图，节点颜色表示状态（灰=待处理、紫=运行中、绿=完成、红=失败、黄=暂停/待审批）；下方为节点卡片（Agent、尝试次数、耗时、路由原因、能力、依赖、写入范围、错误与结果）。
- **执行记录**：每次尝试的时间、节点/执行者、适配器、状态、退出码、耗时、成本·Tokens、结果摘要/错误、产物标签。
- **实时日志与事件**：WebSocket 实时追加，自动滚动到底部；离线时前端轮询补齐。

---

## 6. 审批、暂停与取消

- 创建任务时勾选 **需要人工审批**：任务进入 `waiting_approval`，不占用 Agent；在任务详情或「审批」页批准后开始执行，拒绝则取消。
- **暂停**：排队中的任务直接暂停；运行中的任务需要适配器支持暂停/恢复（不支持时提示错误）。**恢复**后继续或重新排队。
- **取消**：立即置为已取消并通知运行中的适配器终止（CLI 子进程被终止）。
- 失败/取消的任务可 **重试**（重置尝试次数与已尝试 Agent 列表）。

---

## 7. 设置

- **调度默认值**（需 admin 角色）：默认超时、默认最大重试次数、自动路由开关、全局最大并发。
- **运行时信息**：版本、认证开关、数据目录、工作区根目录、插件目录、LLM 规划器配置。
- **用户管理**（认证开启时，admin 可见）：查看用户、删除用户、新增用户（viewer / operator / admin）。

---

## 8. 认证与账户

默认 `ORBICREW_AUTH_ENABLED=false`（本地免登录，拥有全部权限）。对外部署时：

```bash
export ORBICREW_AUTH_ENABLED=true
export ORBICREW_ADMIN_USER=admin
export ORBICREW_ADMIN_PASSWORD='首次启动的种子密码'
./scripts/start.sh
# 启动后修改密码（写入 SQLite，不会明文保存）
./target/release/orbicrew passwd admin '你的新密码'
```

开启后页面会先显示登录页，登录成功令牌保存在浏览器 `localStorage`（`orbicrew_token`）；侧边栏显示用户名、角色与「退出」。

> 安全提示：默认允许任意 CORS 来源、默认管理员密码为 `orbicrew`；公网部署前请修改密码、启用认证，并建议置于反向代理 / HTTPS 之后。详见 `SECURITY.md`。

---

## 9. 常见问题排查

| 现象 | 排查 |
| --- | --- |
| 页面显示「OrbiCrew API is running」而非工作台 | 未构建前端：执行 `./scripts/build_frontend.sh`，确认 `frontend/dist/index.html` 存在，或设置 `ORBICREW_FRONTEND_DIST` |
| 智能体测试连接显示异常 | 检查 `config.command` 路径是否存在、可执行；查看返回的 `auth.detail`；CLI 适配器检查登录态 |
| 任务一直 `pending` | 所有合格 Agent 都在忙或未配置对应能力的 Agent；查看总览/监控页负载；检查能力标签、并发上限、`auto_route_enabled` |
| 任务失败 `no capable agent` | 没有 Agent 声明所需能力标签；在智能体能力中添加对应标签，或修改任务的能力要求 |
| 工作流节点失败 | 在节点卡片查看错误；检查该能力的 Agent 是否可用；可重试或改派整个任务（工作流需新建任务） |
| 重启后原任务显示失败 | 正常：重启恢复会把中断任务标为 `interrupted by server restart`，点击「重试」或「重新指派」继续 |
| 端口被占用 | 设置 `ORBICREW_PORT`（和 `ORBICREW_HOST`）后重启 |
| 想重置全部数据 | 停止服务，删除 `data/` 目录后重新启动 |

更多开发者信息见 [`development.md`](development.md)、[`api.md`](api.md)、[`adapter-sdk.md`](adapter-sdk.md)。
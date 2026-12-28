# 开发者指南

面向参与 OrbiCrew 开发的工程师：环境、构建、测试、调试、发布与代码结构速查。

---

## 1. 环境要求

| 工具 | 版本 | 说明 |
| --- | --- | --- |
| Rust stable | 1.80+（CI 使用 stable；本地验证 1.100.1） | 后端 + 前端（WASM） |
| `wasm32-unknown-unknown` target | — | `scripts/build_frontend.sh` 检测并自动 `rustup target add` |
| wasm-bindgen CLI | **必须与 `Cargo.lock` 中 `wasm-bindgen` 版本一致**（当前 `0.2.131`） | 脚本优先使用 PATH 中已有版本；缺失时 `cargo install wasm-bindgen-cli --version <版本> --locked`（CI/Docker 使用预编译二进制加速） |
| 可选：Chromium + Playwright | — | 无头浏览器端到端自测（非必需） |
| 可选：Docker | — | 验证 `Dockerfile` / `docker-compose.yml` |

**不需要** Node.js / npm / 外部数据库。Windows 使用 PowerShell（`scripts/build_frontend.ps1`）与相同 Cargo 命令。

---

## 2. 常用命令

```bash
# 构建全部（WASM 前端 + release 后端二进制）
./scripts/build.sh

# 开发模式运行（debug 构建，RUST_LOG=debug）
./scripts/dev.sh

# 发布模式运行（默认读取 frontend/dist 与 target/release/orbicrew）
./scripts/start.sh

# 仅构建前端
./scripts/build_frontend.sh

# 全部测试（单元 + 集成）
./scripts/acceptance.sh        # 等价于 cargo test --workspace -- --test-threads=2

# 定向运行测试
cargo test -p orbicrew-server --lib
cargo test -p orbicrew-server --test e2e
cargo test -p orbicrew-server --test adapters
cargo test -p orbicrew-server --test auth

# 检查 WASM 前端类型（快速迭代）
cargo check -p orbicrew-frontend --target wasm32-unknown-unknown

# 后端 release 二进制
cargo build --release --bins -p orbicrew-server
```

**注意**：集成测试会启动真实服务器、SQLite 与子进程；建议 `--test-threads=2`（默认并发下也通过，但降低并发更稳）。首次运行测试需先编译 binaries，`CARGO_BIN_EXE_*` 由 Cargo 自动提供。

---

## 3. 环境变量（开发）

复制 `.env.example` 为 `.env`（脚本不自动加载 `.env`，请 `export` 或使用 `direnv`/`source .env`）。常用：

```bash
export ORBICREW_DATA_DIR=/tmp/orbicrew-dev   # 与生产数据隔离
export ORBICREW_PORT=8000
export ORBICREW_AUTH_ENABLED=true            # 调试认证/RBAC 时开启
export RUST_LOG=orbicrew_server=debug,tower_http=info
```

完整配置见 `README.md` § 配置项 与 `.env.example`。

---

## 4. 代码结构速查

### 后端 `backend/src`

| 文件 | 职责 | 修改时注意 |
| --- | --- | --- |
| `lib.rs` | `build_router(state)`：全部 `/api` 路由、CORS、Trace、auth 中间件、`ServeDir` 静态托管 / `no_frontend` | 新增路由在此挂载 |
| `main.rs` | 入口、`--version/--help`、`orbicrew passwd`、启动 Orchestrator、优雅关闭 | — |
| `config.rs` | `Settings::load()` 环境变量 | 新增配置项同时更新 `.env.example` |
| `db.rs` | `init_pool`、`SCHEMA`、`seed`、`get_setting/set_setting/audit` | 改表结构需同步 `migrations/0001_init.sql` 与文档 |
| `models.rs` | `sqlx::FromRow` 行结构体 | 字段与表一致 |
| `crypto.rs` | AES-256-GCM、PBKDF2、HMAC token | 有单元测试 `password_and_token`、`secrets_roundtrip` |
| `routing.rs` | 能力推断、`select_agent`、`has_capable_agent`、写冲突 | 有 4 个单元测试 |
| `planner.rs` | 启发式与 LLM 规划、`validate_plan_nodes`、角色指派 | 有 3 个单元测试 |
| `scheduler.rs` | `Orchestrator`：调度循环、单任务、工作流、重试/fallback、控制、恢复、聚合 | **核心**；改动需跑全部 e2e 测试 |
| `events.rs` | `EventBus`（broadcast 2048） | — |
| `api/*.rs` | REST handlers 与 `auth_mw` | 新接口用 `ApiError` 返回错误 |
| `adapters/mod.rs` | `AgentAdapter` trait、`AdapterRegistry`、模板变量、`Capability` | 新增内置适配器在此注册 |
| `adapters/process.rs` | 子进程流式运行器（stdout/stderr→事件、超时、取消、暂停） | — |
| `adapters/*.rs` | 各适配器实现与单测 | 见 `docs/adapter-sdk.md` |
| `bin/demo_agent.rs` | 确定性演示/测试 CLI Agent | e2e 测试依赖，改动保持兼容 |
| `bin/example_plugin.rs` | Sidecar 插件参考实现 | — |
| `bin/mcp_echo_server.rs` | MCP stdio 测试服务器 | — |

### 前端 `frontend/src`（纯 Rust WASM）

| 文件 | 职责 |
| --- | --- |
| `lib.rs` | `#[wasm_bindgen(start)]`、SHELL、事件委托（`data-action` / `data-onchange` / 键盘）、`boot_after_auth()`、`toast()` |
| `dom.rs` | DOM 助手与格式化（`esc` 必须用于所有动态内容） |
| `api.rs` | fetch 封装（Bearer token、401 处理） |
| `state.rs` | `thread_local! AppState`、localStorage 令牌（`orbicrew_token`） |
| `ws.rs` | WebSocket 连接、3 秒重连、事件分发 |
| `router.rs` | hash 路由、侧边栏、10s tick、WS 事件防抖刷新 |
| `dag.rs` | Rust 生成 SVG DAG（分层、贝塞尔边、状态样式） |
| `pages/mod.rs` | 公共组件（header/loading/error/empty/badge/chips/status_label 等） |
| `pages/*.rs` | 各页面 `load()/render()` 及动作函数 |
| `../static/index.html` `../static/style.css` | 静态壳与手写暗色样式 |

**约定**

- HTML 均通过 Rust `format!` 生成；新增 `data-action` 需在 `lib.rs::handle_action` 中处理，`data-onchange` 在 `handle_change` 中处理。
- 动态文本必须 `esc()`；raw string 若包含 `"#`（如 `href="#/tasks"`、`fill="#475569"`）必须用 `r##"…"##`。
- 前端 `format!` 字符串里的字面量花括号（例如 JSON 模板）写成 `{{` / `}}`。
- `web-sys` 新 API 需在 `frontend/Cargo.toml` 的 `features` 中启用（feature 名为 camelCase 转 snake_case 后的 `web_sys` 方法名派生，例如 `WebSocket`、`MessageEvent`；早期误写 `Console` 导致依赖解析失败的教训）。
- `wasm-bindgen-cli` 与 `Cargo.lock` 中 `wasm-bindgen` 版本必须一致，升级依赖后重装 CLI；`Cargo.toml` 的 release profile 保留了自定义段（`strip = "debuginfo"`），若改为 `strip = true`，wasm-bindgen 会警告缺少 `target_features`。
- 修改前端后：`cargo check -p orbicrew-frontend --target wasm32-unknown-unknown` → `./scripts/build_frontend.sh` → 刷新浏览器验证。

---

## 5. 测试策略

1. **单元测试**（`cargo test -p orbicrew-server --lib`）：纯函数与解析器（JSONL 事件、能力推断、路由、规划、DAG 校验、加密）。
2. **集成测试**（`backend/tests/`）：
   - `common/mod.rs` 提供 `TestServer::start(name)` / `start_with(name, TestConfig { auth_enabled, plugins })`：临时目录 + SQLite + 真实 `build_router` + 真实 `Orchestrator::start()`，随机端口；辅助方法 `create_agent/create_task/wait_task/task/events/get/post/...`。
   - `e2e.rs`：10 个场景（手动、自动路由、并行 DAG、开发→审查、重试、fallback、审批/暂停/恢复/取消、重启恢复、事件总线、插件）。
   - `adapters.rs`：MCP stdio（真实 `mcp_echo_server`）、本地 Mock HTTP 服务覆盖 OpenAI/Anthropic/A2A/HTTP API、混合自动路由。
   - `auth.rs`：认证开启后的登录、令牌、RBAC 403/401、审计。
   - 新增测试请复用 `common` 工具函数，勿共享全局状态；测试用临时目录位于系统 temp，可忽略清理。
3. **前端端到端（可选手工）**：启动服务后用 Playwright/Puppeteer 打开页面，验证添加智能体 → 测试连接 → 创建任务 → 详情 → 各页面 → 刷新无控制台错误。
4. **提交前**：`cargo test --workspace -- --test-threads=2`、`./scripts/build_frontend.sh`（若改前端）、`cargo build --release --bins -p orbicrew-server`。

---

## 6. 调试技巧

- 后端日志：`RUST_LOG=orbicrew_server=debug,tower_http=info ./scripts/dev.sh`；事件和 adapter 日志也会写入 `task_events` 与任务详情页。
- 查看任务事件：`curl -s http://127.0.0.1:8000/api/tasks/<id>/events | jq`。
- 插件调试：手动模拟协议——`echo '{"action":"submit","request":{"prompt":"hi","task_id":"t1"}}' | ./target/debug/example_plugin`。
- MCP 调试：`echo '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' | ./target/debug/mcp_echo_server`。
- 前端调试：浏览器 DevTools Console（`console.error` 会显示 panic/钩子信息；`wasm-bindgen` panic 经 `console_error_panic_hook` 输出），Network 查看 `/api/*` 与 `/api/ws`。
- 认证调试：认证开启后若前端 401，会清除本地令牌并展示登录页；可用 `curl -H "Authorization: Bearer $TOKEN"` 单独验证接口。
- 端口占用：`ORBICREW_PORT=18123`。

---

## 7. CI / CD 与发布

`.github/workflows/ci.yml`：

- `test`：`cargo test --workspace -- --test-threads=2` + `cargo build --release --bins -p orbicrew-server`。
- `frontend`：安装 `wasm32-unknown-unknown` 与匹配版本的 `wasm-bindgen` 预编译 CLI → `./scripts/build_frontend.sh` → 检查产物存在。
- `fmt`（advisory，`continue-on-error`）：`cargo fmt --all -- --check` + `cargo clippy --workspace --all-targets -- -D warnings`。

发布检查清单：

1. 更新 `Cargo.toml` 版本（workspace `version`）与 `CHANGELOG.md`。
2. `./scripts/build.sh` 与 `./scripts/acceptance.sh` 全部通过。
3. 用 release 二进制做一次浏览器端到端（参考 `docs/acceptance.md` §3）。
4. 更新 `docs/acceptance.md` 中的版本/日期/结果。
5. 打 tag（`vX.Y.Z`），在 GitHub Releases 上传 `orbicrew` / `demo_agent` / `example_plugin` / `mcp_echo_server` 与 `frontend/dist` 压缩包（如提供）。

---

## 8. 数据库变更

当前采用「启动时幂等建表」：修改 `backend/src/db.rs` 的 `SCHEMA`（`CREATE TABLE IF NOT EXISTS`）。对已有数据库的列变更，请：

1. 修改 `SCHEMA` 中建表语句（新库直接生效）；
2. 在 `db::init_pool` 之后追加幂等的 `ALTER TABLE … ADD COLUMN`（捕获「duplicate column」错误）或版本化迁移逻辑；
3. 同步更新 `backend/migrations/0001_init.sql`（参考）与 `docs/architecture.md` 数据模型表。

---

## 9. 已知开发注意事项

- 每次新的 Bash 会话需 `export PATH="$HOME/.cargo/bin:$PATH"`（云主机环境）。
- 停止后台服务用 `pgrep -a orbicrew` 找到 PID 后 `kill <pid>`；避免 `pkill -f` 误杀当前命令。
- 运行真实服务前确认端口未被占用（`ss -ltnp | grep <port>`）。
- `frontend/dist/` 与 `data/` 已在 `.gitignore` 中，不要提交构建产物或数据库。
- 任何 `secrets` 都不得出现在日志、测试断言输出或提交历史中。
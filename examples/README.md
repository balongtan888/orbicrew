# Examples

## 1. Sidecar plugin adapter (no core changes)

`example_plugin` is a tiny Rust binary that implements the OrbiCrew sidecar
protocol (one JSON request line on stdin → newline-delimited JSON events +
result on stdout).

```bash
# 1. build the bundled binaries
cargo build --release --bins -p orbicrew-server

# 2. register the plugin by dropping a manifest into the plugins dir
cp examples/plugin-manifest.json plugins/example_sidecar.json
# edit "command[0]" to the absolute path of target/release/example_plugin

# 3. start OrbiCrew — GET /api/adapters now lists "example_sidecar"
./scripts/start.sh
```

Then create an agent with adapter type `example_sidecar` (e.g. from the
**Agents → 添加智能体** page) and run a task. The scheduler treats it exactly
like a built-in adapter; no Rust code changes or recompilation are required.

## 2. Custom CLI agent (generic_cli)

Any executable that reads a prompt and writes its answer to stdout is an agent:

```bash
# create an agent via REST
curl -X POST http://127.0.0.1:8000/api/agents \
  -H 'Content-Type: application/json' \
  -d '{
    "name": "My CLI Agent",
    "adapter_type": "generic_cli",
    "config": {
      "command": "/usr/local/bin/my-agent",
      "args": ["--mode", "run", "{{prompt}}"],
      "success_exit_codes": [0]
    },
    "capabilities": ["code", "writing"],
    "priority": 8,
    "concurrency_limit": 2
  }'
```

Use `"prompt_via": "stdin"` to pipe the prompt instead of passing it as an
argument. `env` entries and `secrets` (stored encrypted, injected as
`ORBICREW_SECRET_*` env vars) are supported.

## 3. OpenAI-compatible endpoint (OpenAI / 豆包 / 通义百炼 / gateways)

```json
{
  "name": "Doubao (Volcengine Ark)",
  "adapter_type": "openai_compatible",
  "config": {
    "base_url": "https://ark.cn-beijing.volces.com/api/v3",
    "path": "/chat/completions",
    "model": "<your-endpoint-id>"
  },
  "secrets": { "api_key": "sk-..." },
  "capabilities": ["general", "writing", "analysis"]
}
```

## 4. MCP server

```json
{
  "name": "Local MCP",
  "adapter_type": "mcp",
  "config": {
    "transport": "stdio",
    "command": "/absolute/path/to/mcp_echo_server",
    "tool": "upper",
    "arguments": { "text": "{{prompt}}" }
  },
  "capabilities": ["general"]
}
```

## 5. A2A agent

```json
{
  "name": "Remote A2A Agent",
  "adapter_type": "a2a",
  "config": { "base_url": "http://localhost:9999" },
  "capabilities": ["research"]
}
```

OrbiCrew fetches `{base_url}/.well-known/agent-card.json`, resolves the RPC
endpoint from the card and sends `message/send` (JSON-RPC 2.0).

## 6. Workflow task (DAG)

```bash
curl -X POST http://127.0.0.1:8000/api/tasks \
  -H 'Content-Type: application/json' \
  -d '{
    "title": "Feature with review",
    "prompt": "给配置模块增加环境变量校验",
    "mode": "workflow",
    "nodes": [
      {"node_key": "dev", "name": "开发", "prompt": "{{prompt}}", "required_capabilities": ["code"], "writes": ["src/"]},
      {"node_key": "review", "name": "审查", "prompt": "请审查：\n{{nodes.dev.result}}", "required_capabilities": ["review"], "depends_on": ["dev"]}
    ]
  }'
```

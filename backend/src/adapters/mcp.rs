//! MCP (Model Context Protocol) adapter.
//!
//! Connects to a single MCP server (stdio subprocess or Streamable HTTP) and
//! invokes one tool per task. JSON-RPC 2.0, protocol version 2025-11-25 by
//! default (compatible with older versions that accept initialize + tools/*).

use async_trait::async_trait;
use serde_json::{json, Value};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use super::{
    base_vars, cfg_str, cfg_str_or, cfg_vec_str, command_exists, env_map, render_value,
    secrets_map, AdapterEvent, AdapterInfo, AgentAdapter, AuthStatus, Capability, RunRequest,
    RunResult,
};

pub fn info() -> AdapterInfo {
    AdapterInfo {
        adapter_type: "mcp".into(),
        name: "MCP Tool Agent".into(),
        description: "Call a tool on an MCP server (stdio subprocess or Streamable HTTP) via JSON-RPC 2.0: initialize → tools/list → tools/call.".into(),
        capabilities: vec![Capability::Submit, Capability::Cancel, Capability::Discover, Capability::HealthCheck],
        config_schema: json!({
            "type": "object",
            "properties": {
                "transport": {"type": "string", "enum": ["stdio", "http"], "default": "stdio"},
                "command": {"type": "string", "description": "stdio: server executable"},
                "args": {"type": "array", "items": {"type": "string"}},
                "env": {"type": "object"},
                "url": {"type": "string", "description": "http: Streamable HTTP MCP endpoint"},
                "headers": {"type": "object"},
                "tool": {"type": "string", "description": "Tool name to call (default: first tool from tools/list)"},
                "arguments": {"description": "JSON arguments template; supports {{prompt}} etc. Default inferred from the tool input schema"},
                "protocol_version": {"type": "string", "default": "2025-11-25"}
            }
        }),
        secrets_schema: json!({"type": "object", "description": "Extra HTTP headers, e.g. Authorization"}),
    }
}

struct StdioClient {
    child: Child,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
    next_id: u64,
}

impl StdioClient {
    async fn start(config: &Value) -> Result<Self, String> {
        let command = cfg_str(config, "command")
            .ok_or_else(|| "mcp stdio: config.command is required".to_string())?;
        let mut cmd = Command::new(&command);
        cmd.args(cfg_vec_str(config, "args"));
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for (k, v) in env_map(config, "env") {
            cmd.env(k, v);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("spawn MCP server `{command}`: {e}"))?;
        let stdin = child.stdin.take().ok_or("mcp: no stdin")?;
        let stdout = child.stdout.take().ok_or("mcp: no stdout")?;
        Ok(Self {
            child,
            stdin,
            reader: BufReader::new(stdout),
            next_id: 1,
        })
    }

    async fn send(&mut self, msg: &Value) -> Result<(), String> {
        let mut s = serde_json::to_string(msg).map_err(|e| e.to_string())?;
        s.push('\n');
        self.stdin
            .write_all(s.as_bytes())
            .await
            .map_err(|e| format!("mcp write: {e}"))?;
        self.stdin.flush().await.map_err(|e| e.to_string())?;
        Ok(())
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await?;
        let mut line = String::new();
        for _ in 0..2000 {
            line.clear();
            let n = self
                .reader
                .read_line(&mut line)
                .await
                .map_err(|e| format!("mcp read: {e}"))?;
            if n == 0 {
                return Err("MCP server closed stdout".into());
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            if v.get("id").and_then(|i| i.as_u64()) == Some(id) {
                if let Some(err) = v.get("error") {
                    return Err(format!("MCP error: {err}"));
                }
                return Ok(v.get("result").cloned().unwrap_or(Value::Null));
            }
        }
        Err("MCP response not received".into())
    }

    async fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
            .await
    }

    async fn close(mut self) {
        let _ = self.child.kill().await;
    }
}

struct HttpMcp {
    client: reqwest::Client,
    url: String,
    headers: Vec<(String, String)>,
    session_id: Option<String>,
    next_id: u64,
}

impl HttpMcp {
    fn new(config: &Value, secrets: &Value) -> Result<Self, String> {
        let url =
            cfg_str(config, "url").ok_or_else(|| "mcp http: config.url is required".to_string())?;
        let mut headers = env_map(config, "headers");
        headers.extend(secrets_map(secrets));
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            client,
            url,
            headers,
            session_id: None,
            next_id: 1,
        })
    }

    async fn post(&mut self, msg: &Value) -> Result<Option<Value>, String> {
        let mut b = self
            .client
            .post(&self.url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream");
        for (k, v) in &self.headers {
            b = b.header(k, v);
        }
        if let Some(sid) = &self.session_id {
            b = b.header("Mcp-Session-Id", sid);
        }
        let resp = b
            .json(msg)
            .send()
            .await
            .map_err(|e| format!("mcp http: {e}"))?;
        if let Some(sid) = resp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
        {
            self.session_id = Some(sid.to_string());
        }
        let status = resp.status();
        let ct = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(format!(
                "MCP HTTP {}: {}",
                status.as_u16(),
                super::process::tail(&text, 300)
            ));
        }
        if msg.get("id").is_none() {
            return Ok(None); // notification
        }
        if ct.contains("text/event-stream") {
            for line in text.lines() {
                if let Some(data) = line.strip_prefix("data:") {
                    if let Ok(v) = serde_json::from_str::<Value>(data.trim()) {
                        return Ok(Some(v));
                    }
                }
            }
            return Err("MCP HTTP: empty SSE response".into());
        }
        serde_json::from_str::<Value>(&text)
            .map(Some)
            .map_err(|e| format!("MCP HTTP invalid JSON: {e}"))
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let resp = self
            .post(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await?
            .ok_or_else(|| "MCP HTTP: no response".to_string())?;
        if let Some(err) = resp.get("error") {
            return Err(format!("MCP error: {err}"));
        }
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }

    async fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        let _ = self
            .post(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
            .await?;
        Ok(())
    }
}

#[allow(clippy::large_enum_variant)]
enum Session {
    Stdio(StdioClient),
    Http(HttpMcp),
}

impl Session {
    async fn open(config: &Value, secrets: &Value) -> Result<Self, String> {
        match cfg_str_or(config, "transport", "stdio").as_str() {
            "http" | "streamable_http" => Ok(Session::Http(HttpMcp::new(config, secrets)?)),
            _ => Ok(Session::Stdio(StdioClient::start(config).await?)),
        }
    }
    async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        match self {
            Session::Stdio(c) => c.request(method, params).await,
            Session::Http(c) => c.request(method, params).await,
        }
    }
    async fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        match self {
            Session::Stdio(c) => c.notify(method, params).await,
            Session::Http(c) => c.notify(method, params).await,
        }
    }
    async fn initialize(&mut self, protocol_version: &str) -> Result<Value, String> {
        let res = self
            .request(
                "initialize",
                json!({
                    "protocolVersion": protocol_version,
                    "capabilities": {},
                    "clientInfo": {"name": "orbicrew", "version": env!("CARGO_PKG_VERSION")}
                }),
            )
            .await?;
        let _ = self.notify("notifications/initialized", json!({})).await;
        Ok(res)
    }
    async fn close(self) {
        if let Session::Stdio(c) = self {
            c.close().await;
        }
    }
}

pub fn extract_tool_result(result: &Value) -> (String, bool) {
    let is_err = result
        .get("isError")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let mut parts = Vec::new();
    if let Some(arr) = result.get("content").and_then(|c| c.as_array()) {
        for item in arr {
            if item.get("type").and_then(|t| t.as_str()) == Some("text") {
                if let Some(t) = item.get("text").and_then(|t| t.as_str()) {
                    parts.push(t.to_string());
                }
            } else {
                parts.push(item.to_string());
            }
        }
    }
    if parts.is_empty() {
        if let Some(sc) = result.get("structuredContent") {
            parts.push(serde_json::to_string_pretty(sc).unwrap_or_else(|_| sc.to_string()));
        }
    }
    (parts.join("\n"), is_err)
}

fn build_arguments(config: &Value, req: &RunRequest, tool: &Value) -> Value {
    if let Some(tpl) = config.get("arguments") {
        return render_value(tpl, &base_vars(req));
    }
    if let Some(props) = tool
        .pointer("/inputSchema/properties")
        .and_then(|v| v.as_object())
    {
        for key in ["prompt", "query", "text", "input", "message", "task"] {
            if props.contains_key(key) {
                return json!({ key: req.prompt });
            }
        }
        if props.len() == 1 {
            let k = props.keys().next().unwrap().clone();
            return json!({ k: req.prompt });
        }
    }
    json!({"prompt": req.prompt})
}

async fn run_tool(
    req: RunRequest,
    config: Value,
    secrets: Value,
    tx: UnboundedSender<AdapterEvent>,
) -> RunResult {
    let protocol_version = cfg_str_or(&config, "protocol_version", "2025-11-25");
    let mut session = match Session::open(&config, &secrets).await {
        Ok(s) => s,
        Err(e) => return RunResult::fail(e),
    };
    if let Err(e) = session.initialize(&protocol_version).await {
        session.close().await;
        return RunResult::fail(e);
    }
    let _ = tx.send(AdapterEvent::Log("MCP initialized; listing tools".into()));
    let tools_res = match session.request("tools/list", json!({})).await {
        Ok(v) => v,
        Err(e) => {
            session.close().await;
            return RunResult::fail(e);
        }
    };
    let tools = tools_res
        .get("tools")
        .and_then(|t| t.as_array())
        .cloned()
        .unwrap_or_default();
    let tool = if let Some(name) = cfg_str(&config, "tool") {
        tools
            .iter()
            .find(|t| t.get("name").and_then(|n| n.as_str()) == Some(name.as_str()))
            .cloned()
    } else {
        tools.first().cloned()
    };
    let Some(tool) = tool else {
        session.close().await;
        return RunResult::fail("MCP: no matching tool available on server");
    };
    let tool_name = tool
        .get("name")
        .and_then(|n| n.as_str())
        .unwrap_or("")
        .to_string();
    let arguments = build_arguments(&config, &req, &tool);
    let _ = tx.send(AdapterEvent::Log(format!(
        "MCP tools/call {tool_name} args={arguments}"
    )));
    let call_res = match session
        .request(
            "tools/call",
            json!({"name": tool_name, "arguments": arguments}),
        )
        .await
    {
        Ok(v) => v,
        Err(e) => {
            session.close().await;
            return RunResult::fail(e);
        }
    };
    session.close().await;
    let (text, is_err) = extract_tool_result(&call_res);
    if is_err {
        return RunResult {
            success: false,
            output: text.clone(),
            error: Some(if text.is_empty() {
                "MCP tool returned isError".into()
            } else {
                text
            }),
            raw: Some(call_res),
            ..Default::default()
        };
    }
    RunResult {
        success: true,
        output: text,
        raw: Some(call_res),
        ..Default::default()
    }
}

pub struct McpAdapter {
    config: Value,
    secrets: Value,
    cancel_token: CancellationToken,
}

impl McpAdapter {
    pub fn new(config: Value, secrets: Value) -> Self {
        Self {
            config,
            secrets,
            cancel_token: CancellationToken::new(),
        }
    }
}

#[async_trait]
impl AgentAdapter for McpAdapter {
    fn info(&self) -> AdapterInfo {
        info()
    }

    async fn check_auth(&self) -> AuthStatus {
        match cfg_str_or(&self.config, "transport", "stdio").as_str() {
            "http" | "streamable_http" => {
                if cfg_str(&self.config, "url").is_some() {
                    AuthStatus::ok("MCP HTTP endpoint configured")
                } else {
                    AuthStatus::not_installed("config.url is required for http transport")
                }
            }
            _ => match cfg_str(&self.config, "command") {
                Some(cmd) if command_exists(&cmd) => {
                    AuthStatus::ok(format!("MCP stdio command `{cmd}` found"))
                }
                Some(cmd) => AuthStatus::not_installed(format!("`{cmd}` not found in PATH")),
                None => AuthStatus::not_installed("config.command is required for stdio transport"),
            },
        }
    }

    async fn discover(&self) -> Vec<String> {
        let protocol_version = cfg_str_or(&self.config, "protocol_version", "2025-11-25");
        let Ok(mut session) = Session::open(&self.config, &self.secrets).await else {
            return Vec::new();
        };
        if session.initialize(&protocol_version).await.is_err() {
            session.close().await;
            return Vec::new();
        }
        let res = session
            .request("tools/list", json!({}))
            .await
            .unwrap_or(Value::Null);
        session.close().await;
        res.get("tools")
            .and_then(|t| t.as_array())
            .map(|tools| {
                tools
                    .iter()
                    .filter_map(|t| {
                        t.get("name")
                            .and_then(|n| n.as_str())
                            .map(|n| format!("mcp:{n}"))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    async fn submit(&self, req: RunRequest, tx: UnboundedSender<AdapterEvent>) -> RunResult {
        tokio::select! {
            _ = self.cancel_token.cancelled() => RunResult { success: false, error: Some("cancelled".into()), ..Default::default() },
            r = run_tool(req, self.config.clone(), self.secrets.clone(), tx) => r,
        }
    }

    async fn cancel(&self) -> Result<(), String> {
        self.cancel_token.cancel();
        Ok(())
    }
}

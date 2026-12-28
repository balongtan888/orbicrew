//! mcp_echo_server — minimal MCP (Model Context Protocol) stdio server used in tests/demos.
//! Implements JSON-RPC line protocol: initialize, tools/list, tools/call.

use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::time::Duration;

fn main() {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(t) else {
            continue;
        };
        let id = req.get("id").cloned();
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let Some(id) = id else { continue }; // notification
        let result = match method {
            "initialize" => json!({
                "protocolVersion": "2025-11-25",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "orbicrew-mcp-echo", "version": "0.1.0"}
            }),
            "tools/list" => json!({"tools": [
                {"name": "echo", "description": "Echo text back", "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]}},
                {"name": "upper", "description": "Uppercase text", "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]}},
                {"name": "slow", "description": "Sleep then echo", "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}, "ms": {"type": "integer"}}, "required": ["text"]}}
            ]}),
            "tools/call" => {
                let name = req
                    .pointer("/params/name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let args = req
                    .pointer("/params/arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let text = args
                    .get("text")
                    .or_else(|| args.get("prompt"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                match name {
                    "echo" => {
                        json!({"content": [{"type": "text", "text": format!("[mcp-echo] {text}")}], "isError": false})
                    }
                    "upper" => {
                        json!({"content": [{"type": "text", "text": text.to_uppercase()}], "isError": false})
                    }
                    "slow" => {
                        let ms = args.get("ms").and_then(|v| v.as_u64()).unwrap_or(3000);
                        std::thread::sleep(Duration::from_millis(ms));
                        json!({"content": [{"type": "text", "text": format!("[mcp-slow] {text}")}], "isError": false})
                    }
                    other => {
                        json!({"content": [{"type": "text", "text": format!("unknown tool: {other}")}], "isError": true})
                    }
                }
            }
            _ => json!({}),
        };
        let resp = json!({"jsonrpc": "2.0", "id": id, "result": result});
        let _ = writeln!(out, "{resp}");
        let _ = out.flush();
    }
}

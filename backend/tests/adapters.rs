//! Adapter-level integration tests: MCP (stdio JSON-RPC), OpenAI-compatible,
//! Anthropic, A2A, generic HTTP API — all against local mock servers.

mod common;

use axum::extract::Json as AxJson;
use axum::routing::{get, post};
use axum::{Json, Router};
use common::{demo_cli_agent, start};
use serde_json::{json, Value};
use std::time::Duration;

async fn start_mock() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let card_base = base.clone();
    let app = Router::new()
        .route(
            "/v1/chat/completions",
            post(|| async {
                Json(json!({
                    "id": "chatcmpl-mock",
                    "object": "chat.completion",
                    "choices": [{"index": 0, "message": {"role": "assistant", "content": "openai-mock: pong"}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 5, "completion_tokens": 3, "total_tokens": 8}
                }))
            }),
        )
        .route(
            "/v1/messages",
            post(|| async {
                Json(json!({
                    "id": "msg_mock",
                    "type": "message",
                    "role": "assistant",
                    "model": "claude-mock",
                    "content": [{"type": "text", "text": "anthropic-mock: pong"}],
                    "usage": {"input_tokens": 4, "output_tokens": 2}
                }))
            }),
        )
        .route(
            "/.well-known/agent-card.json",
            get(move || {
                let b = card_base.clone();
                async move {
                    Json(json!({
                        "name": "Mock A2A Agent",
                        "description": "local mock",
                        "url": format!("{b}/a2a-rpc"),
                        "version": "0.1.0",
                        "capabilities": {},
                        "defaultInputModes": ["text"],
                        "defaultOutputModes": ["text"],
                        "skills": []
                    }))
                }
            }),
        )
        .route(
            "/a2a-rpc",
            post(|AxJson(req): AxJson<Value>| async move {
                let id = req.get("id").cloned().unwrap_or(json!(1));
                let method = req["method"].as_str().unwrap_or("");
                let prompt = req
                    .pointer("/params/message/parts/0/text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let text = if method == "message/send" {
                    format!("a2a-mock: {prompt}")
                } else {
                    format!("unexpected method {method}")
                };
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "id": "a2a-task-1",
                        "contextId": "ctx-1",
                        "status": {"state": "completed", "message": {"role": "agent", "parts": [{"kind": "text", "text": text}]}},
                        "artifacts": []
                    }
                }))
            }),
        )
        .route(
            "/huge",
            get(|| async { "x".repeat(8 * 1024 * 1024 + 1024) }),
        )
        .route(
            "/custom",
            post(|AxJson(body): AxJson<Value>| async move {
                let prompt = body["prompt"].as_str().unwrap_or("").to_string();
                let task = body["task_id"].as_str().unwrap_or("").to_string();
                Json(json!({"ok": true, "data": {"result": format!("http-mock: {prompt} (task {task})")}}))
            }),
        );
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    base
}

#[tokio::test]
async fn mcp_stdio_adapter_calls_tools() {
    let srv = start("mcp").await;
    let mcp = srv.mcp_echo_server();

    let upper = srv
        .create_agent(json!({
            "name": "MCP Upper",
            "vendor": "OrbiCrew",
            "adapter_type": "mcp",
            "config": {
                "transport": "stdio",
                "command": mcp,
                "args": [],
                "tool": "upper",
                "arguments": {"text": "{{prompt}}"}
            },
            "capabilities": ["code", "general"],
            "priority": 10
        }))
        .await;
    let (st, health) = srv
        .post(&format!("/api/agents/{upper}/test-connection"), json!({}))
        .await;
    assert_eq!(st, 200, "{health}");
    assert_eq!(health["health"], "healthy", "{health}");

    let t1 = srv
        .create_task(json!({"prompt": "hello mcp", "mode": "manual", "agent_id": upper}))
        .await;
    let d1 = srv
        .wait_task(&t1, &["completed", "failed"], Duration::from_secs(20))
        .await;
    assert_eq!(d1["status"], "completed", "{d1}");
    assert_eq!(d1["result"], "HELLO MCP");
    assert_eq!(d1["runs"][0]["adapter_type"], "mcp");

    // Default argument inference from the tool's input schema (`text` property).
    let echo = srv
        .create_agent(json!({
            "name": "MCP Echo",
            "adapter_type": "mcp",
            "config": {"command": mcp, "tool": "echo"},
            "capabilities": ["general"],
            "priority": 5
        }))
        .await;
    let t2 = srv
        .create_task(json!({"prompt": "ping", "mode": "manual", "agent_id": echo}))
        .await;
    let d2 = srv
        .wait_task(&t2, &["completed", "failed"], Duration::from_secs(20))
        .await;
    assert_eq!(d2["status"], "completed", "{d2}");
    assert_eq!(d2["result"], "[mcp-echo] ping");
}

#[tokio::test]
async fn vendor_http_protocol_adapters_against_mock_endpoints() {
    let srv = start("vendor").await;
    let mock = start_mock().await;

    let openai = srv
        .create_agent(json!({
            "name": "OpenAI Compatible",
            "vendor": "Mock",
            "adapter_type": "openai_compatible",
            "config": {"base_url": format!("{mock}/v1"), "path": "/chat/completions", "model": "mock-model", "system_prompt": "be brief"},
            "secrets": {"api_key": "sk-test-openai"},
            "capabilities": ["general", "chat"],
            "priority": 10
        }))
        .await;
    let anthropic = srv
        .create_agent(json!({
            "name": "Anthropic API",
            "vendor": "Mock",
            "adapter_type": "anthropic_api",
            "config": {"base_url": mock, "model": "claude-mock", "max_tokens": 128},
            "secrets": {"api_key": "sk-ant-test"},
            "capabilities": ["analysis"],
            "priority": 10
        }))
        .await;
    let a2a = srv
        .create_agent(json!({
            "name": "A2A Agent",
            "vendor": "Mock",
            "adapter_type": "a2a",
            "config": {"base_url": mock},
            "capabilities": ["research"],
            "priority": 10
        }))
        .await;
    let http_api = srv
        .create_agent(json!({
            "name": "HTTP API",
            "vendor": "Mock",
            "adapter_type": "http_api",
            "config": {
                "url": format!("{mock}/custom"),
                "method": "POST",
                "body": {"prompt": "{{prompt}}", "task_id": "{{task_id}}"},
                "response_path": "data.result"
            },
            "capabilities": ["writing"],
            "priority": 10
        }))
        .await;

    // Secrets are encrypted at rest and never echoed back in cleartext.
    let (_, oa) = srv.get(&format!("/api/agents/{openai}")).await;
    assert_eq!(oa["agent"]["secret_keys"], json!(["api_key"]));
    assert_eq!(oa["agent"]["has_secrets"], true);
    assert!(
        !oa.to_string().contains("sk-test-openai"),
        "secret leaked in API response: {oa}"
    );
    let (st, health) = srv
        .post(&format!("/api/agents/{openai}/test-connection"), json!({}))
        .await;
    assert_eq!(st, 200);
    assert_eq!(health["health"], "healthy", "{health}");

    for (agent_id, prompt, needle) in [
        (openai, "say pong", "openai-mock: pong"),
        (anthropic, "say pong", "anthropic-mock: pong"),
        (a2a, "say pong", "a2a-mock: say pong"),
        (http_api, "hello http", "http-mock: hello http"),
    ] {
        let tid = srv
            .create_task(json!({"prompt": prompt, "mode": "manual", "agent_id": agent_id}))
            .await;
        let done = srv
            .wait_task(&tid, &["completed", "failed"], Duration::from_secs(20))
            .await;
        assert_eq!(done["status"], "completed", "agent {agent_id} -> {done}");
        let result = done["result"].as_str().unwrap_or("");
        assert!(
            result.contains(needle),
            "expected `{needle}` in `{result}` for agent {agent_id}"
        );
    }

    // Token / cost accounting from vendor responses lands in dashboard usage.
    let (_, dash) = srv.get("/api/dashboard").await;
    assert!(
        dash["usage"]["tokens"].as_i64().unwrap_or(0) >= 12,
        "usage: {dash}"
    );
    let (_, tasks) = srv.get("/api/tasks?limit=20").await;
    assert_eq!(tasks["total"].as_i64().unwrap_or(0), 4);
}

#[tokio::test]
async fn auto_route_can_pick_protocol_and_cli_agents_by_capability() {
    let srv = start("mixed-route").await;
    let demo = srv.demo_agent();
    let mock = start_mock().await;
    srv.create_agent(demo_cli_agent(
        &demo,
        "CLI Coder",
        &["code"],
        5,
        &["--mode", "echo", "--tag", "cli"],
    ))
    .await;
    srv.create_agent(json!({
        "name": "A2A Researcher",
        "adapter_type": "a2a",
        "config": {"base_url": mock},
        "capabilities": ["research"],
        "priority": 10
    }))
    .await;

    let t = srv
        .create_task(json!({"prompt": "请调研多智能体协议并整理资料", "mode": "auto"}))
        .await;
    let d = srv
        .wait_task(&t, &["completed", "failed"], Duration::from_secs(20))
        .await;
    assert_eq!(d["status"], "completed", "{d}");
    assert_eq!(d["agent_name"], "A2A Researcher", "{d}");
    assert!(d["result"].as_str().unwrap().contains("a2a-mock"));
}

#[tokio::test]
async fn http_api_adapter_rejects_oversized_response() {
    let srv = start("http-huge").await;
    let mock = start_mock().await;
    let agent = srv
        .create_agent(json!({
            "name": "Huge HTTP",
            "vendor": "Mock",
            "adapter_type": "http_api",
            "config": {"url": format!("{mock}/huge"), "method": "GET"},
            "capabilities": ["writing"],
            "priority": 10
        }))
        .await;
    let tid = srv
        .create_task(json!({"prompt": "big response", "mode": "manual", "agent_id": agent}))
        .await;
    let done = srv
        .wait_task(&tid, &["completed", "failed"], Duration::from_secs(20))
        .await;
    assert_eq!(done["status"], "failed", "{done}");
    let combined = format!("{done}");
    assert!(
        combined.contains("response exceeds"),
        "oversized response must fail with a size error: {combined}"
    );
}

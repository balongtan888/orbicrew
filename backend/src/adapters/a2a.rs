//! A2A (Agent2Agent) protocol adapter.
//!
//! Discovers the agent via its Agent Card (`/.well-known/agent-card.json`),
//! then calls `message/send` over JSON-RPC 2.0 (A2A v1.0; JSON-RPC binding).

use async_trait::async_trait;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use super::{
    cfg_str, cfg_str_or, env_map, secrets_map, AdapterEvent, AdapterInfo, AgentAdapter, AuthStatus,
    Capability, RunRequest, RunResult,
};

pub fn info() -> AdapterInfo {
    AdapterInfo {
        adapter_type: "a2a".into(),
        name: "A2A Agent".into(),
        description: "Discover an Agent2Agent (A2A) agent via its Agent Card and send tasks with `message/send` over JSON-RPC 2.0.".into(),
        capabilities: vec![Capability::Submit, Capability::Cancel, Capability::Discover, Capability::HealthCheck],
        config_schema: json!({
            "type": "object",
            "properties": {
                "agent_card_url": {"type": "string", "description": "Full URL of the Agent Card (optional if base_url is set)"},
                "base_url": {"type": "string", "description": "Base URL; card is fetched from {base_url}/.well-known/agent-card.json"},
                "url": {"type": "string", "description": "Override RPC endpoint (default: Agent Card url)"},
                "headers": {"type": "object"}
            }
        }),
        secrets_schema: json!({"type": "object", "description": "Extra HTTP headers (e.g. Authorization)"}),
    }
}

pub fn extract_a2a_text(result: &Value) -> (String, Option<String>) {
    fn collect_parts(parts: &Value, out: &mut Vec<String>) {
        if let Some(arr) = parts.as_array() {
            for p in arr {
                if let Some(t) = p.get("text").and_then(|t| t.as_str()) {
                    out.push(t.to_string());
                }
            }
        }
    }
    let mut out = Vec::new();
    collect_parts(result.get("parts").unwrap_or(&Value::Null), &mut out);
    if let Some(msg) = result.pointer("/status/message") {
        collect_parts(msg.get("parts").unwrap_or(&Value::Null), &mut out);
    }
    if let Some(artifacts) = result.get("artifacts").and_then(|a| a.as_array()) {
        for art in artifacts {
            collect_parts(art.get("parts").unwrap_or(&Value::Null), &mut out);
        }
    }
    let state = result
        .pointer("/status/state")
        .and_then(|s| s.as_str())
        .unwrap_or("");
    let text = out.join("\n");
    if state.eq_ignore_ascii_case("failed")
        || state.eq_ignore_ascii_case("rejected")
        || state.eq_ignore_ascii_case("canceled")
    {
        let err = if text.is_empty() {
            format!("A2A task state: {state}")
        } else {
            text.clone()
        };
        (text, Some(err))
    } else {
        (text, None)
    }
}

fn header_list(config: &Value, secrets: &Value) -> Vec<(String, String)> {
    let mut h = env_map(config, "headers");
    h.extend(secrets_map(secrets));
    h
}

async fn fetch_card(config: &Value, secrets: &Value) -> Result<Value, String> {
    let card_url = if let Some(u) = cfg_str(config, "agent_card_url") {
        u
    } else if let Some(base) = cfg_str(config, "base_url") {
        format!("{}/.well-known/agent-card.json", base.trim_end_matches('/'))
    } else {
        return Err("a2a: config.agent_card_url or config.base_url is required".into());
    };
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = client.get(&card_url);
    for (k, v) in header_list(config, secrets) {
        req = req.header(&k, &v);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("fetch Agent Card failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Agent Card HTTP {}", resp.status().as_u16()));
    }
    resp.json::<Value>()
        .await
        .map_err(|e| format!("Agent Card invalid JSON: {e}"))
}

fn rpc_endpoint(config: &Value, card: &Value) -> Option<String> {
    if let Some(u) = cfg_str(config, "url") {
        return Some(u);
    }
    if let Some(u) = card.get("url").and_then(|v| v.as_str()) {
        return Some(u.to_string());
    }
    if let Some(u) = card
        .pointer("/supportedInterfaces/0/url")
        .and_then(|v| v.as_str())
    {
        return Some(u.to_string());
    }
    cfg_str(config, "base_url")
}

pub struct A2aAdapter {
    config: Value,
    secrets: Value,
    cancel_token: CancellationToken,
}

impl A2aAdapter {
    pub fn new(config: Value, secrets: Value) -> Self {
        Self {
            config,
            secrets,
            cancel_token: CancellationToken::new(),
        }
    }
}

async fn send_message(
    req: RunRequest,
    config: Value,
    secrets: Value,
    tx: UnboundedSender<AdapterEvent>,
) -> RunResult {
    let card = match fetch_card(&config, &secrets).await {
        Ok(c) => c,
        Err(e) => return RunResult::fail(e),
    };
    let Some(endpoint) = rpc_endpoint(&config, &card) else {
        return RunResult::fail("a2a: cannot determine RPC endpoint from config or Agent Card");
    };
    let name = card.get("name").and_then(|v| v.as_str()).unwrap_or("agent");
    let _ = tx.send(AdapterEvent::Log(format!(
        "A2A agent `{name}` → POST {endpoint}"
    )));
    let rpc_method = cfg_str_or(&config, "rpc_method", "message/send");
    let msg_id = uuid::Uuid::new_v4().to_string();
    let body = json!({
        "jsonrpc": "2.0",
        "id": msg_id,
        "method": rpc_method,
        "params": {
            "message": {
                "role": "user",
                "messageId": msg_id,
                "parts": [{"kind": "text", "text": req.prompt}]
            }
        }
    });
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(req.timeout_sec.max(1)))
        .build()
    {
        Ok(c) => c,
        Err(e) => return RunResult::fail(e.to_string()),
    };
    let mut http_req = client.post(&endpoint).json(&body);
    for (k, v) in header_list(&config, &secrets) {
        http_req = http_req.header(&k, &v);
    }
    let resp = match http_req.send().await {
        Ok(r) => r,
        Err(e) => return RunResult::fail(format!("A2A request failed: {e}")),
    };
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return RunResult::fail(format!(
            "A2A HTTP {}: {}",
            status.as_u16(),
            super::process::tail(&text, 300)
        ));
    }
    let value: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => return RunResult::fail(format!("A2A invalid JSON: {e}")),
    };
    if let Some(err) = value.get("error") {
        return RunResult::fail(format!("A2A JSON-RPC error: {err}"));
    }
    let result = value.get("result").cloned().unwrap_or(Value::Null);
    let (output, err) = extract_a2a_text(&result);
    match err {
        Some(e) => RunResult {
            success: false,
            output,
            error: Some(e),
            raw: Some(value),
            ..Default::default()
        },
        None => RunResult {
            success: true,
            output,
            raw: Some(value),
            ..Default::default()
        },
    }
}

#[async_trait]
impl AgentAdapter for A2aAdapter {
    fn info(&self) -> AdapterInfo {
        info()
    }

    async fn check_auth(&self) -> AuthStatus {
        if cfg_str(&self.config, "agent_card_url").is_none()
            && cfg_str(&self.config, "base_url").is_none()
        {
            return AuthStatus::not_installed(
                "a2a: config.agent_card_url or config.base_url is required",
            );
        }
        match fetch_card(&self.config, &self.secrets).await {
            Ok(card) => AuthStatus::ok(format!(
                "Agent Card `{}` reachable",
                card.get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unnamed")
            )),
            Err(e) => AuthStatus {
                installed: true,
                authenticated: false,
                detail: e,
            },
        }
    }

    async fn discover(&self) -> Vec<String> {
        let Ok(card) = fetch_card(&self.config, &self.secrets).await else {
            return Vec::new();
        };
        card.get("skills")
            .and_then(|s| s.as_array())
            .map(|skills| {
                skills
                    .iter()
                    .filter_map(|s| {
                        s.get("name")
                            .or_else(|| s.get("id"))
                            .and_then(|v| v.as_str())
                            .map(|n| format!("a2a:{n}"))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    async fn submit(&self, req: RunRequest, tx: UnboundedSender<AdapterEvent>) -> RunResult {
        tokio::select! {
            _ = self.cancel_token.cancelled() => RunResult { success: false, error: Some("cancelled".into()), ..Default::default() },
            r = send_message(req, self.config.clone(), self.secrets.clone(), tx) => r,
        }
    }

    async fn cancel(&self) -> Result<(), String> {
        self.cancel_token.cancel();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_artifact_text() {
        let v = json!({"status": {"state": "completed"}, "artifacts": [{"parts": [{"kind": "text", "text": "done!"}]}]});
        let (text, err) = extract_a2a_text(&v);
        assert_eq!(text, "done!");
        assert!(err.is_none());
    }

    #[test]
    fn extracts_failed_state() {
        let v = json!({"status": {"state": "failed", "message": {"parts": [{"text": "boom"}]}}});
        let (text, err) = extract_a2a_text(&v);
        assert_eq!(text, "boom");
        assert!(err.is_some());
    }
}

//! Anthropic Messages API adapter (`/v1/messages`).

use async_trait::async_trait;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use super::{
    cfg_str, cfg_str_or, AdapterEvent, AdapterInfo, AgentAdapter, AuthStatus, Capability,
    RunRequest, RunResult,
};

pub fn info() -> AdapterInfo {
    AdapterInfo {
        adapter_type: "anthropic_api".into(),
        name: "Anthropic Messages API".into(),
        description: "Call Anthropic's /v1/messages API directly with an API key.".into(),
        capabilities: vec![
            Capability::Submit,
            Capability::Cancel,
            Capability::StreamLogs,
            Capability::CostReport,
        ],
        config_schema: json!({
            "type": "object",
            "required": ["model"],
            "properties": {
                "base_url": {"type": "string", "default": "https://api.anthropic.com"},
                "model": {"type": "string", "default": "claude-sonnet-4-5"},
                "system_prompt": {"type": "string"},
                "max_tokens": {"type": "integer", "default": 2048},
                "anthropic_version": {"type": "string", "default": "2023-06-01"}
            }
        }),
        secrets_schema: json!({"type": "object", "properties": {"api_key": {"type": "string"}}, "required": ["api_key"]}),
    }
}

pub struct AnthropicAdapter {
    config: Value,
    secrets: Value,
    cancel_token: CancellationToken,
}

impl AnthropicAdapter {
    pub fn new(config: Value, secrets: Value) -> Self {
        Self {
            config,
            secrets,
            cancel_token: CancellationToken::new(),
        }
    }
    fn api_key(&self) -> String {
        self.secrets
            .get("api_key")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    }
}

#[async_trait]
impl AgentAdapter for AnthropicAdapter {
    fn info(&self) -> AdapterInfo {
        info()
    }

    async fn check_auth(&self) -> AuthStatus {
        if self.api_key().is_empty() {
            AuthStatus {
                installed: true,
                authenticated: false,
                detail: "missing secret `api_key`".into(),
            }
        } else {
            AuthStatus::ok("api_key configured")
        }
    }

    async fn submit(&self, req: RunRequest, tx: UnboundedSender<AdapterEvent>) -> RunResult {
        let Some(model) = cfg_str(&self.config, "model") else {
            return RunResult::fail("anthropic_api: config.model is required");
        };
        let key = self.api_key();
        if key.is_empty() {
            return RunResult::fail("anthropic_api: missing secret `api_key`");
        }
        let base = cfg_str_or(&self.config, "base_url", "https://api.anthropic.com");
        let url = format!("{}/v1/messages", base.trim_end_matches('/'));
        let version = cfg_str_or(&self.config, "anthropic_version", "2023-06-01");
        let max_tokens = self
            .config
            .get("max_tokens")
            .and_then(|v| v.as_i64())
            .unwrap_or(2048);
        let mut body = json!({
            "model": model,
            "max_tokens": max_tokens,
            "messages": [{"role": "user", "content": req.prompt}]
        });
        if let Some(sys) = cfg_str(&self.config, "system_prompt") {
            body["system"] = json!(sys);
        }
        let _ = tx.send(AdapterEvent::Log(format!("POST {url} model={model}")));
        let client = match reqwest::Client::builder()
            .timeout(Duration::from_secs(req.timeout_sec.max(1)))
            .build()
        {
            Ok(c) => c,
            Err(e) => return RunResult::fail(format!("http client: {e}")),
        };
        let fut = client
            .post(&url)
            .header("x-api-key", key)
            .header("anthropic-version", version)
            .json(&body)
            .send();
        let resp = tokio::select! {
            _ = self.cancel_token.cancelled() => return RunResult { success: false, error: Some("cancelled".into()), ..Default::default() },
            r = fut => r,
        };
        let resp = match resp {
            Ok(r) => r,
            Err(e) => return RunResult::fail(format!("request failed: {e}")),
        };
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        let _ = tx.send(AdapterEvent::Log(format!(
            "HTTP {} ({} bytes)",
            status.as_u16(),
            text.len()
        )));
        if !status.is_success() {
            return RunResult::fail(format!(
                "HTTP {}: {}",
                status.as_u16(),
                super::process::tail(&text, 500)
            ));
        }
        let value: Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(e) => return RunResult::fail(format!("invalid JSON response: {e}")),
        };
        let output = value
            .get("content")
            .and_then(|v| v.as_array())
            .map(|blocks| {
                blocks
                    .iter()
                    .filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("text"))
                    .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
                    .collect::<Vec<_>>()
                    .join("")
            })
            .unwrap_or_default();
        let input = value
            .pointer("/usage/input_tokens")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let output_t = value
            .pointer("/usage/output_tokens")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        RunResult {
            success: true,
            output,
            tokens: Some(input + output_t),
            raw: Some(value),
            ..Default::default()
        }
    }

    async fn cancel(&self) -> Result<(), String> {
        self.cancel_token.cancel();
        Ok(())
    }
}

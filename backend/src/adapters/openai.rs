//! OpenAI-compatible Chat Completions adapter.
//!
//! Covers OpenAI itself, Volcengine Ark / Doubao
//! (`https://ark.cn-beijing.volces.com/api/v3`), Alibaba DashScope compatible
//! mode, and any gateway implementing `/chat/completions`.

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
        adapter_type: "openai_compatible".into(),
        name: "OpenAI-Compatible API (Chat Completions)".into(),
        description: "Call any OpenAI-compatible /chat/completions endpoint (OpenAI, 火山方舟/豆包, 百炼/DashScope, gateways).".into(),
        capabilities: vec![Capability::Submit, Capability::Cancel, Capability::StreamLogs, Capability::CostReport],
        config_schema: json!({
            "type": "object",
            "required": ["model"],
            "properties": {
                "base_url": {"type": "string", "default": "https://api.openai.com/v1"},
                "path": {"type": "string", "default": "/chat/completions"},
                "model": {"type": "string"},
                "system_prompt": {"type": "string"},
                "temperature": {"type": "number"},
                "max_tokens": {"type": "integer"},
                "extra_body": {"type": "object"},
                "price_input_per_million": {"type": "number"},
                "price_output_per_million": {"type": "number"}
            }
        }),
        secrets_schema: json!({"type": "object", "properties": {"api_key": {"type": "string"}}, "required": ["api_key"]}),
    }
}

pub struct OpenAiCompatAdapter {
    config: Value,
    secrets: Value,
    cancel_token: CancellationToken,
}

impl OpenAiCompatAdapter {
    pub fn new(config: Value, secrets: Value) -> Self {
        Self {
            config,
            secrets,
            cancel_token: CancellationToken::new(),
        }
    }

    fn url(&self) -> String {
        let base = cfg_str_or(&self.config, "base_url", "https://api.openai.com/v1");
        let path = cfg_str_or(&self.config, "path", "/chat/completions");
        format!(
            "{}/{}",
            base.trim_end_matches('/'),
            path.trim_start_matches('/')
        )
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

pub fn extract_content(value: &Value) -> (String, Option<i64>, Option<i64>) {
    let choice = value.pointer("/choices/0/message/content");
    let content = match choice {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    };
    let prompt_tokens = value
        .pointer("/usage/prompt_tokens")
        .and_then(|v| v.as_i64());
    let completion_tokens = value
        .pointer("/usage/completion_tokens")
        .and_then(|v| v.as_i64());
    (content, prompt_tokens, completion_tokens)
}

#[async_trait]
impl AgentAdapter for OpenAiCompatAdapter {
    fn info(&self) -> AdapterInfo {
        info()
    }

    async fn check_auth(&self) -> AuthStatus {
        let key = self.api_key();
        if key.is_empty() {
            return AuthStatus {
                installed: true,
                authenticated: false,
                detail: "missing secret `api_key`".into(),
            };
        }
        let model = cfg_str(&self.config, "model").unwrap_or_default();
        AuthStatus::ok(format!(
            "api_key configured (model={model}); endpoint={}",
            self.url()
        ))
    }

    async fn submit(&self, req: RunRequest, tx: UnboundedSender<AdapterEvent>) -> RunResult {
        let Some(model) = cfg_str(&self.config, "model") else {
            return RunResult::fail("openai_compatible: config.model is required");
        };
        let key = self.api_key();
        if key.is_empty() {
            return RunResult::fail("openai_compatible: missing secret `api_key`");
        }
        let url = self.url();
        let mut messages = Vec::new();
        if let Some(sys) = cfg_str(&self.config, "system_prompt") {
            messages.push(json!({"role": "system", "content": sys}));
        }
        messages.push(json!({"role": "user", "content": req.prompt}));
        let mut body = json!({"model": model, "messages": messages});
        if let Some(t) = self.config.get("temperature").and_then(|v| v.as_f64()) {
            body["temperature"] = json!(t);
        }
        if let Some(m) = self.config.get("max_tokens").and_then(|v| v.as_i64()) {
            body["max_tokens"] = json!(m);
        }
        if let Some(Value::Object(extra)) = self.config.get("extra_body") {
            for (k, v) in extra {
                body[k] = v.clone();
            }
        }

        let _ = tx.send(AdapterEvent::Log(format!("POST {url} model={model}")));
        let client = match reqwest::Client::builder()
            .timeout(Duration::from_secs(req.timeout_sec.max(1)))
            .build()
        {
            Ok(c) => c,
            Err(e) => return RunResult::fail(format!("http client: {e}")),
        };
        let fut = client.post(&url).bearer_auth(&key).json(&body).send();
        let resp = tokio::select! {
            _ = self.cancel_token.cancelled() => {
                return RunResult { success: false, error: Some("cancelled".into()), ..Default::default() };
            }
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
        let (content, pt, ct) = extract_content(&value);
        let tokens = value
            .pointer("/usage/total_tokens")
            .and_then(|v| v.as_i64())
            .or_else(|| Some(pt.unwrap_or(0) + ct.unwrap_or(0)));
        let cost = match (
            self.config
                .get("price_input_per_million")
                .and_then(|v| v.as_f64()),
            self.config
                .get("price_output_per_million")
                .and_then(|v| v.as_f64()),
        ) {
            (Some(pin), Some(pout)) => {
                Some((pt.unwrap_or(0) as f64 * pin + ct.unwrap_or(0) as f64 * pout) / 1_000_000.0)
            }
            _ => None,
        };
        RunResult {
            success: true,
            output: content,
            error: None,
            cost_usd: cost,
            tokens,
            raw: Some(value),
            ..Default::default()
        }
    }

    async fn cancel(&self) -> Result<(), String> {
        self.cancel_token.cancel();
        Ok(())
    }
}

//! Generic HTTP API adapter: POST/GET JSON with template body and JSON-path
//! response extraction.

use async_trait::async_trait;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use super::{
    base_vars, cfg_str, cfg_str_or, render_value, secrets_map, AdapterEvent, AdapterInfo,
    AgentAdapter, AuthStatus, Capability, RunRequest, RunResult,
};

pub fn info() -> AdapterInfo {
    AdapterInfo {
        adapter_type: "http_api".into(),
        name: "Generic HTTP API Agent".into(),
        description: "Call an arbitrary HTTP JSON endpoint as an agent. Body strings support {{prompt}}, {{task_id}}, {{context}} templates; response is extracted via a dotted JSON path.".into(),
        capabilities: vec![Capability::Submit, Capability::Cancel, Capability::StreamLogs],
        config_schema: json!({
            "type": "object",
            "required": ["url"],
            "properties": {
                "url": {"type": "string"},
                "method": {"type": "string", "default": "POST"},
                "headers": {"type": "object"},
                "body": {"description": "JSON body template (default {\"prompt\": \"{{prompt}}\"})"},
                "response_path": {"type": "string", "description": "Dotted path into the JSON response, e.g. data.result or choices.0.message.content"}
            }
        }),
        secrets_schema: json!({"type": "object", "description": "Extra headers, e.g. {\"Authorization\": \"Bearer ...\"}"}),
    }
}

/// Upper bound for an HTTP API agent response body so a misbehaving endpoint
/// cannot exhaust host memory with one reply.
const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

pub fn json_path<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    if path.trim().is_empty() {
        return Some(value);
    }
    let mut cur = value;
    for seg in path.split('.') {
        if seg.is_empty() {
            continue;
        }
        cur = match cur {
            Value::Object(map) => map.get(seg)?,
            Value::Array(arr) => arr.get(seg.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

pub struct HttpApiAdapter {
    config: Value,
    secrets: Value,
    cancel_token: CancellationToken,
}

impl HttpApiAdapter {
    pub fn new(config: Value, secrets: Value) -> Self {
        Self {
            config,
            secrets,
            cancel_token: CancellationToken::new(),
        }
    }
}

#[async_trait]
impl AgentAdapter for HttpApiAdapter {
    fn info(&self) -> AdapterInfo {
        info()
    }

    async fn check_auth(&self) -> AuthStatus {
        if cfg_str(&self.config, "url").is_none() {
            AuthStatus::not_installed("config.url is required")
        } else {
            AuthStatus::ok(format!(
                "configured: {}",
                cfg_str_or(&self.config, "method", "POST")
            ))
        }
    }

    async fn submit(&self, req: RunRequest, tx: UnboundedSender<AdapterEvent>) -> RunResult {
        let Some(url) = cfg_str(&self.config, "url") else {
            return RunResult::fail("http_api: config.url is required");
        };
        let method = cfg_str_or(&self.config, "method", "POST").to_uppercase();
        let vars = base_vars(&req);
        let body_raw = self
            .config
            .get("body")
            .cloned()
            .unwrap_or_else(|| json!({"prompt": "{{prompt}}"}));
        let body = render_value(&body_raw, &vars);

        let client = match reqwest::Client::builder()
            .timeout(Duration::from_secs(req.timeout_sec.max(1)))
            .build()
        {
            Ok(c) => c,
            Err(e) => return RunResult::fail(format!("http client: {e}")),
        };
        let mut builder = match method.as_str() {
            "GET" => client.get(&url),
            "PUT" => client.put(&url),
            "PATCH" => client.patch(&url),
            _ => client.post(&url),
        };
        if let Some(headers) = self.config.get("headers").and_then(|v| v.as_object()) {
            for (k, v) in headers {
                if let Some(s) = v.as_str() {
                    builder = builder.header(k, s);
                }
            }
        }
        for (k, v) in secrets_map(&self.secrets) {
            builder = builder.header(&k, &v);
        }
        if method != "GET" {
            builder = builder.json(&body);
        }
        let _ = tx.send(AdapterEvent::Log(format!("{method} {url}")));
        let fut = builder.send();
        let resp = tokio::select! {
            _ = self.cancel_token.cancelled() => return RunResult { success: false, error: Some("cancelled".into()), ..Default::default() },
            r = fut => r,
        };
        let resp = match resp {
            Ok(r) => r,
            Err(e) => return RunResult::fail(format!("request failed: {e}")),
        };
        let mut resp = resp;
        let status = resp.status();
        if let Some(len) = resp.content_length() {
            if len > MAX_RESPONSE_BYTES as u64 {
                return RunResult::fail(format!(
                    "HTTP {}: response exceeds {MAX_RESPONSE_BYTES} bytes",
                    status.as_u16()
                ));
            }
        }
        let mut body_bytes: Vec<u8> = Vec::new();
        loop {
            let chunk = tokio::select! {
                _ = self.cancel_token.cancelled() => return RunResult { success: false, error: Some("cancelled".into()), ..Default::default() },
                c = resp.chunk() => c,
            };
            match chunk {
                Ok(Some(bytes)) => {
                    if body_bytes.len().saturating_add(bytes.len()) > MAX_RESPONSE_BYTES {
                        return RunResult::fail(format!(
                            "HTTP {}: response exceeds {MAX_RESPONSE_BYTES} bytes",
                            status.as_u16()
                        ));
                    }
                    body_bytes.extend_from_slice(&bytes);
                }
                Ok(None) => break,
                Err(e) => {
                    return RunResult::fail(format!("read response failed: {e}"));
                }
            }
        }
        let text = String::from_utf8_lossy(&body_bytes).into_owned();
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
        let value: Value = serde_json::from_str(&text).unwrap_or(Value::String(text.clone()));
        let path = cfg_str(&self.config, "response_path").unwrap_or_default();
        let extracted = json_path(&value, &path)
            .cloned()
            .unwrap_or_else(|| value.clone());
        let output = match extracted {
            Value::String(s) => s,
            other => serde_json::to_string_pretty(&other).unwrap_or_else(|_| other.to_string()),
        };
        RunResult {
            success: true,
            output,
            raw: Some(value),
            ..Default::default()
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
    fn json_path_extracts() {
        let v = json!({"data": {"items": [{"result": "ok"}]}});
        assert_eq!(json_path(&v, "data.items.0.result"), Some(&json!("ok")));
        assert_eq!(json_path(&v, "missing.path"), None);
    }
}

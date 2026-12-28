//! Anthropic Claude Code adapter (official headless mode).
//!
//!   claude -p <prompt> --output-format stream-json --verbose [--include-partial-messages]
//!          [--permission-mode acceptEdits] [--allowedTools ...] [--model ...]
//!          [--resume <session_id>] [--append-system-prompt ...]
//!
//! Docs: https://docs.anthropic.com/en/docs/claude-code/headless

use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::Mutex;

use super::process::{run_process, tail, ProcessControl, ProcessSpec};
use super::{
    cfg_bool, cfg_str, cfg_vec_str, command_exists, AdapterEvent, AdapterInfo, AgentAdapter,
    AuthStatus, Capability, RunRequest, RunResult,
};

pub fn info() -> AdapterInfo {
    AdapterInfo {
        adapter_type: "claude_code".into(),
        name: "Anthropic Claude Code".into(),
        description:
            "Run Claude Code via `claude -p --output-format stream-json` (official headless mode)."
                .into(),
        capabilities: vec![
            Capability::Submit,
            Capability::Cancel,
            Capability::PauseResume,
            Capability::StreamLogs,
            Capability::SessionResume,
            Capability::HealthCheck,
            Capability::CostReport,
            Capability::StructuredOutput,
        ],
        config_schema: json!({
            "type": "object",
            "properties": {
                "command": {"type": "string", "default": "claude"},
                "model": {"type": "string"},
                "permission_mode": {"type": "string", "enum": ["default", "acceptEdits", "plan", "bypassPermissions"], "default": "acceptEdits"},
                "dangerously_skip_permissions": {"type": "boolean", "default": false},
                "allowed_tools": {"type": "array", "items": {"type": "string"}},
                "append_system_prompt": {"type": "string"},
                "include_partial": {"type": "boolean", "default": false},
                "extra_args": {"type": "array", "items": {"type": "string"}}
            }
        }),
        secrets_schema: json!({"type": "object", "description": "Claude Code normally uses its own login. ANTHROPIC_API_KEY may be passed as secret."}),
    }
}

#[derive(Default, Debug)]
pub struct ParseState {
    pub session_id: Option<String>,
    pub output: String,
    pub error: Option<String>,
    pub is_error: bool,
    pub cost_usd: Option<f64>,
    pub tokens: Option<i64>,
    pub result_seen: bool,
}

pub fn parse_claude_event(state: &mut ParseState, value: &Value) {
    let kind = value.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match kind {
        "system" => {
            if let Some(sid) = value.get("session_id").and_then(|v| v.as_str()) {
                state.session_id = Some(sid.to_string());
            }
        }
        "assistant" => {
            if let Some(content) = value.pointer("/message/content").and_then(|v| v.as_array()) {
                let text: String = content
                    .iter()
                    .filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("text"))
                    .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
                    .collect::<Vec<_>>()
                    .join("");
                if !text.is_empty() {
                    state.output = text;
                }
            }
        }
        "result" => {
            state.result_seen = true;
            if let Some(sid) = value.get("session_id").and_then(|v| v.as_str()) {
                state.session_id = Some(sid.to_string());
            }
            if let Some(r) = value.get("result").and_then(|v| v.as_str()) {
                state.output = r.to_string();
            }
            state.is_error = value
                .get("is_error")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
                || value.get("subtype").and_then(|v| v.as_str()) == Some("error");
            if state.is_error {
                let msg = value
                    .get("result")
                    .and_then(|v| v.as_str())
                    .unwrap_or("claude returned an error result")
                    .to_string();
                state.error = Some(msg);
            }
            state.cost_usd = value.get("total_cost_usd").and_then(|v| v.as_f64());
            if let Some(usage) = value.get("usage") {
                let i = usage
                    .get("input_tokens")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let o = usage
                    .get("output_tokens")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                state.tokens = Some(i + o);
            }
        }
        _ => {}
    }
}

pub struct ClaudeCodeAdapter {
    config: Value,
    #[allow(dead_code)]
    secrets: Value,
    ctl: Mutex<Option<Arc<ProcessControl>>>,
}

impl ClaudeCodeAdapter {
    pub fn new(config: Value, secrets: Value) -> Self {
        Self {
            config,
            secrets,
            ctl: Mutex::new(None),
        }
    }
}

#[async_trait]
impl AgentAdapter for ClaudeCodeAdapter {
    fn info(&self) -> AdapterInfo {
        info()
    }

    async fn check_auth(&self) -> AuthStatus {
        let command = cfg_str(&self.config, "command").unwrap_or_else(|| "claude".into());
        if !command_exists(&command) {
            return AuthStatus::not_installed(format!(
                "`{command}` not found in PATH. Install with: npm i -g @anthropic-ai/claude-code (proprietary license)"
            ));
        }
        // Claude Code has no offline auth-status flag; login is validated on the first run.
        AuthStatus::unknown(format!(
            "`{command}` found. Login state is validated by Claude Code on the first run (or set ANTHROPIC_API_KEY)."
        ))
    }

    async fn submit(&self, req: RunRequest, tx: UnboundedSender<AdapterEvent>) -> RunResult {
        let command = cfg_str(&self.config, "command").unwrap_or_else(|| "claude".into());
        let mut args: Vec<String> = vec![
            "-p".into(),
            req.prompt.clone(),
            "--output-format".into(),
            "stream-json".into(),
            "--verbose".into(),
        ];
        if cfg_bool(&self.config, "include_partial", false) {
            args.push("--include-partial-messages".into());
        }
        if let Some(mode) = cfg_str(&self.config, "permission_mode") {
            args.push("--permission-mode".into());
            args.push(mode);
        }
        if cfg_bool(&self.config, "dangerously_skip_permissions", false) {
            args.push("--dangerously-skip-permissions".into());
        }
        if let Some(model) = cfg_str(&self.config, "model") {
            args.push("--model".into());
            args.push(model);
        }
        let tools = cfg_vec_str(&self.config, "allowed_tools");
        if !tools.is_empty() {
            args.push("--allowedTools".into());
            args.push(tools.join(","));
        }
        if let Some(system) = cfg_str(&self.config, "append_system_prompt") {
            args.push("--append-system-prompt".into());
            args.push(system);
        }
        if let Some(session) = &req.session_id {
            args.push("--resume".into());
            args.push(session.clone());
        }
        args.extend(cfg_vec_str(&self.config, "extra_args"));

        let state = Arc::new(Mutex::new(ParseState::default()));
        let tx_cb = tx.clone();
        let state_cb = state.clone();
        let on_line: super::process::LineCallback = Arc::new(move |line: &str| {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                return;
            }
            match serde_json::from_str::<Value>(trimmed) {
                Ok(value) => {
                    if let Ok(mut st) = state_cb.try_lock() {
                        parse_claude_event(&mut st, &value);
                    }
                    let _ = tx_cb.send(AdapterEvent::Raw(value));
                }
                Err(_) => {
                    let _ = tx_cb.send(AdapterEvent::Log(trimmed.to_string()));
                }
            }
        });

        let ctl = Arc::new(ProcessControl::new());
        *self.ctl.lock().await = Some(ctl.clone());

        let outcome = run_process(
            ProcessSpec {
                program: command,
                args,
                cwd: Some(req.workspace.clone()),
                env: vec![],
                stdin_text: None,
                timeout_sec: req.timeout_sec,
            },
            Some(tx),
            ctl.clone(),
            Some(on_line),
            None,
        )
        .await;
        *self.ctl.lock().await = None;

        if let Some(err) = outcome.spawn_error {
            return RunResult::fail(err);
        }
        let st = state.lock().await;

        if outcome.cancelled {
            return RunResult {
                success: false,
                output: st.output.clone(),
                error: Some("cancelled".into()),
                exit_code: outcome.exit_code,
                session_id: st.session_id.clone(),
                ..Default::default()
            };
        }
        if outcome.timed_out {
            return RunResult {
                success: false,
                output: st.output.clone(),
                error: Some(format!("timeout after {}s", req.timeout_sec)),
                exit_code: outcome.exit_code,
                session_id: st.session_id.clone(),
                ..Default::default()
            };
        }

        let mut error = st.error.clone();
        if error.is_none() && outcome.exit_code != Some(0) {
            let err_text = tail(&outcome.stderr, 2000);
            error = Some(if err_text.is_empty() {
                format!(
                    "claude exited with code {}",
                    outcome.exit_code.unwrap_or(-1)
                )
            } else {
                err_text
            });
        }
        let success = error.is_none() && outcome.exit_code == Some(0);

        RunResult {
            success,
            output: st.output.clone(),
            error,
            exit_code: outcome.exit_code,
            session_id: st.session_id.clone(),
            cost_usd: st.cost_usd,
            tokens: st.tokens,
            raw: Some(
                json!({"adapter": "claude_code", "duration_ms": outcome.duration_ms, "is_error": st.is_error}),
            ),
        }
    }

    async fn cancel(&self) -> Result<(), String> {
        match self.ctl.lock().await.as_ref() {
            Some(ctl) => {
                ctl.request_cancel();
                Ok(())
            }
            None => Err("no active process".into()),
        }
    }

    async fn pause(&self) -> Result<(), String> {
        match self.ctl.lock().await.as_ref() {
            Some(ctl) => ctl.pause(),
            None => Err("no active process".into()),
        }
    }

    async fn resume(&self) -> Result<(), String> {
        match self.ctl.lock().await.as_ref() {
            Some(ctl) => ctl.resume(),
            None => Err("no active process".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stream_json_events() {
        let mut st = ParseState::default();
        let lines = [
            r#"{"type":"system","subtype":"init","session_id":"sess-123","tools":[]}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hello"}]}}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"result":"Final answer","session_id":"sess-123","total_cost_usd":0.0123,"usage":{"input_tokens":100,"output_tokens":20}}"#,
        ];
        for l in lines {
            let v: Value = serde_json::from_str(l).unwrap();
            parse_claude_event(&mut st, &v);
        }
        assert_eq!(st.session_id.as_deref(), Some("sess-123"));
        assert_eq!(st.output, "Final answer");
        assert_eq!(st.cost_usd, Some(0.0123));
        assert_eq!(st.tokens, Some(120));
        assert!(!st.is_error);
        assert!(st.error.is_none());
    }

    #[test]
    fn detects_error_result() {
        let mut st = ParseState::default();
        let v: Value = serde_json::from_str(
            r#"{"type":"result","subtype":"error","is_error":true,"result":"Invalid API key"}"#,
        )
        .unwrap();
        parse_claude_event(&mut st, &v);
        assert!(st.is_error);
        assert_eq!(st.error.as_deref(), Some("Invalid API key"));
    }
}

//! OpenAI Codex CLI adapter.
//!
//! Uses the official non-interactive interface:
//!   codex exec --json --skip-git-repo-check -C <workspace> -o <last_message_file> [-m model] [-s sandbox] -
//! Prompt is sent through stdin. stdout is a JSONL event stream documented at
//! https://developers.openai.com/codex/noninteractive (events: thread.started,
//! turn.started, item.*, turn.completed, turn.failed, error).

use async_trait::async_trait;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::Mutex;

use super::process::{run_process, tail, ProcessControl, ProcessSpec};
use super::{
    cfg_str, cfg_vec_str, command_exists, AdapterEvent, AdapterInfo, AgentAdapter, AuthStatus,
    Capability, RunRequest, RunResult,
};

pub fn info() -> AdapterInfo {
    AdapterInfo {
        adapter_type: "codex".into(),
        name: "OpenAI Codex CLI".into(),
        description:
            "Run OpenAI Codex CLI via `codex exec --json` (official non-interactive JSONL stream)."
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
                "command": {"type": "string", "default": "codex"},
                "model": {"type": "string", "description": "Optional model override (-m)"},
                "sandbox": {"type": "string", "enum": ["read-only", "workspace-write", "danger-full-access"]},
                "extra_args": {"type": "array", "items": {"type": "string"}},
                "output_schema_path": {"type": "string"}
            }
        }),
        secrets_schema: json!({"type": "object", "description": "Codex uses its own login (~/.codex); OPENAI_API_KEY can be passed as secret for API-key auth."}),
    }
}

#[derive(Default)]
pub struct ParseState {
    session_id: Option<String>,
    output: String,
    error: Option<String>,
    tokens: Option<i64>,
}

pub struct CodexAdapter {
    config: Value,
    #[allow(dead_code)]
    secrets: Value,
    ctl: Mutex<Option<Arc<ProcessControl>>>,
}

impl CodexAdapter {
    pub fn new(config: Value, secrets: Value) -> Self {
        Self {
            config,
            secrets,
            ctl: Mutex::new(None),
        }
    }
}

pub fn parse_codex_event(state: &mut ParseState, value: &Value) {
    let kind = value.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match kind {
        "thread.started" => {
            if let Some(id) = value.get("thread_id").and_then(|v| v.as_str()) {
                state.session_id = Some(id.to_string());
            }
        }
        "item.completed" => {
            if let Some(item) = value.get("item") {
                if item.get("type").and_then(|v| v.as_str()) == Some("agent_message") {
                    if let Some(text) = item.get("text").and_then(|v| v.as_str()) {
                        state.output = text.to_string();
                    }
                }
            }
        }
        "turn.completed" => {
            if let Some(usage) = value.get("usage") {
                let input = usage
                    .get("input_tokens")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let output = usage
                    .get("output_tokens")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                state.tokens = Some(input + output);
            }
        }
        "turn.failed" => {
            let msg = value
                .get("error")
                .and_then(|e| e.get("message").or(Some(e)))
                .and_then(|v| v.as_str())
                .or_else(|| value.get("message").and_then(|v| v.as_str()))
                .unwrap_or("turn.failed");
            state.error = Some(msg.to_string());
        }
        "error" => {
            if let Some(msg) = value.get("message").and_then(|v| v.as_str()) {
                state.error = Some(msg.to_string());
            }
        }
        _ => {}
    }
}

#[async_trait]
impl AgentAdapter for CodexAdapter {
    fn info(&self) -> AdapterInfo {
        info()
    }

    async fn check_auth(&self) -> AuthStatus {
        let command = cfg_str(&self.config, "command").unwrap_or_else(|| "codex".into());
        if !command_exists(&command) {
            return AuthStatus::not_installed(format!(
                "`{command}` not found in PATH. Install with: npm i -g @openai/codex"
            ));
        }
        let ctl = Arc::new(ProcessControl::new());
        let outcome = run_process(
            ProcessSpec {
                program: command.clone(),
                args: vec!["login".into(), "status".into()],
                cwd: None,
                env: vec![],
                stdin_text: None,
                timeout_sec: 15,
            },
            None,
            ctl,
            None,
            None,
        )
        .await;
        let text = format!("{}\n{}", outcome.stdout.trim(), outcome.stderr.trim());
        let logged_in = outcome.exit_code == Some(0) && !text.contains("Not logged in");
        if logged_in {
            AuthStatus::ok(format!("codex login status: {}", outcome.stdout.trim()))
        } else {
            AuthStatus {
                installed: true,
                authenticated: false,
                detail: format!(
                    "Codex CLI installed but not logged in. Run `{command} login` first. ({})",
                    tail(&text, 200)
                ),
            }
        }
    }

    async fn submit(&self, req: RunRequest, tx: UnboundedSender<AdapterEvent>) -> RunResult {
        let command = cfg_str(&self.config, "command").unwrap_or_else(|| "codex".into());
        let last_msg_path: PathBuf = PathBuf::from(&req.run_dir).join("codex_last_message.md");
        let _ = std::fs::create_dir_all(&req.run_dir);

        let mut args: Vec<String> = vec![
            "exec".into(),
            "--json".into(),
            "--skip-git-repo-check".into(),
        ];
        args.push("-C".into());
        args.push(req.workspace.clone());
        args.push("-o".into());
        args.push(last_msg_path.to_string_lossy().to_string());
        if let Some(model) = cfg_str(&self.config, "model") {
            args.push("-m".into());
            args.push(model);
        }
        if let Some(sandbox) = cfg_str(&self.config, "sandbox") {
            args.push("-s".into());
            args.push(sandbox);
        }
        if let Some(schema) = cfg_str(&self.config, "output_schema_path") {
            args.push("--output-schema".into());
            args.push(schema);
        }
        args.extend(cfg_vec_str(&self.config, "extra_args"));
        args.push("-".into());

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
                        parse_codex_event(&mut st, &value);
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
                stdin_text: Some(req.prompt.clone()),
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
        let mut output = st.output.clone();
        // fall back to the -o file if no agent_message event was seen
        if output.is_empty() {
            if let Ok(text) = std::fs::read_to_string(&last_msg_path) {
                if !text.trim().is_empty() {
                    output = text.trim().to_string();
                }
            }
        }

        if outcome.cancelled {
            return RunResult {
                success: false,
                output,
                error: Some("cancelled".into()),
                exit_code: outcome.exit_code,
                session_id: st.session_id.clone(),
                tokens: st.tokens,
                ..Default::default()
            };
        }
        if outcome.timed_out {
            return RunResult {
                success: false,
                output,
                error: Some(format!("timeout after {}s", req.timeout_sec)),
                exit_code: outcome.exit_code,
                session_id: st.session_id.clone(),
                tokens: st.tokens,
                ..Default::default()
            };
        }

        let mut error = st.error.clone();
        if error.is_none() && outcome.exit_code != Some(0) {
            let err_text = tail(&outcome.stderr, 2000);
            error = Some(if err_text.is_empty() {
                format!("codex exited with code {}", outcome.exit_code.unwrap_or(-1))
            } else {
                err_text
            });
        }
        let success = error.is_none() && outcome.exit_code == Some(0);

        RunResult {
            success,
            output,
            error,
            exit_code: outcome.exit_code,
            session_id: st.session_id.clone(),
            cost_usd: None,
            tokens: st.tokens,
            raw: Some(json!({"adapter": "codex", "duration_ms": outcome.duration_ms})),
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
    fn parses_official_jsonl_events() {
        let mut st = ParseState::default();
        let lines = [
            r#"{"type":"thread.started","thread_id":"0199a213-81c0-7800-8aa1-bbab2a035a53"}"#,
            r#"{"type":"turn.started"}"#,
            r#"{"type":"item.completed","item":{"id":"item_3","type":"agent_message","text":"Done. Repo has docs."}}"#,
            r#"{"type":"turn.completed","usage":{"input_tokens":24763,"cached_input_tokens":24448,"output_tokens":122,"reasoning_output_tokens":0}}"#,
        ];
        for line in lines {
            let v: Value = serde_json::from_str(line).unwrap();
            parse_codex_event(&mut st, &v);
        }
        assert_eq!(
            st.session_id.as_deref(),
            Some("0199a213-81c0-7800-8aa1-bbab2a035a53")
        );
        assert_eq!(st.output, "Done. Repo has docs.");
        assert_eq!(st.tokens, Some(24885));
        assert!(st.error.is_none());
    }

    #[test]
    fn parses_error_event() {
        let mut st = ParseState::default();
        let v: Value =
            serde_json::from_str(r#"{"type":"error","message":"401 Unauthorized"}"#).unwrap();
        parse_codex_event(&mut st, &v);
        assert_eq!(st.error.as_deref(), Some("401 Unauthorized"));
    }
}

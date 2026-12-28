//! Plain-stdout CLI adapters for Qwen Code, WorkBuddy (codebuddy) and OpenCode.
//!
//! These CLIs expose a documented headless mode (`qwen -p`, `codebuddy -p`,
//! `opencode run`). Unlike Codex/Claude, their JSON event schemas vary by
//! version, so any structured line is forwarded raw and text is extracted
//! best-effort with a plain-stdout fallback.

use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::Mutex;

use super::process::{run_process, tail, ProcessControl, ProcessSpec};
use super::{
    base_vars, cfg_str, cfg_vec_str, command_exists, render_template, AdapterEvent, AdapterInfo,
    AgentAdapter, AuthStatus, Capability, RunRequest, RunResult,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    Qwen,
    WorkBuddy,
    OpenCode,
}

pub fn qwen_info() -> AdapterInfo {
    AdapterInfo {
        adapter_type: "qwen_code".into(),
        name: "阿里通义 Qwen Code CLI".into(),
        description: "Run Qwen Code in headless mode (`qwen -p \"...\"`, official Apache-2.0 CLI). Output is collected from stdout (JSON extracted when present).".into(),
        capabilities: vec![Capability::Submit, Capability::Cancel, Capability::PauseResume, Capability::StreamLogs, Capability::HealthCheck],
        config_schema: json!({
            "type": "object",
            "properties": {
                "command": {"type": "string", "default": "qwen"},
                "args": {"type": "array", "items": {"type": "string"}, "default": ["-p", "{{prompt}}"]},
                "extra_args": {"type": "array", "items": {"type": "string"}}
            }
        }),
        secrets_schema: json!({"type": "object", "description": "Qwen Code uses its own /auth login (Qwen OAuth or API key)."}),
    }
}

pub fn workbuddy_info() -> AdapterInfo {
    AdapterInfo {
        adapter_type: "workbuddy".into(),
        name: "腾讯 WorkBuddy (codebuddy CLI)".into(),
        description: "Run WorkBuddy Enterprise CLI in headless mode (`codebuddy -p \"...\"`, Tencent Cloud docs).".into(),
        capabilities: vec![Capability::Submit, Capability::Cancel, Capability::PauseResume, Capability::StreamLogs, Capability::HealthCheck],
        config_schema: json!({
            "type": "object",
            "properties": {
                "command": {"type": "string", "default": "codebuddy"},
                "args": {"type": "array", "items": {"type": "string"}, "default": ["-p", "{{prompt}}"]},
                "extra_args": {"type": "array", "items": {"type": "string"}}
            }
        }),
        secrets_schema: json!({"type": "object", "description": "WorkBuddy CLI uses its own login; pass extra env via config.env if needed."}),
    }
}

pub fn opencode_info() -> AdapterInfo {
    AdapterInfo {
        adapter_type: "opencode".into(),
        name: "OpenCode CLI".into(),
        description: "Run opencode in headless mode (`opencode run <prompt> --format json`, open-source CLI).".into(),
        capabilities: vec![Capability::Submit, Capability::Cancel, Capability::PauseResume, Capability::StreamLogs, Capability::HealthCheck],
        config_schema: json!({
            "type": "object",
            "properties": {
                "command": {"type": "string", "default": "opencode"},
                "args": {"type": "array", "items": {"type": "string"}, "default": ["run", "{{prompt}}", "--format", "json"]},
                "extra_args": {"type": "array", "items": {"type": "string"}}
            }
        }),
        secrets_schema: json!({"type": "object", "description": "opencode uses `opencode auth login`; pass provider keys via config.env if needed."}),
    }
}

pub struct SimpleCliAdapter {
    variant: Variant,
    config: Value,
    #[allow(dead_code)]
    secrets: Value,
    ctl: Mutex<Option<Arc<ProcessControl>>>,
}

impl SimpleCliAdapter {
    pub fn qwen(config: Value, secrets: Value) -> Self {
        Self {
            variant: Variant::Qwen,
            config,
            secrets,
            ctl: Mutex::new(None),
        }
    }
    pub fn workbuddy(config: Value, secrets: Value) -> Self {
        Self {
            variant: Variant::WorkBuddy,
            config,
            secrets,
            ctl: Mutex::new(None),
        }
    }
    pub fn opencode(config: Value, secrets: Value) -> Self {
        Self {
            variant: Variant::OpenCode,
            config,
            secrets,
            ctl: Mutex::new(None),
        }
    }

    fn default_command(&self) -> &'static str {
        match self.variant {
            Variant::Qwen => "qwen",
            Variant::WorkBuddy => "codebuddy",
            Variant::OpenCode => "opencode",
        }
    }

    fn default_args(&self) -> Vec<&'static str> {
        match self.variant {
            Variant::Qwen => vec!["-p", "{{prompt}}"],
            Variant::WorkBuddy => vec!["-p", "{{prompt}}"],
            Variant::OpenCode => vec!["run", "{{prompt}}", "--format", "json"],
        }
    }

    fn info_for(&self) -> AdapterInfo {
        match self.variant {
            Variant::Qwen => qwen_info(),
            Variant::WorkBuddy => workbuddy_info(),
            Variant::OpenCode => opencode_info(),
        }
    }
}

pub fn extract_text(value: &Value) -> Option<String> {
    for key in ["result", "response", "text", "content", "output"] {
        if let Some(s) = value.get(key).and_then(|v| v.as_str()) {
            if !s.trim().is_empty() {
                return Some(s.to_string());
            }
        }
    }
    if let Some(part) = value
        .get("part")
        .and_then(|p| p.get("text"))
        .and_then(|t| t.as_str())
    {
        return Some(part.to_string());
    }
    None
}

#[async_trait]
impl AgentAdapter for SimpleCliAdapter {
    fn info(&self) -> AdapterInfo {
        self.info_for()
    }

    async fn check_auth(&self) -> AuthStatus {
        let command =
            cfg_str(&self.config, "command").unwrap_or_else(|| self.default_command().to_string());
        if command_exists(&command) {
            AuthStatus::unknown(format!(
                "`{command}` found. Login state is validated by the CLI on first run (not checked offline)."
            ))
        } else {
            AuthStatus::not_installed(format!("`{command}` not found in PATH"))
        }
    }

    async fn submit(&self, req: RunRequest, tx: UnboundedSender<AdapterEvent>) -> RunResult {
        let command =
            cfg_str(&self.config, "command").unwrap_or_else(|| self.default_command().to_string());
        let vars = base_vars(&req);
        let raw_args = cfg_vec_str(&self.config, "args");
        let args: Vec<String> = if raw_args.is_empty() {
            self.default_args()
                .iter()
                .map(|a| render_template(a, &vars))
                .collect()
        } else {
            raw_args.iter().map(|a| render_template(a, &vars)).collect()
        };
        let mut args = args;
        args.extend(cfg_vec_str(&self.config, "extra_args"));

        let collected: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
        let tx_cb = tx.clone();
        let collected_cb = collected.clone();
        let on_line: super::process::LineCallback = Arc::new(move |line: &str| {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                return;
            }
            if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
                if let Some(text) = extract_text(&value) {
                    if let Ok(mut buf) = collected_cb.try_lock() {
                        buf.push_str(&text);
                    }
                }
                let _ = tx_cb.send(AdapterEvent::Raw(value));
            } else {
                if let Ok(mut buf) = collected_cb.try_lock() {
                    buf.push_str(trimmed);
                    buf.push('\n');
                }
                let _ = tx_cb.send(AdapterEvent::Log(trimmed.to_string()));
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
        if outcome.cancelled {
            return RunResult {
                success: false,
                error: Some("cancelled".into()),
                exit_code: outcome.exit_code,
                ..Default::default()
            };
        }
        if outcome.timed_out {
            return RunResult {
                success: false,
                error: Some(format!("timeout after {}s", req.timeout_sec)),
                exit_code: outcome.exit_code,
                ..Default::default()
            };
        }

        let collected_text = collected.lock().await.clone();
        let output = if collected_text.trim().is_empty() {
            // maybe the whole stdout is one pretty-printed JSON document
            std::str::from_utf8(outcome.stdout.as_bytes())
                .ok()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .and_then(|v| extract_text(&v))
                .unwrap_or_else(|| outcome.stdout.trim().to_string())
        } else {
            collected_text.trim().to_string()
        };

        let success = outcome.exit_code == Some(0);
        let error = if success {
            None
        } else {
            let err = tail(&outcome.stderr, 2000);
            Some(if err.is_empty() {
                format!(
                    "process exited with code {}",
                    outcome.exit_code.unwrap_or(-1)
                )
            } else {
                err
            })
        };
        RunResult {
            success,
            output,
            error,
            exit_code: outcome.exit_code,
            ..Default::default()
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

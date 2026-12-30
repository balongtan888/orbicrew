//! Sidecar plugin adapters — plug in a new Agent Adapter **without touching the
//! core scheduler or recompiling OrbiCrew**.
//!
//! Drop a JSON manifest into `ORBICREW_PLUGINS_DIR` (default `<repo>/plugins`):
//!
//! ```json
//! {
//!   "type": "my_agent",
//!   "name": "My Agent",
//!   "description": "Custom sidecar adapter",
//!   "command": ["/path/to/my-agent-adapter", "--stdio"],
//!   "capabilities": ["submit", "cancel", "stream_logs"]
//! }
//! ```
//!
//! Protocol (one JSON line on stdin → JSON lines on stdout):
//!   stdin : {"action":"submit","request":{...RunRequest...}}
//!   stdout: {"event":"log","message":"..."} ...
//!           {"event":"result","success":true,"output":"...","error":null}
//!   also  : {"action":"check_auth","config":{...},"secrets":{...}} ->
//!           {"installed":true,"authenticated":true,"detail":"..."}
//!   also  : {"action":"discover", ...} -> {"capabilities":["..."]}

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::Mutex;

use super::process::{run_process, tail, ProcessControl, ProcessSpec};
use super::{
    AdapterEvent, AdapterInfo, AgentAdapter, AuthStatus, Capability, RunRequest, RunResult,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginManifest {
    #[serde(rename = "type")]
    pub adapter_type: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub command: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<Capability>,
    #[serde(default)]
    pub config_schema: Value,
    #[serde(default)]
    pub secrets_schema: Value,
}

pub fn manifest_to_info(m: &PluginManifest) -> AdapterInfo {
    AdapterInfo {
        adapter_type: m.adapter_type.clone(),
        name: m.name.clone(),
        description: m.description.clone(),
        capabilities: m.capabilities.clone(),
        config_schema: if m.config_schema.is_null() {
            json!({"type": "object"})
        } else {
            m.config_schema.clone()
        },
        secrets_schema: if m.secrets_schema.is_null() {
            json!({"type": "object"})
        } else {
            m.secrets_schema.clone()
        },
    }
}

pub struct PluginAdapter {
    manifest: PluginManifest,
    manifest_path: PathBuf,
    config: Value,
    secrets: Value,
    ctl: Mutex<Option<Arc<ProcessControl>>>,
}

impl PluginAdapter {
    pub fn new(
        manifest: PluginManifest,
        manifest_path: PathBuf,
        config: Value,
        secrets: Value,
    ) -> Self {
        Self {
            manifest,
            manifest_path,
            config,
            secrets,
            ctl: Mutex::new(None),
        }
    }

    fn resolved(&self) -> (String, Vec<String>) {
        let mut command = self.manifest.command.clone();
        if command.is_empty() {
            return (String::new(), vec![]);
        }
        let program = command.remove(0);
        let p = Path::new(&program);
        let program = if p.is_relative()
            && (program.contains('/') || program.contains('\\'))
            || program.starts_with('.')
        {
            let dir = self
                .manifest_path
                .parent()
                .unwrap_or_else(|| Path::new("."));
            dir.join(&program).to_string_lossy().to_string()
        } else {
            program
        };
        (program, command)
    }

    async fn call_once(&self, payload: Value, timeout_sec: u64) -> Result<Value, String> {
        let (program, args) = self.resolved();
        if program.is_empty() {
            return Err("plugin manifest has empty command".into());
        }
        let ctl = Arc::new(ProcessControl::new());
        let outcome = run_process(
            ProcessSpec {
                program,
                args,
                cwd: self
                    .manifest_path
                    .parent()
                    .map(|p| p.to_string_lossy().to_string()),
                env: vec![],
                stdin_text: Some(payload.to_string()),
                timeout_sec,
            },
            None,
            ctl,
            None,
            None,
        )
        .await;
        if let Some(e) = outcome.spawn_error {
            return Err(e);
        }
        if outcome.timed_out {
            return Err("plugin timed out".into());
        }
        for line in outcome.stdout.lines().rev() {
            let t = line.trim();
            if t.is_empty() {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(t) {
                return Ok(v);
            }
        }
        Err(format!(
            "plugin produced no JSON response (exit={:?}) {}",
            outcome.exit_code,
            tail(&outcome.stderr, 300)
        ))
    }
}

#[async_trait]
impl AgentAdapter for PluginAdapter {
    fn info(&self) -> AdapterInfo {
        manifest_to_info(&self.manifest)
    }

    async fn check_auth(&self) -> AuthStatus {
        let payload =
            json!({"action": "check_auth", "config": self.config, "secrets": self.secrets});
        match self.call_once(payload, 15).await {
            Ok(v) => AuthStatus {
                installed: v.get("installed").and_then(|x| x.as_bool()).unwrap_or(true),
                authenticated: v
                    .get("authenticated")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false),
                detail: v
                    .get("detail")
                    .and_then(|x| x.as_str())
                    .unwrap_or("plugin check_auth")
                    .to_string(),
            },
            Err(e) => AuthStatus::not_installed(e),
        }
    }

    async fn discover(&self) -> Vec<String> {
        let payload = json!({"action": "discover", "config": self.config, "secrets": self.secrets});
        match self.call_once(payload, 15).await {
            Ok(v) => v
                .get("capabilities")
                .and_then(|c| c.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default(),
            Err(_) => Vec::new(),
        }
    }

    async fn submit(&self, req: RunRequest, tx: UnboundedSender<AdapterEvent>) -> RunResult {
        let (program, args) = self.resolved();
        if program.is_empty() {
            return RunResult::fail("plugin manifest has empty command");
        }
        let result_state: Arc<Mutex<Option<RunResult>>> = Arc::new(Mutex::new(None));
        let tx_cb = tx.clone();
        let rs = result_state.clone();
        let on_line: super::process::LineCallback = Arc::new(move |line: &str| {
            let t = line.trim();
            if t.is_empty() {
                return;
            }
            match serde_json::from_str::<Value>(t) {
                Ok(v) => {
                    let event = v.get("event").and_then(|e| e.as_str()).unwrap_or("");
                    match event {
                        "log" => {
                            if let Some(m) = v.get("message").and_then(|m| m.as_str()) {
                                let _ = tx_cb.send(AdapterEvent::Log(m.to_string()));
                            }
                        }
                        "status" => {
                            if let Some(m) = v.get("message").and_then(|m| m.as_str()) {
                                let _ = tx_cb.send(AdapterEvent::Status(m.to_string()));
                            }
                        }
                        "artifact" => {
                            if let Some(p) = v.get("path").and_then(|m| m.as_str()) {
                                let _ = tx_cb.send(AdapterEvent::Artifact(p.to_string()));
                            }
                        }
                        "raw" => {
                            let _ = tx_cb.send(AdapterEvent::Raw(
                                v.get("data").cloned().unwrap_or(v.clone()),
                            ));
                        }
                        "result" => {
                            if let Ok(r) = serde_json::from_value::<RunResult>(v) {
                                if let Ok(mut g) = rs.try_lock() {
                                    *g = Some(r);
                                }
                            }
                        }
                        _ => {
                            let _ = tx_cb.send(AdapterEvent::Raw(v));
                        }
                    }
                }
                Err(_) => {
                    let _ = tx_cb.send(AdapterEvent::Log(t.to_string()));
                }
            }
        });

        let ctl = Arc::new(ProcessControl::new());
        *self.ctl.lock().await = Some(ctl.clone());
        let payload = json!({"action": "submit", "request": req});
        let outcome = run_process(
            ProcessSpec {
                program,
                args,
                cwd: self
                    .manifest_path
                    .parent()
                    .map(|p| p.to_string_lossy().to_string()),
                env: vec![],
                stdin_text: Some(payload.to_string()),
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
        if let Some(r) = result_state.lock().await.clone() {
            return r;
        }
        RunResult {
            success: false,
            error: Some(format!(
                "plugin exited without a result event (exit={:?}) {}",
                outcome.exit_code,
                tail(&outcome.stderr, 500)
            )),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_plugin_commands_with_backslash_separators_resolve_from_manifest_dir() {
        let adapter = PluginAdapter::new(
            PluginManifest {
                adapter_type: "demo".into(),
                name: "Demo".into(),
                description: String::new(),
                command: vec!["bin\\agent.exe".into(), "--stdio".into()],
                capabilities: vec![],
                config_schema: Value::Null,
                secrets_schema: Value::Null,
            },
            PathBuf::from("/opt/plugins/demo/manifest.json"),
            json!({}),
            json!({}),
        );
        let (program, args) = adapter.resolved();
        let expected = Path::new("/opt/plugins/demo")
            .join("bin\\agent.exe")
            .to_string_lossy()
            .to_string();
        assert_eq!(program, expected);
        assert_eq!(args, vec!["--stdio".to_string()]);
    }
}

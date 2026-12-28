//! Generic CLI adapter — wrap any local executable as an OrbiCrew agent.
//!
//! Config:
//!   command            executable (name or path)
//!   args               argument templates (default `["{{prompt}}"]`)
//!   prompt_via         "arg" (default) | "stdin"
//!   env                extra environment variables
//!   success_exit_codes default [0]
//!   capabilities       capability tags returned by discover()

use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::Mutex;

use super::process::{run_process, tail, ProcessControl, ProcessSpec};
use super::{
    base_vars, cfg_str, cfg_str_or, cfg_vec_str, command_exists, env_map, render_template,
    AdapterEvent, AdapterInfo, AgentAdapter, AuthStatus, Capability, RunRequest, RunResult,
};

pub fn info() -> AdapterInfo {
    AdapterInfo {
        adapter_type: "generic_cli".into(),
        name: "Generic CLI Agent".into(),
        description:
            "Run any local CLI agent as a subprocess. The prompt is passed as a template argument or via stdin."
                .into(),
        capabilities: vec![
            Capability::Submit,
            Capability::Cancel,
            Capability::PauseResume,
            Capability::StreamLogs,
            Capability::HealthCheck,
        ],
        config_schema: json!({
            "type": "object",
            "required": ["command"],
            "properties": {
                "command": {"type": "string", "description": "Executable name or absolute path"},
                "args": {"type": "array", "items": {"type": "string"},
                          "description": "Argument templates. Supports {{prompt}}, {{task_id}}, {{workspace}}, {{run_dir}}, {{context}}"},
                "prompt_via": {"type": "string", "enum": ["arg", "stdin"], "default": "arg"},
                "env": {"type": "object", "description": "Extra environment variables"},
                "success_exit_codes": {"type": "array", "items": {"type": "integer"}, "default": [0]},
                "capabilities": {"type": "array", "items": {"type": "string"},
                                  "description": "Capability tags advertised by discover()"}
            }
        }),
        secrets_schema: json!({"type": "object", "description": "Optional env secrets, passed as env vars prefixed ORBICREW_SECRET_"}),
    }
}

pub struct GenericCliAdapter {
    config: Value,
    secrets: Value,
    ctl: Mutex<Option<Arc<ProcessControl>>>,
}

impl GenericCliAdapter {
    pub fn new(config: Value, secrets: Value) -> Self {
        Self {
            config,
            secrets,
            ctl: Mutex::new(None),
        }
    }
}

#[async_trait]
impl AgentAdapter for GenericCliAdapter {
    fn info(&self) -> AdapterInfo {
        info()
    }

    async fn check_auth(&self) -> AuthStatus {
        match cfg_str(&self.config, "command") {
            None => AuthStatus::not_installed("config.command is required"),
            Some(cmd) => {
                if command_exists(&cmd) {
                    AuthStatus::ok(format!("`{cmd}` found"))
                } else {
                    AuthStatus::not_installed(format!("`{cmd}` not found in PATH"))
                }
            }
        }
    }

    async fn discover(&self) -> Vec<String> {
        cfg_vec_str(&self.config, "capabilities")
    }

    async fn submit(&self, req: RunRequest, tx: UnboundedSender<AdapterEvent>) -> RunResult {
        let Some(program) = cfg_str(&self.config, "command") else {
            return RunResult::fail("generic_cli: config.command is required");
        };
        let vars = base_vars(&req);
        let prompt_via = cfg_str_or(&self.config, "prompt_via", "arg");
        let raw_args = cfg_vec_str(&self.config, "args");
        let args: Vec<String> = if prompt_via == "stdin" {
            raw_args.iter().map(|a| render_template(a, &vars)).collect()
        } else if raw_args.is_empty() {
            vec![req.prompt.clone()]
        } else {
            raw_args.iter().map(|a| render_template(a, &vars)).collect()
        };
        let stdin_text = if prompt_via == "stdin" {
            Some(req.prompt.clone())
        } else {
            None
        };

        let mut env = env_map(&self.config, "env");
        if let Some(obj) = self.secrets.as_object() {
            for (k, v) in obj {
                if let Some(s) = v.as_str() {
                    env.push((
                        format!("ORBICREW_SECRET_{}", k.to_ascii_uppercase()),
                        s.to_string(),
                    ));
                }
            }
        }

        let ctl = Arc::new(ProcessControl::new());
        *self.ctl.lock().await = Some(ctl.clone());

        let outcome = run_process(
            ProcessSpec {
                program: program.clone(),
                args,
                cwd: Some(req.workspace.clone()),
                env,
                stdin_text,
                timeout_sec: req.timeout_sec,
            },
            Some(tx),
            ctl.clone(),
            None,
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
                raw: Some(json!({"cancelled": true})),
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

        let success_codes: Vec<i64> = self
            .config
            .get("success_exit_codes")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
            .unwrap_or_else(|| vec![0]);
        let code = outcome.exit_code.unwrap_or(-1) as i64;
        let success = success_codes.contains(&code);

        if success {
            RunResult {
                success: true,
                output: outcome.stdout.trim().to_string(),
                exit_code: outcome.exit_code,
                ..Default::default()
            }
        } else {
            let stderr_tail = tail(&outcome.stderr, 2000);
            let msg = if stderr_tail.is_empty() {
                format!(
                    "process exited with code {}",
                    outcome.exit_code.unwrap_or(-1)
                )
            } else {
                stderr_tail
            };
            RunResult {
                success: false,
                output: outcome.stdout.trim().to_string(),
                error: Some(msg),
                exit_code: outcome.exit_code,
                ..Default::default()
            }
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

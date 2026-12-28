//! Unified Agent Adapter SDK.
//!
//! Every external agent (CLI, HTTP API, MCP, A2A, sidecar plugin) is wrapped
//! behind the `AgentAdapter` trait so the orchestration engine never needs to
//! know vendor specifics. Capabilities are declared explicitly — unsupported
//! operations are reported as errors instead of being faked.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;

pub mod a2a;
pub mod anthropic;
pub mod claude_code;
pub mod cli;
pub mod codex;
pub mod http_api;
pub mod mcp;
pub mod openai;
pub mod plugin;
pub mod process;
pub mod simple;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Submit,
    Cancel,
    PauseResume,
    StreamLogs,
    SessionResume,
    Discover,
    HealthCheck,
    CostReport,
    StructuredOutput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdapterInfo {
    #[serde(rename = "type")]
    pub adapter_type: String,
    pub name: String,
    pub description: String,
    pub capabilities: Vec<Capability>,
    pub config_schema: Value,
    pub secrets_schema: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRequest {
    pub task_id: String,
    pub node_id: Option<String>,
    pub prompt: String,
    pub workspace: String,
    pub run_dir: String,
    pub timeout_sec: u64,
    pub config: Value,
    pub secrets: Value,
    pub context: Value,
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RunResult {
    pub success: bool,
    pub output: String,
    pub error: Option<String>,
    pub exit_code: Option<i32>,
    pub session_id: Option<String>,
    pub cost_usd: Option<f64>,
    pub tokens: Option<i64>,
    pub raw: Option<Value>,
}

impl RunResult {
    pub fn ok(output: impl Into<String>) -> Self {
        Self {
            success: true,
            output: output.into(),
            ..Default::default()
        }
    }
    pub fn fail(error: impl Into<String>) -> Self {
        Self {
            success: false,
            error: Some(error.into()),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone)]
pub enum AdapterEvent {
    Log(String),
    LogErr(String),
    Raw(Value),
    Status(String),
    Artifact(String),
}

#[derive(Debug, Clone, Serialize)]
pub struct AuthStatus {
    pub installed: bool,
    pub authenticated: bool,
    pub detail: String,
}

impl AuthStatus {
    pub fn ok(detail: impl Into<String>) -> Self {
        Self {
            installed: true,
            authenticated: true,
            detail: detail.into(),
        }
    }
    pub fn not_installed(detail: impl Into<String>) -> Self {
        Self {
            installed: false,
            authenticated: false,
            detail: detail.into(),
        }
    }
    pub fn unknown(detail: impl Into<String>) -> Self {
        Self {
            installed: true,
            authenticated: false,
            detail: detail.into(),
        }
    }
}

#[async_trait]
pub trait AgentAdapter: Send + Sync {
    fn info(&self) -> AdapterInfo;
    async fn check_auth(&self) -> AuthStatus;
    async fn discover(&self) -> Vec<String> {
        Vec::new()
    }
    async fn submit(&self, req: RunRequest, tx: UnboundedSender<AdapterEvent>) -> RunResult;
    async fn cancel(&self) -> Result<(), String> {
        Err("cancel is not supported by this adapter".into())
    }
    async fn pause(&self) -> Result<(), String> {
        Err("pause is not supported by this adapter".into())
    }
    async fn resume(&self) -> Result<(), String> {
        Err("resume is not supported by this adapter".into())
    }
    async fn resource_status(&self) -> Value {
        json!({})
    }
}

// ---------- config helpers ----------

pub fn cfg_str(config: &Value, key: &str) -> Option<String> {
    config
        .get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn cfg_str_or(config: &Value, key: &str, default: &str) -> String {
    cfg_str(config, key).unwrap_or_else(|| default.to_string())
}

pub fn cfg_vec_str(config: &Value, key: &str) -> Vec<String> {
    config
        .get(key)
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

pub fn cfg_u64(config: &Value, key: &str) -> Option<u64> {
    config.get(key).and_then(|v| v.as_u64())
}

pub fn cfg_bool(config: &Value, key: &str, default: bool) -> bool {
    config.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
}

/// Simple template substitution used by CLI args, prompts, HTTP bodies.
pub fn render_template(template: &str, vars: &HashMap<&str, String>) -> String {
    let mut out = template.to_string();
    for (k, v) in vars {
        out = out.replace(&format!("{{{{{k}}}}}"), v);
    }
    out
}

pub fn render_value(value: &Value, vars: &HashMap<&str, String>) -> Value {
    match value {
        Value::String(s) => Value::String(render_template(s, vars)),
        Value::Array(a) => Value::Array(a.iter().map(|v| render_value(v, vars)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), render_value(v, vars)))
                .collect(),
        ),
        other => other.clone(),
    }
}

pub fn command_exists(program: &str) -> bool {
    let p = Path::new(program);
    if program.contains('/') || program.contains('\\') {
        return p.exists();
    }
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
        .unwrap_or(false)
}

pub fn env_map(config: &Value, key: &str) -> Vec<(String, String)> {
    config
        .get(key)
        .and_then(|v| v.as_object())
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

pub fn secrets_map(secrets: &Value) -> HashMap<String, String> {
    secrets
        .as_object()
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

pub fn base_vars<'a>(req: &'a RunRequest) -> HashMap<&'a str, String> {
    let mut vars: HashMap<&str, String> = HashMap::new();
    vars.insert("prompt", req.prompt.clone());
    vars.insert("task_id", req.task_id.clone());
    vars.insert("workspace", req.workspace.clone());
    vars.insert("run_dir", req.run_dir.clone());
    vars.insert("context", req.context.to_string());
    vars.insert("session_id", req.session_id.clone().unwrap_or_default());
    vars
}

// ---------- registry ----------

pub type AdapterFactory = Arc<dyn Fn(Value, Value) -> Arc<dyn AgentAdapter> + Send + Sync>;

#[derive(Clone)]
pub struct AdapterMeta {
    pub info: AdapterInfo,
    pub factory: AdapterFactory,
}

#[derive(Clone, Default)]
pub struct AdapterRegistry {
    metas: HashMap<String, AdapterMeta>,
}

fn factory<F, A>(f: F) -> AdapterFactory
where
    F: Fn(Value, Value) -> A + Send + Sync + 'static,
    A: AgentAdapter + 'static,
{
    Arc::new(move |config, secrets| Arc::new(f(config, secrets)))
}

impl AdapterRegistry {
    pub fn new() -> Self {
        let mut reg = AdapterRegistry::default();
        reg.register_builtins();
        reg
    }

    fn register(&mut self, info: AdapterInfo, factory: AdapterFactory) {
        self.metas
            .insert(info.adapter_type.clone(), AdapterMeta { info, factory });
    }

    fn register_builtins(&mut self) {
        use crate::adapters::{
            a2a, anthropic, claude_code, cli, codex, http_api, mcp, openai, simple,
        };

        let info = codex::info();
        self.register(info, factory(|c, s| codex::CodexAdapter::new(c, s)));

        let info = claude_code::info();
        self.register(
            info,
            factory(|c, s| claude_code::ClaudeCodeAdapter::new(c, s)),
        );

        let info = simple::qwen_info();
        self.register(info, factory(|c, s| simple::SimpleCliAdapter::qwen(c, s)));

        let info = simple::workbuddy_info();
        self.register(
            info,
            factory(|c, s| simple::SimpleCliAdapter::workbuddy(c, s)),
        );

        let info = simple::opencode_info();
        self.register(
            info,
            factory(|c, s| simple::SimpleCliAdapter::opencode(c, s)),
        );

        let info = cli::info();
        self.register(info, factory(|c, s| cli::GenericCliAdapter::new(c, s)));

        let info = openai::info();
        self.register(info, factory(|c, s| openai::OpenAiCompatAdapter::new(c, s)));

        let info = anthropic::info();
        self.register(info, factory(|c, s| anthropic::AnthropicAdapter::new(c, s)));

        let info = http_api::info();
        self.register(info, factory(|c, s| http_api::HttpApiAdapter::new(c, s)));

        let info = mcp::info();
        self.register(info, factory(|c, s| mcp::McpAdapter::new(c, s)));

        let info = a2a::info();
        self.register(info, factory(|c, s| a2a::A2aAdapter::new(c, s)));
    }

    pub fn list(&self) -> Vec<AdapterInfo> {
        let mut v: Vec<AdapterInfo> = self.metas.values().map(|m| m.info.clone()).collect();
        v.sort_by(|a, b| a.adapter_type.cmp(&b.adapter_type));
        v
    }

    pub fn get(&self, adapter_type: &str) -> Option<&AdapterMeta> {
        self.metas.get(adapter_type)
    }

    pub fn create(
        &self,
        adapter_type: &str,
        config: Value,
        secrets: Value,
    ) -> Result<Arc<dyn AgentAdapter>, String> {
        let meta = self
            .metas
            .get(adapter_type)
            .ok_or_else(|| format!("unknown adapter_type: {adapter_type}"))?;
        Ok((meta.factory)(config, secrets))
    }

    pub fn register_plugin(
        &mut self,
        manifest: &plugin::PluginManifest,
        manifest_path: &Path,
    ) -> Result<(), String> {
        let adapter_type = manifest.adapter_type.clone();
        let info = plugin::manifest_to_info(manifest);
        let m = manifest.clone();
        let path = manifest_path.to_path_buf();
        self.register(
            info,
            Arc::new(move |config, secrets| {
                Arc::new(plugin::PluginAdapter::new(
                    m.clone(),
                    path.clone(),
                    config,
                    secrets,
                ))
            }),
        );
        let _ = adapter_type;
        Ok(())
    }

    /// Scan `dir` for `*.json` adapter manifests (sidecar plugin protocol).
    pub fn load_plugins(&mut self, dir: &Path) -> Vec<String> {
        let mut loaded = Vec::new();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return loaded;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            match serde_json::from_str::<plugin::PluginManifest>(&text) {
                Ok(manifest) => {
                    if let Err(err) = self.register_plugin(&manifest, &path) {
                        tracing::warn!("plugin {} skipped: {}", path.display(), err);
                    } else {
                        loaded.push(manifest.adapter_type);
                    }
                }
                Err(err) => tracing::warn!("invalid plugin manifest {}: {}", path.display(), err),
            }
        }
        loaded
    }
}

//! Shared integration-test harness: boots a real OrbiCrew server on an ephemeral
//! port with an isolated SQLite database, workspace and plugin directory.
#![allow(dead_code)]

use orbicrew_server::adapters::AdapterRegistry;
use orbicrew_server::config::Settings;
use orbicrew_server::events::EventBus;
use orbicrew_server::scheduler::Orchestrator;
use orbicrew_server::state::AppState;
use orbicrew_server::{build_router, db};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct TestConfig {
    pub auth_enabled: bool,
    /// Sidecar plugin manifests written to the per-test plugins dir before load.
    pub plugins: Vec<Value>,
}

impl Default for TestConfig {
    fn default() -> Self {
        Self {
            auth_enabled: false,
            plugins: vec![],
        }
    }
}

pub struct TestServer {
    pub base: String,
    pub state: Arc<AppState>,
    pub client: reqwest::Client,
    pub settings: Settings,
    pub root: PathBuf,
}

pub fn temp_dir(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "orbicrew-it-{name}-{}",
        uuid::Uuid::new_v4().simple()
    ))
}

pub async fn start(name: &str) -> TestServer {
    start_with(name, TestConfig::default()).await
}

pub async fn start_with(name: &str, cfg: TestConfig) -> TestServer {
    let root = temp_dir(name);
    let data_dir = root.join("data");
    let workspace_root = data_dir.join("workspaces");
    let plugins_dir = root.join("plugins");
    let dist = root.join("dist");
    for d in [&data_dir, &workspace_root, &plugins_dir] {
        std::fs::create_dir_all(d).unwrap();
    }
    for (i, m) in cfg.plugins.iter().enumerate() {
        std::fs::write(
            plugins_dir.join(format!("plugin-{i}.json")),
            serde_json::to_string_pretty(m).unwrap(),
        )
        .unwrap();
    }
    let db_path = data_dir.join("orbicrew.db");
    let settings = Settings {
        data_dir: data_dir.clone(),
        database_url: format!("sqlite://{}", db_path.display()),
        secret_key: "orbicrew-integration-test-secret".into(),
        auth_enabled: cfg.auth_enabled,
        admin_user: "admin".into(),
        admin_password: "orbicrew".into(),
        plugins_dir,
        frontend_dist: dist,
        workspace_root,
        default_timeout_sec: 30,
        default_max_retries: 1,
        planner_base_url: None,
        planner_api_key: None,
        planner_model: None,
        host: "127.0.0.1".into(),
        port: 0,
        version: "0.1.0-test".into(),
    };
    let pool = db::init_pool(&settings).await.expect("init db pool");
    let mut registry = AdapterRegistry::new();
    registry.load_plugins(&settings.plugins_dir);
    let registry = Arc::new(registry);
    let bus = EventBus::new();
    let orchestrator = Orchestrator::new(
        settings.clone(),
        pool.clone(),
        bus.clone(),
        registry.clone(),
    );
    let state = Arc::new(AppState {
        settings: settings.clone(),
        pool,
        bus,
        registry,
        orchestrator: orchestrator.clone(),
        http: reqwest::Client::new(),
        started: Instant::now(),
    });
    orchestrator.start();
    let app = build_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let base = format!("http://{addr}");
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap();
    for _ in 0..80 {
        if let Ok(r) = client.get(format!("{base}/api/health")).send().await {
            if r.status().is_success() {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    TestServer {
        base,
        state,
        client,
        settings,
        root,
    }
}

/// Boot a second orchestrator against the same database to simulate a restart.
pub fn respawn_orchestrator(srv: &TestServer) -> Arc<Orchestrator> {
    let orch = Orchestrator::new(
        srv.settings.clone(),
        srv.state.pool.clone(),
        srv.state.bus.clone(),
        srv.state.registry.clone(),
    );
    orch.start();
    orch
}

impl TestServer {
    pub fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    pub async fn get(&self, path: &str) -> (u16, Value) {
        let r = self.client.get(self.url(path)).send().await.unwrap();
        let status = r.status().as_u16();
        let body = r.json::<Value>().await.unwrap_or(Value::Null);
        (status, body)
    }

    pub async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        let r = self
            .client
            .post(self.url(path))
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = r.status().as_u16();
        let body = r.json::<Value>().await.unwrap_or(Value::Null);
        (status, body)
    }

    pub async fn patch(&self, path: &str, body: Value) -> (u16, Value) {
        let r = self
            .client
            .patch(self.url(path))
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = r.status().as_u16();
        let body = r.json::<Value>().await.unwrap_or(Value::Null);
        (status, body)
    }

    pub async fn put(&self, path: &str, body: Value) -> (u16, Value) {
        let r = self
            .client
            .put(self.url(path))
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = r.status().as_u16();
        let body = r.json::<Value>().await.unwrap_or(Value::Null);
        (status, body)
    }

    pub async fn delete(&self, path: &str) -> (u16, Value) {
        let r = self.client.delete(self.url(path)).send().await.unwrap();
        let status = r.status().as_u16();
        let body = r.json::<Value>().await.unwrap_or(Value::Null);
        (status, body)
    }

    pub async fn create_agent(&self, body: Value) -> String {
        let (st, v) = self.post("/api/agents", body).await;
        assert_eq!(st, 201, "create agent failed: {v}");
        v.pointer("/agent/id")
            .and_then(|x| x.as_str())
            .expect("agent id")
            .to_string()
    }

    pub async fn create_task(&self, body: Value) -> String {
        let (st, v) = self.post("/api/tasks", body).await;
        assert_eq!(st, 201, "create task failed: {v}");
        v.pointer("/task/id")
            .and_then(|x| x.as_str())
            .expect("task id")
            .to_string()
    }

    pub async fn task(&self, id: &str) -> Value {
        let (st, v) = self.get(&format!("/api/tasks/{id}")).await;
        assert_eq!(st, 200, "get task failed: {v}");
        v.get("task").cloned().unwrap_or(Value::Null)
    }

    /// Poll a task until its status is one of `statuses`; panics with the last snapshot on timeout.
    pub async fn wait_task(&self, id: &str, statuses: &[&str], timeout: Duration) -> Value {
        let deadline = Instant::now() + timeout;
        let mut last = Value::Null;
        loop {
            last = self.task(id).await;
            let st = last.get("status").and_then(|s| s.as_str()).unwrap_or("");
            if statuses.contains(&st) {
                return last;
            }
            if Instant::now() >= deadline {
                panic!(
                    "task {id} did not reach {statuses:?} in {timeout:?}; last snapshot: {last}"
                );
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub async fn events(&self, id: &str) -> Vec<Value> {
        let (_, v) = self.get(&format!("/api/tasks/{id}/events?limit=500")).await;
        v.get("events")
            .and_then(|e| e.as_array())
            .cloned()
            .unwrap_or_default()
    }

    pub fn demo_agent(&self) -> String {
        env!("CARGO_BIN_EXE_demo_agent").to_string()
    }
    pub fn example_plugin(&self) -> String {
        env!("CARGO_BIN_EXE_example_plugin").to_string()
    }
    pub fn mcp_echo_server(&self) -> String {
        env!("CARGO_BIN_EXE_mcp_echo_server").to_string()
    }
}

/// Build a `generic_cli` agent payload running the bundled `demo_agent`.
pub fn demo_cli_agent(
    demo: &str,
    name: &str,
    caps: &[&str],
    priority: i64,
    args: &[&str],
) -> Value {
    let mut full_args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    full_args.push("{{prompt}}".into());
    json!({
        "name": name,
        "vendor": "OrbiCrew",
        "adapter_type": "generic_cli",
        "description": "test demo_agent",
        "config": {"command": demo, "args": full_args, "prompt_via": "arg"},
        "capabilities": caps,
        "concurrency_limit": 2,
        "priority": priority
    })
}

//! Central orchestrator: task queue, manual/auto routing, DAG workflows,
//! retries/fallback, pause/resume/cancel, persistence and realtime events.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};
use sqlx::SqlitePool;
use tokio::sync::mpsc::unbounded_channel;
use tokio::sync::{Mutex, Notify};
use tokio::task::JoinHandle;

use crate::adapters::{AdapterEvent, AdapterRegistry, AgentAdapter, RunRequest, RunResult};
use crate::config::Settings;
use crate::crypto::{decrypt_json, new_id, now_iso};
use crate::events::EventBus;
use crate::models::{parse_json, parse_json_or, AgentRow, NodeRow, TaskRow};
use crate::routing::{parse_caps, select_agent, writes_conflict};

fn lock<T>(m: &StdMutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Single-pass placeholder expansion for workflow node prompts. Substituted
/// values (the user's prompt, upstream results, context, workspace path) must
/// never be scanned again, otherwise text such as `{{context}}` inside a
/// prompt or an agent result would be replaced unexpectedly.
fn render_prompt_template(
    template: &str,
    prompt: &str,
    task_id: &str,
    context: &str,
    workspace: &str,
    node_results: &[(String, Option<String>)],
) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(pos) = rest.find("{{") {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        if let Some(after) = tail.strip_prefix("{{prompt}}") {
            out.push_str(prompt);
            rest = after;
        } else if let Some(after) = tail.strip_prefix("{{task_id}}") {
            out.push_str(task_id);
            rest = after;
        } else if let Some(after) = tail.strip_prefix("{{context}}") {
            out.push_str(context);
            rest = after;
        } else if let Some(after) = tail.strip_prefix("{{workspace}}") {
            out.push_str(workspace);
            rest = after;
        } else if let Some(after) = tail.strip_prefix("{{nodes.") {
            if let Some(end) = after.find(".result}}") {
                let key = &after[..end];
                if let Some((_, result)) = node_results.iter().find(|(k, _)| k == key) {
                    out.push_str(result.as_deref().unwrap_or(""));
                    rest = &after[end + ".result}}".len()..];
                } else {
                    out.push_str("{{");
                    rest = &tail[2..];
                }
            } else {
                out.push_str("{{");
                rest = &tail[2..];
            }
        } else {
            out.push_str("{{");
            rest = &tail[2..];
        }
    }
    out.push_str(rest);
    out
}

#[derive(Debug, Clone, Default)]
pub struct EmitEvent {
    pub task_id: Option<String>,
    pub node_id: Option<String>,
    pub agent_id: Option<String>,
    pub kind: String,
    pub level: String,
    pub message: String,
    pub data: Value,
}

pub struct ActiveRun {
    pub adapter: Arc<dyn AgentAdapter>,
    pub node_id: Option<String>,
    pub agent_id: String,
}

struct SlotGuard {
    orch: Arc<Orchestrator>,
    agent_id: String,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        let mut m = lock(&self.orch.agent_running);
        if let Some(v) = m.get_mut(&self.agent_id) {
            *v -= 1;
            if *v <= 0 {
                m.remove(&self.agent_id);
            }
        }
    }
}

struct ActiveGuard {
    orch: Arc<Orchestrator>,
    key: String,
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        lock(&self.orch.active).remove(&self.key);
    }
}

struct WritesGuard {
    orch: Arc<Orchestrator>,
    task_id: String,
    node_id: String,
}

impl Drop for WritesGuard {
    fn drop(&mut self) {
        if let Some(m) = lock(&self.orch.wf_writes).get_mut(&self.task_id) {
            m.remove(&self.node_id);
        }
    }
}

pub struct Orchestrator {
    pub pool: SqlitePool,
    pub settings: Settings,
    pub bus: EventBus,
    pub registry: Arc<AdapterRegistry>,
    pub http: reqwest::Client,
    active: StdMutex<HashMap<String, Arc<ActiveRun>>>,
    task_handles: Mutex<HashMap<String, JoinHandle<()>>>,
    agent_running: StdMutex<HashMap<String, i64>>,
    wf_writes: StdMutex<HashMap<String, HashMap<String, Vec<String>>>>,
    wake: Notify,
    shutdown: AtomicBool,
}

pub fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let out: String = s.chars().take(max_chars).collect();
    format!("{out}…")
}

pub fn parse_tried(json: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(json).unwrap_or_default()
}

pub fn add_tried(json: &str, id: &str) -> String {
    let mut v = parse_tried(json);
    if !v.iter().any(|x| x == id) {
        v.push(id.to_string());
    }
    serde_json::to_string(&v).unwrap_or_else(|_| "[]".into())
}

fn summarize_raw(v: &Value) -> String {
    let t = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
    match t {
        "item.completed" | "item.started" => {
            let itype = v
                .pointer("/item/type")
                .and_then(|x| x.as_str())
                .unwrap_or("");
            let text = v
                .pointer("/item/text")
                .and_then(|x| x.as_str())
                .map(|s| truncate(s, 200))
                .unwrap_or_default();
            format!("item {itype} {text}").trim().to_string()
        }
        "turn.completed" => "turn completed".into(),
        "result" => v
            .get("result")
            .and_then(|x| x.as_str())
            .map(|s| truncate(s, 200))
            .unwrap_or_else(|| "result".into()),
        "" => truncate(&v.to_string(), 200),
        other => other.to_string(),
    }
}

pub fn aggregate_workflow(nodes: &[NodeRow]) -> String {
    let mut sorted: Vec<&NodeRow> = nodes.iter().collect();
    sorted.sort_by_key(|n| n.order_index);
    if sorted.len() == 1 {
        return sorted[0].result.clone().unwrap_or_default();
    }
    sorted
        .iter()
        .filter(|n| n.status == "completed")
        .map(|n| format!("### {}\n\n{}", n.name, n.result.clone().unwrap_or_default()))
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn collect_artifacts(workspace: &Path, since: SystemTime) -> Vec<String> {
    fn walk(dir: &Path, root: &Path, since: SystemTime, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            // lstat instead of stat: never follow symlinks. A task can create
            // a symlink to outside the workspace (or a directory cycle), which
            // must not leak into the artifact list or hang the walker.
            let Ok(meta) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            let ft = meta.file_type();
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                if matches!(
                    name.as_str(),
                    ".git" | "node_modules" | "target" | ".orbicrew"
                ) {
                    continue;
                }
                walk(&p, root, since, out);
            } else if ft.is_file() {
                if let Ok(modified) = meta.modified() {
                    if modified >= since {
                        if let Ok(rel) = p.strip_prefix(root) {
                            out.push(rel.to_string_lossy().to_string());
                        }
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(workspace, workspace, since, &mut out);
    out.sort();
    out.truncate(50);
    out
}

impl Orchestrator {
    pub fn new(
        settings: Settings,
        pool: SqlitePool,
        bus: EventBus,
        registry: Arc<AdapterRegistry>,
    ) -> Arc<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Arc::new(Self {
            pool,
            settings,
            bus,
            registry,
            http,
            active: StdMutex::new(HashMap::new()),
            task_handles: Mutex::new(HashMap::new()),
            agent_running: StdMutex::new(HashMap::new()),
            wf_writes: StdMutex::new(HashMap::new()),
            wake: Notify::new(),
            shutdown: AtomicBool::new(false),
        })
    }

    pub fn wake(&self) {
        self.wake.notify_waiters();
    }

    pub fn running_counts(&self) -> HashMap<String, i64> {
        lock(&self.agent_running).clone()
    }

    pub fn active_of_task(&self, task_id: &str) -> Vec<Arc<ActiveRun>> {
        let prefix = format!("{task_id}:");
        lock(&self.active)
            .iter()
            .filter(|(k, _)| *k == task_id || k.starts_with(&prefix))
            .map(|(_, v)| v.clone())
            .collect()
    }

    // ---------- low-level DB helpers ----------

    pub async fn get_task(&self, id: &str) -> Option<TaskRow> {
        sqlx::query_as::<_, TaskRow>("SELECT * FROM tasks WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .ok()
            .flatten()
    }

    pub async fn get_agent(&self, id: &str) -> Option<AgentRow> {
        sqlx::query_as::<_, AgentRow>("SELECT * FROM agents WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .ok()
            .flatten()
    }

    pub async fn get_node(&self, id: &str) -> Option<NodeRow> {
        sqlx::query_as::<_, NodeRow>("SELECT * FROM task_nodes WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .ok()
            .flatten()
    }

    pub async fn list_nodes(&self, task_id: &str) -> Vec<NodeRow> {
        sqlx::query_as::<_, NodeRow>(
            "SELECT * FROM task_nodes WHERE task_id = ? ORDER BY order_index ASC",
        )
        .bind(task_id)
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default()
    }

    pub fn workspace_path(&self, task_id: &str) -> PathBuf {
        self.settings.workspace_root.join(task_id).join("work")
    }

    // ---------- events ----------

    pub async fn emit(&self, e: EmitEvent) {
        let ts = now_iso();
        let level = if e.level.is_empty() {
            "info".to_string()
        } else {
            e.level.clone()
        };
        let data = if e.data.is_null() {
            json!({})
        } else {
            e.data.clone()
        };
        let data_s = data.to_string();
        let res = sqlx::query(
            "INSERT INTO task_events(ts, task_id, node_id, agent_id, kind, level, message, data) VALUES(?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&ts)
        .bind(&e.task_id)
        .bind(&e.node_id)
        .bind(&e.agent_id)
        .bind(&e.kind)
        .bind(&level)
        .bind(&e.message)
        .bind(&data_s)
        .execute(&self.pool)
        .await;
        let id = res.map(|r| r.last_insert_rowid()).unwrap_or(0);
        let payload = json!({
            "type": "event",
            "event": {
                "id": id, "ts": ts, "task_id": e.task_id, "node_id": e.node_id, "agent_id": e.agent_id,
                "kind": e.kind, "level": level, "message": e.message, "data": data
            }
        });
        self.bus.publish(&payload);
    }

    // ---------- lifecycle ----------

    pub fn start(self: &Arc<Self>) -> JoinHandle<()> {
        let this = self.clone();
        tokio::spawn(async move { this.run_loop().await })
    }

    pub fn stop(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        self.wake.notify_waiters();
    }

    async fn run_loop(self: Arc<Self>) {
        self.recover_interrupted().await;
        loop {
            if self.shutdown.load(Ordering::SeqCst) {
                break;
            }
            if let Err(e) = self.dispatch_pending().await {
                tracing::warn!("dispatch error: {e}");
            }
            tokio::select! {
                _ = self.wake.notified() => {},
                _ = tokio::time::sleep(Duration::from_millis(1000)) => {},
            }
        }
    }

    async fn recover_interrupted(&self) {
        let now = now_iso();
        let _ = sqlx::query("UPDATE task_runs SET status='failed', error='interrupted by server restart', finished_at=? WHERE status='running'")
            .bind(&now)
            .execute(&self.pool)
            .await;
        let _ = sqlx::query("UPDATE task_nodes SET status='failed', error='interrupted by server restart' WHERE status='running'")
            .execute(&self.pool)
            .await;
        let interrupted: Vec<TaskRow> =
            sqlx::query_as("SELECT * FROM tasks WHERE status='running'")
                .fetch_all(&self.pool)
                .await
                .unwrap_or_default();
        for t in &interrupted {
            let _ = sqlx::query("UPDATE tasks SET status='failed', error='interrupted by server restart — retry to run again', finished_at=? WHERE id=?")
                .bind(&now)
                .bind(&t.id)
                .execute(&self.pool)
                .await;
        }
    }

    async fn select_for(
        &self,
        required: &[String],
        exclude: &HashSet<String>,
    ) -> Option<(AgentRow, String)> {
        let agents: Vec<AgentRow> = sqlx::query_as("SELECT * FROM agents")
            .fetch_all(&self.pool)
            .await
            .unwrap_or_default();
        let running = lock(&self.agent_running).clone();
        select_agent(&agents, required, &running, exclude)
    }

    // ---------- dispatch ----------

    async fn dispatch_pending(self: &Arc<Self>) -> Result<(), String> {
        let tasks: Vec<TaskRow> = sqlx::query_as("SELECT * FROM tasks WHERE status='pending' ORDER BY priority DESC, created_at ASC LIMIT 50")
            .fetch_all(&self.pool)
            .await
            .map_err(|e| e.to_string())?;
        // Load agents once per dispatch cycle instead of querying the table
        // for every pending task (routing + capability fallback).
        let agents: Vec<AgentRow> = sqlx::query_as("SELECT * FROM agents")
            .fetch_all(&self.pool)
            .await
            .unwrap_or_default();
        let agents_by_id: HashMap<&str, &AgentRow> =
            agents.iter().map(|a| (a.id.as_str(), a)).collect();
        // One grouped query replaces the per-task COUNT(*) query (N+1).
        let node_counts: HashMap<String, i64> = sqlx::query_as(
            "SELECT task_id, COUNT(*) FROM task_nodes
             WHERE task_id IN (
                 SELECT id FROM tasks WHERE status='pending'
                 ORDER BY priority DESC, created_at ASC LIMIT 50
             )
             GROUP BY task_id",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();

        let mut busy: HashSet<String> = {
            let mut handles = self.task_handles.lock().await;
            let finished: Vec<String> = handles
                .iter()
                .filter(|(_, h)| h.is_finished())
                .map(|(k, _)| k.clone())
                .collect();
            for k in finished {
                handles.remove(&k);
            }
            handles.keys().cloned().collect()
        };

        for mut task in tasks {
            if busy.contains(&task.id) {
                continue;
            }
            let node_count = node_counts.get(&task.id).copied().unwrap_or(0);

            if task.mode == "workflow" || node_count > 0 {
                let _ = sqlx::query("UPDATE tasks SET status='running', started_at=COALESCE(started_at, ?), attempt=attempt+1 WHERE id=?")
                    .bind(now_iso())
                    .bind(&task.id)
                    .execute(&self.pool)
                    .await;
                let this = self.clone();
                let tid = task.id.clone();
                let handle = tokio::spawn(async move { this.run_workflow(tid).await });
                self.task_handles
                    .lock()
                    .await
                    .insert(task.id.clone(), handle);
                busy.insert(task.id.clone());
                continue;
            }

            let required = parse_caps(&task.required_capabilities);
            if task.agent_id.is_none() {
                let running = lock(&self.agent_running).clone();
                match select_agent(&agents, &required, &running, &HashSet::new()) {
                    Some((a, reason)) => {
                        let _ =
                            sqlx::query("UPDATE tasks SET agent_id=?, routing_reason=? WHERE id=?")
                                .bind(&a.id)
                                .bind(&reason)
                                .bind(&task.id)
                                .execute(&self.pool)
                                .await;
                        task.agent_id = Some(a.id.clone());
                        self.emit(EmitEvent {
                            task_id: Some(task.id.clone()),
                            agent_id: Some(a.id.clone()),
                            kind: "task.routed".into(),
                            message: format!("task routed to {}: {reason}", a.name),
                            data: json!({"agent_id": a.id, "agent_name": a.name, "reason": reason}),
                            ..Default::default()
                        })
                        .await;
                    }
                    None => {
                        if crate::routing::has_capable_agent(&agents, &required) {
                            continue; // capable agents exist but are busy — wait for a free slot
                        }
                        self.fail_task_now(
                            &task.id,
                            "no available agent matches the required capabilities",
                        )
                        .await;
                        continue;
                    }
                }
            }

            let agent_id = task.agent_id.clone().unwrap();
            let Some(agent) = agents_by_id.get(agent_id.as_str()).copied() else {
                self.fail_task_now(&task.id, &format!("agent `{agent_id}` is not configured"))
                    .await;
                continue;
            };
            if agent.enabled == 0 {
                self.fail_task_now(&task.id, "assigned agent is disabled")
                    .await;
                continue;
            }
            if agent.health == "unhealthy" {
                self.fail_task_now(&task.id, "assigned agent health is unhealthy")
                    .await;
                continue;
            }

            let limit = agent.concurrency_limit.max(1);
            let acquired = {
                let mut m = lock(&self.agent_running);
                let cur = *m.get(&agent_id).unwrap_or(&0);
                if cur >= limit {
                    false
                } else {
                    *m.entry(agent_id.clone()).or_insert(0) += 1;
                    true
                }
            };
            if !acquired {
                continue;
            }
            let guard = SlotGuard {
                orch: self.clone(),
                agent_id: agent_id.clone(),
            };

            let _ = sqlx::query("UPDATE tasks SET status='running', started_at=COALESCE(started_at, ?), attempt=attempt+1 WHERE id=?")
                .bind(now_iso())
                .bind(&task.id)
                .execute(&self.pool)
                .await;
            self.emit(EmitEvent {
                task_id: Some(task.id.clone()),
                agent_id: Some(agent_id.clone()),
                kind: "task.started".into(),
                message: format!("task started on {}", agent.name),
                ..Default::default()
            })
            .await;

            let this = self.clone();
            let tid = task.id.clone();
            let handle = tokio::spawn(async move { this.run_single(tid, agent_id, guard).await });
            self.task_handles
                .lock()
                .await
                .insert(task.id.clone(), handle);
            busy.insert(task.id.clone());
        }
        Ok(())
    }

    async fn fail_task_now(&self, task_id: &str, err: &str) {
        let _ = sqlx::query("UPDATE tasks SET status='failed', error=?, finished_at=? WHERE id=?")
            .bind(err)
            .bind(now_iso())
            .bind(task_id)
            .execute(&self.pool)
            .await;
        self.emit(EmitEvent {
            task_id: Some(task_id.to_string()),
            kind: "task.failed".into(),
            level: "error".into(),
            message: err.to_string(),
            ..Default::default()
        })
        .await;
    }

    // ---------- single-agent task ----------

    async fn run_single(self: Arc<Self>, task_id: String, agent_id: String, slot: SlotGuard) {
        let _slot = slot;
        let task = match self.get_task(&task_id).await {
            Some(t) => t,
            None => {
                self.finish_task_handle(&task_id).await;
                return;
            }
        };
        let agent = match self.get_agent(&agent_id).await {
            Some(a) => a,
            None => {
                self.fail_task_now(&task_id, "agent disappeared").await;
                self.finish_task_handle(&task_id).await;
                return;
            }
        };

        let res = self
            .execute_attempt(
                &task_id,
                None,
                &agent,
                &task.prompt,
                task.session_id.clone(),
            )
            .await;
        let Some(t) = self.get_task(&task_id).await else {
            self.finish_task_handle(&task_id).await;
            return;
        };

        if t.status != "cancelled" {
            if res.success {
                let _ = sqlx::query(
                    "UPDATE tasks SET status='completed', result=?, error=NULL, session_id=COALESCE(?, session_id), cost_usd=cost_usd+?, tokens=tokens+?, finished_at=? WHERE id=?",
                )
                .bind(&res.output)
                .bind(&res.session_id)
                .bind(res.cost_usd.unwrap_or(0.0))
                .bind(res.tokens.unwrap_or(0))
                .bind(now_iso())
                .bind(&task_id)
                .execute(&self.pool)
                .await;
                self.emit(EmitEvent {
                    task_id: Some(task_id.clone()),
                    agent_id: Some(agent_id.clone()),
                    kind: "task.completed".into(),
                    message: format!("task completed ({} chars)", res.output.chars().count()),
                    data: json!({"result_preview": truncate(&res.output, 300)}),
                    ..Default::default()
                })
                .await;
            } else {
                let err = res.error.clone().unwrap_or_else(|| "unknown error".into());
                let tried = add_tried(&t.tried_agents, &agent_id);
                let mut handled = false;
                if t.mode == "auto" {
                    let required = parse_caps(&t.required_capabilities);
                    let excl: HashSet<String> = parse_tried(&tried).into_iter().collect();
                    if let Some((alt, reason)) = self.select_for(&required, &excl).await {
                        let _ = sqlx::query(
                            "UPDATE tasks SET status='pending', agent_id=?, routing_reason=?, error=?, tried_agents=? WHERE id=?",
                        )
                        .bind(&alt.id)
                        .bind(format!("fallback: {reason}"))
                        .bind(&err)
                        .bind(&tried)
                        .bind(&task_id)
                        .execute(&self.pool)
                        .await;
                        self.emit(EmitEvent {
                            task_id: Some(task_id.clone()),
                            agent_id: Some(alt.id.clone()),
                            kind: "task.fallback".into(),
                            level: "warn".into(),
                            message: format!(
                                "{} failed; handing off to {}: {err}",
                                agent.name, alt.name
                            ),
                            data: json!({"from": agent_id, "to": alt.id, "reason": reason}),
                            ..Default::default()
                        })
                        .await;
                        handled = true;
                    }
                }
                if !handled {
                    if t.attempt <= t.max_retries {
                        let _ = sqlx::query(
                            "UPDATE tasks SET status='pending', error=?, tried_agents=? WHERE id=?",
                        )
                        .bind(&err)
                        .bind(&tried)
                        .bind(&task_id)
                        .execute(&self.pool)
                        .await;
                        self.emit(EmitEvent {
                            task_id: Some(task_id.clone()),
                            agent_id: Some(agent_id.clone()),
                            kind: "task.retrying".into(),
                            level: "warn".into(),
                            message: format!("attempt {} failed ({err}); retrying", t.attempt),
                            ..Default::default()
                        })
                        .await;
                    } else {
                        let _ = sqlx::query("UPDATE tasks SET status='failed', error=?, tried_agents=?, finished_at=? WHERE id=?")
                            .bind(&err)
                            .bind(&tried)
                            .bind(now_iso())
                            .bind(&task_id)
                            .execute(&self.pool)
                            .await;
                        self.emit(EmitEvent {
                            task_id: Some(task_id.clone()),
                            agent_id: Some(agent_id.clone()),
                            kind: "task.failed".into(),
                            level: "error".into(),
                            message: err,
                            ..Default::default()
                        })
                        .await;
                    }
                }
            }
        }
        self.finish_task_handle(&task_id).await;
    }

    async fn finish_task_handle(&self, task_id: &str) {
        self.task_handles.lock().await.remove(task_id);
        self.wake.notify_waiters();
    }

    // ---------- workflow (DAG) ----------

    async fn run_workflow(self: Arc<Self>, task_id: String) {
        self.emit(EmitEvent {
            task_id: Some(task_id.clone()),
            kind: "task.started".into(),
            message: "workflow started".into(),
            ..Default::default()
        })
        .await;
        let (done_tx, mut done_rx) = unbounded_channel::<String>();
        let mut running: HashMap<String, JoinHandle<()>> = HashMap::new();
        let mut final_status = "failed";
        let mut final_error: Option<String> = None;

        loop {
            if self.shutdown.load(Ordering::SeqCst) {
                final_error = Some("server shutting down".into());
                break;
            }
            let Some(task) = self.get_task(&task_id).await else {
                break;
            };
            if task.status == "cancelled" {
                final_status = "cancelled";
                break;
            }
            if task.status == "paused" {
                tokio::select! {
                    _ = done_rx.recv() => {},
                    _ = tokio::time::sleep(Duration::from_millis(200)) => {},
                }
                continue;
            }
            let nodes = self.list_nodes(&task_id).await;
            if nodes.is_empty() {
                final_error = Some("workflow has no nodes".into());
                break;
            }
            if let Some(f) = nodes.iter().find(|n| n.status == "failed") {
                final_error = Some(format!(
                    "node `{}` failed: {}",
                    f.name,
                    f.error.clone().unwrap_or_default()
                ));
                break;
            }
            if nodes.iter().all(|n| n.status == "completed") {
                final_status = "completed";
                break;
            }
            if nodes.iter().any(|n| n.status == "cancelled") {
                final_status = "cancelled";
                break;
            }

            let mut spawned = false;
            for n in &nodes {
                if n.status != "pending" || running.contains_key(&n.id) {
                    continue;
                }
                let deps: Vec<String> = parse_json_or(&n.depends_on, json!([]))
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                let deps_ok = deps.iter().all(|d| {
                    nodes
                        .iter()
                        .any(|x| &x.node_key == d && x.status == "completed")
                });
                if !deps_ok {
                    continue;
                }
                let writes: Vec<String> = parse_json_or(&n.writes, json!([]))
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                let conflict = {
                    let map = lock(&self.wf_writes);
                    map.get(&task_id)
                        .map(|m| m.values().any(|w| writes_conflict(&writes, w)))
                        .unwrap_or(false)
                };
                if conflict {
                    continue;
                }
                lock(&self.wf_writes)
                    .entry(task_id.clone())
                    .or_default()
                    .insert(n.id.clone(), writes);
                let this = self.clone();
                let tid = task_id.clone();
                let nid = n.id.clone();
                let tx = done_tx.clone();
                let handle = tokio::spawn(async move {
                    this.run_node(tid, nid.clone()).await;
                    let _ = tx.send(nid);
                });
                running.insert(n.id.clone(), handle);
                spawned = true;
            }

            if running.is_empty() && !spawned {
                let blocked: Vec<String> = nodes
                    .iter()
                    .filter(|n| n.status == "pending")
                    .map(|n| n.node_key.clone())
                    .collect();
                final_error = Some(format!(
                    "workflow stalled: unresolved dependencies for nodes {blocked:?}"
                ));
                break;
            }

            tokio::select! {
                Some(done_id) = done_rx.recv() => {
                    if let Some(h) = running.remove(&done_id) { drop(h); }
                }
                _ = tokio::time::sleep(Duration::from_millis(250)) => {},
            }
        }

        if final_status != "completed" {
            let actives = self.active_of_task(&task_id);
            for a in actives {
                let _ = a.adapter.cancel().await;
            }
            let handles: Vec<(String, JoinHandle<()>)> = running.drain().collect();
            for (_, h) in handles {
                let _ = tokio::time::timeout(Duration::from_secs(3), h).await;
            }
        } else {
            for (_, h) in running.drain() {
                let _ = h.await;
            }
        }

        if final_status == "completed" {
            let nodes = self.list_nodes(&task_id).await;
            let result = aggregate_workflow(&nodes);
            let _ = sqlx::query("UPDATE tasks SET status='completed', result=?, error=NULL, finished_at=? WHERE id=? AND status != 'cancelled'")
                .bind(&result)
                .bind(now_iso())
                .bind(&task_id)
                .execute(&self.pool)
                .await;
            self.emit(EmitEvent {
                task_id: Some(task_id.clone()),
                kind: "task.completed".into(),
                message: format!("workflow completed ({} nodes)", nodes.len()),
                data: json!({"result_preview": truncate(&result, 300)}),
                ..Default::default()
            })
            .await;
        } else if final_status == "cancelled" {
            let _ = sqlx::query("UPDATE tasks SET status='cancelled', finished_at=COALESCE(finished_at, ?) WHERE id=?")
                .bind(now_iso())
                .bind(&task_id)
                .execute(&self.pool)
                .await;
        } else {
            let err = final_error.unwrap_or_else(|| "workflow failed".into());
            let _ = sqlx::query("UPDATE tasks SET status='failed', error=?, finished_at=? WHERE id=? AND status != 'cancelled'")
                .bind(&err)
                .bind(now_iso())
                .bind(&task_id)
                .execute(&self.pool)
                .await;
            self.emit(EmitEvent {
                task_id: Some(task_id.clone()),
                kind: "task.failed".into(),
                level: "error".into(),
                message: err,
                ..Default::default()
            })
            .await;
        }

        lock(&self.wf_writes).remove(&task_id);
        self.task_handles.lock().await.remove(&task_id);
        self.wake.notify_waiters();
    }

    async fn acquire_slot(self: &Arc<Self>, task_id: &str, agent: &AgentRow) -> Option<SlotGuard> {
        let limit = agent.concurrency_limit.max(1);
        loop {
            if self.shutdown.load(Ordering::SeqCst) {
                return None;
            }
            {
                let mut m = lock(&self.agent_running);
                let cur = *m.get(&agent.id).unwrap_or(&0);
                if cur < limit {
                    *m.entry(agent.id.clone()).or_insert(0) += 1;
                    return Some(SlotGuard {
                        orch: self.clone(),
                        agent_id: agent.id.clone(),
                    });
                }
            }
            if let Some(t) = self.get_task(task_id).await {
                if t.status == "cancelled" {
                    return None;
                }
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }

    async fn fail_node(&self, node: &NodeRow, err: &str) {
        let _ =
            sqlx::query("UPDATE task_nodes SET status='failed', error=?, finished_at=? WHERE id=?")
                .bind(err)
                .bind(now_iso())
                .bind(&node.id)
                .execute(&self.pool)
                .await;
        self.emit(EmitEvent {
            task_id: Some(node.task_id.clone()),
            node_id: Some(node.id.clone()),
            kind: "node.failed".into(),
            level: "error".into(),
            message: format!("node `{}` failed: {err}", node.name),
            ..Default::default()
        })
        .await;
    }

    async fn render_node_prompt(&self, task: &TaskRow, node: &NodeRow) -> String {
        let ws = self.workspace_path(&task.id).to_string_lossy().into_owned();
        let nodes = self.list_nodes(&task.id).await;
        render_prompt_template(
            &node.prompt,
            &task.prompt,
            &task.id,
            &task.context,
            &ws,
            &nodes
                .iter()
                .map(|n| (n.node_key.clone(), n.result.clone()))
                .collect::<Vec<_>>(),
        )
    }

    async fn run_node(self: Arc<Self>, task_id: String, node_id: String) {
        let _writes_guard = WritesGuard {
            orch: self.clone(),
            task_id: task_id.clone(),
            node_id: node_id.clone(),
        };
        let Some(mut node) = self.get_node(&node_id).await else {
            return;
        };
        let Some(task) = self.get_task(&task_id).await else {
            return;
        };

        // resolve agent
        let agent: AgentRow = if let Some(aid) = node.agent_id.clone() {
            match self.get_agent(&aid).await {
                Some(a) if a.enabled == 0 => {
                    self.fail_node(&node, "assigned agent is disabled").await;
                    return;
                }
                Some(a) if a.health == "unhealthy" => {
                    self.fail_node(&node, "assigned agent health is unhealthy")
                        .await;
                    return;
                }
                Some(a) => a,
                None => {
                    self.fail_node(&node, "assigned agent not found").await;
                    return;
                }
            }
        } else {
            let required = parse_caps(&node.required_capabilities);
            let excl: HashSet<String> = parse_tried(&node.tried_agents).into_iter().collect();
            let (a, reason) = loop {
                if self.shutdown.load(Ordering::SeqCst) {
                    return;
                }
                if let Some(t) = self.get_task(&task_id).await {
                    if t.status == "cancelled" {
                        return;
                    }
                }
                if let Some(found) = self.select_for(&required, &excl).await {
                    break found;
                }
                let agents: Vec<AgentRow> = sqlx::query_as("SELECT * FROM agents")
                    .fetch_all(&self.pool)
                    .await
                    .unwrap_or_default();
                if !crate::routing::has_eligible_agent(&agents, &required, &excl) {
                    self.fail_node(&node, "no available agent matches this node's capabilities")
                        .await;
                    return;
                }
                // Capable agents exist but are at capacity: stay pending and
                // retry routing instead of failing the node. `acquire_slot`
                // below serializes execution once an agent has capacity.
                tokio::time::sleep(Duration::from_millis(150)).await;
            };
            let _ = sqlx::query("UPDATE task_nodes SET agent_id=?, routing_reason=? WHERE id=?")
                .bind(&a.id)
                .bind(&reason)
                .bind(&node.id)
                .execute(&self.pool)
                .await;
            self.emit(EmitEvent {
                task_id: Some(task_id.clone()),
                node_id: Some(node_id.clone()),
                agent_id: Some(a.id.clone()),
                kind: "node.routed".into(),
                message: format!("node `{}` routed to {}: {reason}", node.node_key, a.name),
                data: json!({"agent_id": a.id, "reason": reason}),
                ..Default::default()
            })
            .await;
            node.agent_id = Some(a.id.clone());
            node.routing_reason = Some(reason);
            a
        };

        let _slot = match self.acquire_slot(&task_id, &agent).await {
            Some(g) => g,
            None => return,
        };
        if let Some(t) = self.get_task(&task_id).await {
            if t.status == "cancelled" {
                let _ = sqlx::query("UPDATE task_nodes SET status='cancelled' WHERE id=?")
                    .bind(&node_id)
                    .execute(&self.pool)
                    .await;
                return;
            }
        }

        let _ = sqlx::query("UPDATE task_nodes SET status='running', started_at=COALESCE(started_at, ?), attempt=attempt+1, error=NULL WHERE id=?")
            .bind(now_iso())
            .bind(&node_id)
            .execute(&self.pool)
            .await;
        self.emit(EmitEvent {
            task_id: Some(task_id.clone()),
            node_id: Some(node_id.clone()),
            agent_id: Some(agent.id.clone()),
            kind: "node.started".into(),
            message: format!("node `{}` started on {}", node.name, agent.name),
            ..Default::default()
        })
        .await;

        let prompt = self.render_node_prompt(&task, &node).await;
        let res = self
            .execute_attempt(
                &task_id,
                Some(&node),
                &agent,
                &prompt,
                node.session_id.clone(),
            )
            .await;

        if let Some(t) = self.get_task(&task_id).await {
            if t.status == "cancelled" {
                let _ = sqlx::query(
                    "UPDATE task_nodes SET status='cancelled' WHERE id=? AND status='running'",
                )
                .bind(&node_id)
                .execute(&self.pool)
                .await;
                return;
            }
        }

        if res.success {
            let _ = sqlx::query("UPDATE task_nodes SET status='completed', result=?, error=NULL, session_id=COALESCE(?, session_id), finished_at=? WHERE id=?")
                .bind(&res.output)
                .bind(&res.session_id)
                .bind(now_iso())
                .bind(&node_id)
                .execute(&self.pool)
                .await;
            self.emit(EmitEvent {
                task_id: Some(task_id.clone()),
                node_id: Some(node_id.clone()),
                agent_id: Some(agent.id.clone()),
                kind: "node.completed".into(),
                message: format!("node `{}` completed", node.name),
                data: json!({"result_preview": truncate(&res.output, 200)}),
                ..Default::default()
            })
            .await;
            return;
        }

        let err = res
            .error
            .clone()
            .unwrap_or_else(|| "node execution failed".into());
        let fresh = self.get_node(&node_id).await;
        let attempt = fresh
            .as_ref()
            .map(|n| n.attempt)
            .unwrap_or(node.attempt + 1);
        let max_retries = node.max_retries;
        let tried = add_tried(&node.tried_agents, &agent.id);

        if attempt <= max_retries {
            let _ = sqlx::query("UPDATE task_nodes SET status='pending', error=?, tried_agents=?, result=NULL WHERE id=?")
                .bind(&err)
                .bind(&tried)
                .bind(&node_id)
                .execute(&self.pool)
                .await;
            self.emit(EmitEvent {
                task_id: Some(task_id.clone()),
                node_id: Some(node_id.clone()),
                agent_id: Some(agent.id.clone()),
                kind: "node.retrying".into(),
                level: "warn".into(),
                message: format!(
                    "node `{}` attempt {} failed ({err}); retrying",
                    node.name, attempt
                ),
                ..Default::default()
            })
            .await;
        } else {
            let required = parse_caps(&node.required_capabilities);
            let excl: HashSet<String> = parse_tried(&tried).into_iter().collect();
            match self.select_for(&required, &excl).await {
                Some((alt, reason)) => {
                    let _ = sqlx::query(
                        "UPDATE task_nodes SET status='pending', error=?, tried_agents=?, agent_id=?, routing_reason=?, attempt=0 WHERE id=?",
                    )
                    .bind(&err)
                    .bind(&tried)
                    .bind(&alt.id)
                    .bind(format!("fallback: {reason}"))
                    .bind(&node_id)
                    .execute(&self.pool)
                    .await;
                    self.emit(EmitEvent {
                        task_id: Some(task_id.clone()),
                        node_id: Some(node_id.clone()),
                        agent_id: Some(alt.id.clone()),
                        kind: "node.fallback".into(),
                        level: "warn".into(),
                        message: format!(
                            "node `{}`: {} failed; handing off to {}: {err}",
                            node.name, agent.name, alt.name
                        ),
                        ..Default::default()
                    })
                    .await;
                }
                None => {
                    let _ = sqlx::query("UPDATE task_nodes SET status='failed', error=?, tried_agents=?, finished_at=? WHERE id=?")
                        .bind(&err)
                        .bind(&tried)
                        .bind(now_iso())
                        .bind(&node_id)
                        .execute(&self.pool)
                        .await;
                    self.emit(EmitEvent {
                        task_id: Some(task_id.clone()),
                        node_id: Some(node_id.clone()),
                        agent_id: Some(agent.id.clone()),
                        kind: "node.failed".into(),
                        level: "error".into(),
                        message: format!("node `{}` failed: {err}", node.name),
                        ..Default::default()
                    })
                    .await;
                }
            }
        }
    }

    // ---------- one execution attempt ----------

    async fn execute_attempt(
        self: &Arc<Self>,
        task_id: &str,
        node: Option<&NodeRow>,
        agent: &AgentRow,
        prompt: &str,
        session_id: Option<String>,
    ) -> RunResult {
        let config = parse_json(&agent.config);
        let secrets = match &agent.secrets_enc {
            Some(enc) if !enc.is_empty() => match decrypt_json(&self.settings.secret_key, enc) {
                Ok(v) => v,
                Err(e) => return RunResult::fail(format!("failed to decrypt agent secrets: {e}")),
            },
            _ => json!({}),
        };
        let adapter =
            match self
                .registry
                .create(&agent.adapter_type, config.clone(), secrets.clone())
            {
                Ok(a) => a,
                Err(e) => return RunResult::fail(e),
            };

        let workspace = self.workspace_path(task_id);
        let _ = std::fs::create_dir_all(&workspace);
        let run_id = new_id("run");
        let run_dir = self
            .settings
            .data_dir
            .join("runs")
            .join(task_id)
            .join(&run_id);
        let _ = std::fs::create_dir_all(&run_dir);

        let started_at = now_iso();
        let started_instant = Instant::now();
        let started_system = SystemTime::now();
        let task = self.get_task(task_id).await;
        let context = task
            .as_ref()
            .map(|t| parse_json(&t.context))
            .unwrap_or_else(|| json!({}));
        let node_id_str = node.map(|n| n.id.clone());
        let run_key = match &node_id_str {
            Some(nid) => format!("{task_id}:{nid}"),
            None => task_id.to_string(),
        };

        let _ = sqlx::query(
            "INSERT INTO task_runs(id, task_id, node_id, agent_id, adapter_type, status, started_at, duration_ms, artifacts) VALUES(?, ?, ?, ?, ?, 'running', ?, 0, '[]')",
        )
        .bind(&run_id)
        .bind(task_id)
        .bind(&node_id_str)
        .bind(&agent.id)
        .bind(&agent.adapter_type)
        .bind(&started_at)
        .execute(&self.pool)
        .await;

        lock(&self.active).insert(
            run_key.clone(),
            Arc::new(ActiveRun {
                adapter: adapter.clone(),
                node_id: node_id_str.clone(),
                agent_id: agent.id.clone(),
            }),
        );
        let _active_guard = ActiveGuard {
            orch: self.clone(),
            key: run_key,
        };

        let (tx, mut rx) = unbounded_channel::<AdapterEvent>();
        let pump_orch = self.clone();
        let pump_tid = task_id.to_string();
        let pump_nid = node_id_str.clone();
        let pump_aid = agent.id.clone();
        let pump = tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                match ev {
                    AdapterEvent::Log(m) => {
                        pump_orch
                            .emit(EmitEvent {
                                task_id: Some(pump_tid.clone()),
                                node_id: pump_nid.clone(),
                                agent_id: Some(pump_aid.clone()),
                                kind: "log".into(),
                                level: "info".into(),
                                message: m,
                                ..Default::default()
                            })
                            .await;
                    }
                    AdapterEvent::LogErr(m) => {
                        pump_orch
                            .emit(EmitEvent {
                                task_id: Some(pump_tid.clone()),
                                node_id: pump_nid.clone(),
                                agent_id: Some(pump_aid.clone()),
                                kind: "log".into(),
                                level: "warn".into(),
                                message: m,
                                ..Default::default()
                            })
                            .await;
                    }
                    AdapterEvent::Raw(v) => {
                        let summary = summarize_raw(&v);
                        pump_orch
                            .emit(EmitEvent {
                                task_id: Some(pump_tid.clone()),
                                node_id: pump_nid.clone(),
                                agent_id: Some(pump_aid.clone()),
                                kind: "agent_event".into(),
                                level: "info".into(),
                                message: summary,
                                data: v,
                            })
                            .await;
                    }
                    AdapterEvent::Status(m) => {
                        pump_orch
                            .emit(EmitEvent {
                                task_id: Some(pump_tid.clone()),
                                node_id: pump_nid.clone(),
                                agent_id: Some(pump_aid.clone()),
                                kind: "status".into(),
                                level: "info".into(),
                                message: m,
                                ..Default::default()
                            })
                            .await;
                    }
                    AdapterEvent::Artifact(p) => {
                        pump_orch
                            .emit(EmitEvent {
                                task_id: Some(pump_tid.clone()),
                                node_id: pump_nid.clone(),
                                agent_id: Some(pump_aid.clone()),
                                kind: "artifact".into(),
                                level: "info".into(),
                                message: p.clone(),
                                data: json!({"path": p}),
                            })
                            .await;
                    }
                }
            }
        });

        let req = RunRequest {
            task_id: task_id.to_string(),
            node_id: node_id_str.clone(),
            prompt: prompt.to_string(),
            workspace: workspace.to_string_lossy().to_string(),
            run_dir: run_dir.to_string_lossy().to_string(),
            timeout_sec: task
                .as_ref()
                .map(|t| t.timeout_sec.max(1) as u64)
                .unwrap_or(600),
            config,
            secrets,
            context,
            session_id,
        };

        let hard_timeout = Duration::from_secs(req.timeout_sec + 30);
        let res = match tokio::time::timeout(hard_timeout, adapter.submit(req, tx)).await {
            Ok(r) => r,
            Err(_) => {
                let _ = adapter.cancel().await;
                RunResult::fail("hard timeout reached; adapter cancelled")
            }
        };
        let _ = pump.await;

        let duration_ms = started_instant.elapsed().as_millis() as i64;
        let artifacts = collect_artifacts(&workspace, started_system);
        let cancelled = res.error.as_deref() == Some("cancelled");
        let run_status = if res.success {
            "completed"
        } else if cancelled {
            "cancelled"
        } else {
            "failed"
        };
        let _ = sqlx::query(
            "UPDATE task_runs SET status=?, exit_code=?, error=?, result_excerpt=?, cost_usd=?, tokens=?, finished_at=?, duration_ms=?, artifacts=? WHERE id=?",
        )
        .bind(run_status)
        .bind(res.exit_code)
        .bind(&res.error)
        .bind(truncate(res.output.trim(), 500))
        .bind(res.cost_usd.unwrap_or(0.0))
        .bind(res.tokens.unwrap_or(0))
        .bind(now_iso())
        .bind(duration_ms)
        .bind(serde_json::to_string(&artifacts).unwrap_or_else(|_| "[]".into()))
        .bind(&run_id)
        .execute(&self.pool)
        .await;

        let success_inc = if res.success { 1 } else { 0 };
        let failed_inc = if res.success || cancelled { 0 } else { 1 };
        let _ = sqlx::query(
            "UPDATE agents SET total_tasks=total_tasks+1, success_tasks=success_tasks+?, failed_tasks=failed_tasks+?, total_runtime_ms=total_runtime_ms+?, total_cost_usd=total_cost_usd+?, total_tokens=total_tokens+?, updated_at=? WHERE id=?",
        )
        .bind(success_inc)
        .bind(failed_inc)
        .bind(duration_ms)
        .bind(res.cost_usd.unwrap_or(0.0))
        .bind(res.tokens.unwrap_or(0))
        .bind(now_iso())
        .bind(&agent.id)
        .execute(&self.pool)
        .await;

        res
    }

    // ---------- task control ----------

    pub async fn cancel_task(&self, task_id: &str) -> Result<(), String> {
        let Some(task) = self.get_task(task_id).await else {
            return Err("task not found".into());
        };
        if matches!(task.status.as_str(), "completed" | "failed" | "cancelled") {
            return Err(format!("task is already {}", task.status));
        }
        let now = now_iso();
        let _ = sqlx::query("UPDATE tasks SET status='cancelled', finished_at=? WHERE id=?")
            .bind(&now)
            .bind(task_id)
            .execute(&self.pool)
            .await;
        let _ = sqlx::query("UPDATE task_nodes SET status='cancelled', finished_at=COALESCE(finished_at, ?) WHERE task_id=? AND status IN ('pending','running')")
            .bind(&now)
            .bind(task_id)
            .execute(&self.pool)
            .await;
        let actives = self.active_of_task(task_id);
        for a in &actives {
            let _ = a.adapter.cancel().await;
        }
        self.emit(EmitEvent {
            task_id: Some(task_id.to_string()),
            kind: "task.cancelled".into(),
            level: "warn".into(),
            message: "task cancelled by user".into(),
            ..Default::default()
        })
        .await;
        self.wake();
        Ok(())
    }

    pub async fn pause_task(&self, task_id: &str) -> Result<(), String> {
        let Some(task) = self.get_task(task_id).await else {
            return Err("task not found".into());
        };
        match task.status.as_str() {
            "pending" => {
                let _ = sqlx::query("UPDATE tasks SET status='paused' WHERE id=?")
                    .bind(task_id)
                    .execute(&self.pool)
                    .await;
                self.emit(EmitEvent {
                    task_id: Some(task_id.to_string()),
                    kind: "task.paused".into(),
                    message: "task paused (queued)".into(),
                    ..Default::default()
                })
                .await;
                Ok(())
            }
            "running" => {
                let actives = self.active_of_task(task_id);
                let mut ok_any = false;
                let mut last_err: Option<String> = None;
                for a in &actives {
                    match a.adapter.pause().await {
                        Ok(_) => ok_any = true,
                        Err(e) => last_err = Some(e),
                    }
                }
                if !actives.is_empty() && !ok_any {
                    return Err(format!(
                        "pause not supported for this agent: {}",
                        last_err.unwrap_or_default()
                    ));
                }
                let _ = sqlx::query("UPDATE tasks SET status='paused' WHERE id=?")
                    .bind(task_id)
                    .execute(&self.pool)
                    .await;
                self.emit(EmitEvent {
                    task_id: Some(task_id.to_string()),
                    kind: "task.paused".into(),
                    message: "task paused".into(),
                    ..Default::default()
                })
                .await;
                Ok(())
            }
            "paused" => Err("task is already paused".into()),
            other => Err(format!("task is {other}; cannot pause")),
        }
    }

    pub async fn resume_task(&self, task_id: &str) -> Result<(), String> {
        let Some(task) = self.get_task(task_id).await else {
            return Err("task not found".into());
        };
        if task.status != "paused" {
            return Err(format!(
                "task is {}; only paused tasks can be resumed",
                task.status
            ));
        }
        let actives = self.active_of_task(task_id);
        let mut resumed_any = false;
        let mut last_err: Option<String> = None;
        for a in &actives {
            match a.adapter.resume().await {
                Ok(_) => resumed_any = true,
                Err(e) => last_err = Some(e),
            }
        }
        if !actives.is_empty() && !resumed_any {
            return Err(format!(
                "resume not supported for this agent: {}",
                last_err.unwrap_or_default()
            ));
        }
        let has_handle = self.task_handles.lock().await.contains_key(task_id);
        let new_status = if has_handle { "running" } else { "pending" };
        let _ = sqlx::query("UPDATE tasks SET status=? WHERE id=?")
            .bind(new_status)
            .bind(task_id)
            .execute(&self.pool)
            .await;
        self.emit(EmitEvent {
            task_id: Some(task_id.to_string()),
            kind: "task.resumed".into(),
            message: "task resumed".into(),
            ..Default::default()
        })
        .await;
        self.wake();
        Ok(())
    }

    pub async fn retry_task(&self, task_id: &str) -> Result<(), String> {
        let Some(task) = self.get_task(task_id).await else {
            return Err("task not found".into());
        };
        if !matches!(task.status.as_str(), "failed" | "cancelled") {
            return Err(format!(
                "task is {}; only failed/cancelled tasks can be retried",
                task.status
            ));
        }
        let _ = sqlx::query("UPDATE tasks SET status='pending', error=NULL, finished_at=NULL, attempt=0, tried_agents='[]' WHERE id=?")
            .bind(task_id)
            .execute(&self.pool)
            .await;
        let _ = sqlx::query("UPDATE task_nodes SET status='pending', error=NULL, attempt=0, tried_agents='[]', finished_at=NULL, result=NULL WHERE task_id=? AND status IN ('failed','cancelled')")
            .bind(task_id)
            .execute(&self.pool)
            .await;
        self.emit(EmitEvent {
            task_id: Some(task_id.to_string()),
            kind: "task.retried".into(),
            message: "task queued for retry".into(),
            ..Default::default()
        })
        .await;
        self.wake();
        Ok(())
    }

    pub async fn reassign_task(&self, task_id: &str, agent_id: &str) -> Result<(), String> {
        let Some(task) = self.get_task(task_id).await else {
            return Err("task not found".into());
        };
        let node_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM task_nodes WHERE task_id=?")
            .bind(task_id)
            .fetch_one(&self.pool)
            .await
            .unwrap_or(0);
        if task.mode == "workflow" || node_count > 0 {
            return Err(
                "reassign is only for single-agent tasks; edit workflow node agents instead".into(),
            );
        }
        let Some(agent) = self.get_agent(agent_id).await else {
            return Err("target agent not found".into());
        };
        if agent.enabled == 0 {
            return Err("target agent is disabled".into());
        }
        if matches!(task.status.as_str(), "running") {
            return Err("cancel or wait for the running task before reassigning".into());
        }
        let _ = sqlx::query("UPDATE tasks SET agent_id=?, mode='manual', routing_reason=?, status='pending', error=NULL, finished_at=NULL, attempt=0, tried_agents='[]' WHERE id=?")
            .bind(agent_id)
            .bind(format!("manually reassigned to {}", agent.name))
            .bind(task_id)
            .execute(&self.pool)
            .await;
        self.emit(EmitEvent {
            task_id: Some(task_id.to_string()),
            agent_id: Some(agent_id.to_string()),
            kind: "task.reassigned".into(),
            message: format!("task reassigned to {}", agent.name),
            ..Default::default()
        })
        .await;
        self.wake();
        Ok(())
    }

    pub async fn decide_approval(
        &self,
        approval_id: &str,
        approve: bool,
        actor: &str,
        note: Option<String>,
    ) -> Result<Value, String> {
        let row: Option<crate::models::ApprovalRow> =
            sqlx::query_as("SELECT * FROM approvals WHERE id=?")
                .bind(approval_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(|e| e.to_string())?;
        let Some(appr) = row else {
            return Err("approval not found".into());
        };
        if appr.status != "pending" {
            return Err(format!("approval already {}", appr.status));
        }
        let now = now_iso();
        let new_status = if approve { "approved" } else { "rejected" };
        let _ = sqlx::query(
            "UPDATE approvals SET status=?, decided_at=?, decided_by=?, note=? WHERE id=?",
        )
        .bind(new_status)
        .bind(&now)
        .bind(actor)
        .bind(&note)
        .bind(approval_id)
        .execute(&self.pool)
        .await;
        if approve {
            let _ = sqlx::query(
                "UPDATE tasks SET status='pending' WHERE id=? AND status='waiting_approval'",
            )
            .bind(&appr.task_id)
            .execute(&self.pool)
            .await;
            self.emit(EmitEvent {
                task_id: Some(appr.task_id.clone()),
                kind: "task.approved".into(),
                message: format!("task approved by {actor}"),
                ..Default::default()
            })
            .await;
            self.wake();
        } else {
            let _ = sqlx::query("UPDATE tasks SET status='cancelled', finished_at=? WHERE id=? AND status='waiting_approval'")
                .bind(&now)
                .bind(&appr.task_id)
                .execute(&self.pool)
                .await;
            self.emit(EmitEvent {
                task_id: Some(appr.task_id.clone()),
                kind: "task.rejected".into(),
                level: "warn".into(),
                message: format!("task rejected by {actor}"),
                ..Default::default()
            })
            .await;
        }
        Ok(json!({"id": approval_id, "status": new_status, "task_id": appr.task_id}))
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn collect_artifacts_does_not_follow_symlinks() {
        let base = std::env::temp_dir().join(format!("orbicrew-artifacts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("workspace");
        let outside = base.join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(outside.join("nested")).unwrap();
        std::fs::write(root.join("inside.txt"), "ok").unwrap();
        std::fs::write(outside.join("secret.txt"), "secret").unwrap();
        std::fs::write(outside.join("nested/secret2.txt"), "secret").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, root.join("link-dir")).unwrap();
            std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("link-file")).unwrap();
        }
        let out = collect_artifacts(&root, SystemTime::UNIX_EPOCH);
        assert_eq!(out, vec!["inside.txt".to_string()], "{out:?}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn render_prompt_template_does_not_reexpand_substituted_values() {
        let nodes = vec![
            ("dev".to_string(), Some("result mentions {{context}} and {{prompt}}".to_string())),
            ("review".to_string(), None),
        ];
        let prompt = "user text with {{context}}, {{workspace}}, {{nodes.dev.result}} and {{prompt}}";
        let rendered = render_prompt_template(
            "P={{prompt}} T={{task_id}} C={{context}} W={{workspace}} D={{nodes.dev.result}} R={{nodes.review.result}} U={{unknown}}",
            prompt,
            "task_1",
            "{\"k\":\"v\"}",
            "/tmp/ws",
            &nodes,
        );
        assert_eq!(
            rendered,
            format!(
                "P={prompt} T=task_1 C={{\"k\":\"v\"}} W=/tmp/ws D=result mentions {{{{context}}}} and {{{{prompt}}}} R= U={{{{unknown}}}}"
            )
        );
        // The user's prompt must remain byte-for-byte intact even though it
        // contains tokens that look like template placeholders.
        assert!(rendered.contains(prompt));
    }
}

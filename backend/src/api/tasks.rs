//! Tasks API: creation, planning, listing, detail, events, control actions.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

use super::{ApiError, ApiResult};
use crate::api::auth::AuthCtx;
use crate::crypto::{new_id, now_iso};
use crate::db::{audit, get_setting};
use crate::models::{parse_json, AgentRow, ApprovalRow, EventRow, NodeRow, RunRow, TaskRow};
use crate::planner::{plan_task, validate_plan_nodes, PlanNode};
use crate::routing::{infer_capabilities, normalize_caps, parse_caps};
use crate::state::AppState;

fn default_mode() -> String {
    "auto".into()
}

#[derive(Debug, Clone, Deserialize)]
pub struct NodeIn {
    pub node_key: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub required_capabilities: Vec<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub writes: Vec<String>,
    #[serde(default)]
    pub max_retries: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct TaskCreate {
    #[serde(default)]
    pub title: Option<String>,
    pub prompt: String,
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub required_capabilities: Vec<String>,
    #[serde(default)]
    pub priority: Option<i64>,
    #[serde(default)]
    pub timeout_sec: Option<i64>,
    #[serde(default)]
    pub max_retries: Option<i64>,
    #[serde(default)]
    pub requires_approval: bool,
    #[serde(default)]
    pub context: Value,
    #[serde(default)]
    pub nodes: Option<Vec<NodeIn>>,
}

pub fn task_to_json(t: &TaskRow, agent_name: Option<&str>) -> Value {
    json!({
        "id": t.id,
        "title": t.title,
        "prompt": t.prompt,
        "mode": t.mode,
        "status": t.status,
        "priority": t.priority,
        "required_capabilities": parse_caps(&t.required_capabilities),
        "agent_id": t.agent_id,
        "agent_name": agent_name,
        "max_retries": t.max_retries,
        "timeout_sec": t.timeout_sec,
        "attempt": t.attempt,
        "requires_approval": t.requires_approval != 0,
        "routing_reason": t.routing_reason,
        "result": t.result,
        "error": t.error,
        "session_id": t.session_id,
        "context": parse_json(&t.context),
        "cost_usd": t.cost_usd,
        "tokens": t.tokens,
        "tried_agents": crate::scheduler::parse_tried(&t.tried_agents),
        "created_at": t.created_at,
        "started_at": t.started_at,
        "finished_at": t.finished_at,
    })
}

pub fn node_to_json(n: &NodeRow, agent_name: Option<&str>) -> Value {
    json!({
        "id": n.id,
        "task_id": n.task_id,
        "node_key": n.node_key,
        "name": n.name,
        "prompt": n.prompt,
        "agent_id": n.agent_id,
        "agent_name": agent_name,
        "required_capabilities": parse_caps(&n.required_capabilities),
        "depends_on": parse_json(&n.depends_on),
        "writes": parse_json(&n.writes),
        "status": n.status,
        "result": n.result,
        "error": n.error,
        "attempt": n.attempt,
        "max_retries": n.max_retries,
        "order_index": n.order_index,
        "session_id": n.session_id,
        "routing_reason": n.routing_reason,
        "tried_agents": crate::scheduler::parse_tried(&n.tried_agents),
        "started_at": n.started_at,
        "finished_at": n.finished_at,
    })
}

pub fn run_to_json(r: &RunRow) -> Value {
    json!({
        "id": r.id,
        "task_id": r.task_id,
        "node_id": r.node_id,
        "agent_id": r.agent_id,
        "adapter_type": r.adapter_type,
        "status": r.status,
        "exit_code": r.exit_code,
        "error": r.error,
        "result_excerpt": r.result_excerpt,
        "cost_usd": r.cost_usd,
        "tokens": r.tokens,
        "started_at": r.started_at,
        "finished_at": r.finished_at,
        "duration_ms": r.duration_ms,
        "artifacts": parse_json(&r.artifacts),
    })
}

pub fn event_to_json(e: &EventRow) -> Value {
    json!({
        "id": e.id,
        "ts": e.ts,
        "task_id": e.task_id,
        "node_id": e.node_id,
        "agent_id": e.agent_id,
        "kind": e.kind,
        "level": e.level,
        "message": e.message,
        "data": parse_json(&e.data),
    })
}

async fn agent_names(state: &AppState) -> HashMap<String, String> {
    let agents: Vec<AgentRow> = sqlx::query_as("SELECT * FROM agents")
        .fetch_all(&state.pool)
        .await
        .unwrap_or_default();
    agents.into_iter().map(|a| (a.id, a.name)).collect()
}

async fn all_agents(state: &AppState) -> Vec<AgentRow> {
    sqlx::query_as("SELECT * FROM agents ORDER BY priority DESC, created_at ASC")
        .fetch_all(&state.pool)
        .await
        .unwrap_or_default()
}

fn validate_plan_agents(nodes: &[PlanNode], agents: &[AgentRow]) -> Result<(), String> {
    for n in nodes {
        if let Some(aid) = &n.agent_id {
            match agents.iter().find(|a| &a.id == aid) {
                Some(a) if a.enabled == 1 => {}
                Some(_) => {
                    return Err(format!(
                        "node `{}` references disabled agent `{aid}`",
                        n.node_key
                    ))
                }
                None => {
                    return Err(format!(
                        "node `{}` references unknown agent `{aid}`",
                        n.node_key
                    ))
                }
            }
        }
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct PlanReq {
    pub prompt: String,
}

pub async fn preview_plan(
    State(state): State<Arc<AppState>>,
    Json(req): Json<PlanReq>,
) -> ApiResult<Json<Value>> {
    if req.prompt.trim().is_empty() {
        return Err(ApiError::bad_request("prompt is required"));
    }
    let agents = all_agents(&state).await;
    let plan = plan_task(&state.http, &state.settings, &req.prompt, &agents).await;
    Ok(Json(json!(plan)))
}

pub async fn create_task(
    State(state): State<Arc<AppState>>,
    Json(req): Json<TaskCreate>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let prompt = req.prompt.trim().to_string();
    if prompt.is_empty() {
        return Err(ApiError::bad_request("prompt is required"));
    }
    let mode_in = req.mode.trim().to_lowercase();
    if !["manual", "auto", "workflow", "auto_plan"].contains(&mode_in.as_str()) {
        return Err(ApiError::bad_request(
            "mode must be manual, auto, workflow or auto_plan",
        ));
    }
    let agents = all_agents(&state).await;
    let default_timeout = get_setting(&state.pool, "default_timeout_sec")
        .await
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(state.settings.default_timeout_sec);
    let default_retries = get_setting(&state.pool, "default_max_retries")
        .await
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(state.settings.default_max_retries);
    let timeout_sec = req.timeout_sec.unwrap_or(default_timeout).clamp(5, 7200);
    let max_retries = req.max_retries.unwrap_or(default_retries).clamp(0, 10);
    let priority = req.priority.unwrap_or(0);
    let context = if req.context.is_null() {
        json!({})
    } else {
        req.context.clone()
    };
    let title = match &req.title {
        Some(t) if !t.trim().is_empty() => t.trim().chars().take(120).collect::<String>(),
        _ => {
            let first_line = prompt.lines().next().unwrap_or("").trim();
            crate::scheduler::truncate(first_line, 40)
        }
    };

    // Decide final mode and nodes
    let explicit_nodes = req.nodes.clone().filter(|v| !v.is_empty());
    let (final_mode, mut nodes, agent_id, required_caps): (
        String,
        Vec<PlanNode>,
        Option<String>,
        Vec<String>,
    ) = if mode_in == "auto_plan" || (mode_in == "workflow" && explicit_nodes.is_some()) {
        let plan_nodes: Vec<PlanNode> = if mode_in == "auto_plan" {
            plan_task(&state.http, &state.settings, &prompt, &agents)
                .await
                .nodes
        } else {
            explicit_nodes
                .unwrap()
                .into_iter()
                .map(|n| PlanNode {
                    node_key: n.node_key.trim().to_string(),
                    name: n.name.unwrap_or_default(),
                    prompt: n.prompt.unwrap_or_else(|| "{{prompt}}".into()),
                    agent_id: n.agent_id.filter(|s| !s.is_empty()),
                    required_capabilities: normalize_caps(&n.required_capabilities),
                    depends_on: n.depends_on,
                    writes: n.writes,
                    max_retries: n.max_retries,
                })
                .collect()
        };
        let nodes = validate_plan_nodes(plan_nodes).map_err(ApiError::bad_request)?;
        validate_plan_agents(&nodes, &agents).map_err(ApiError::bad_request)?;
        ("workflow".to_string(), nodes, None, vec![])
    } else if mode_in == "workflow" {
        // workflow without explicit nodes -> auto plan
        let nodes = validate_plan_nodes(
            plan_task(&state.http, &state.settings, &prompt, &agents)
                .await
                .nodes,
        )
        .map_err(ApiError::bad_request)?;
        validate_plan_agents(&nodes, &agents).map_err(ApiError::bad_request)?;
        ("workflow".to_string(), nodes, None, vec![])
    } else if mode_in == "manual" {
        let aid = req
            .agent_id
            .clone()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ApiError::bad_request("manual mode requires agent_id"))?;
        let Some(agent) = agents.iter().find(|a| a.id == aid) else {
            return Err(ApiError::bad_request("agent_id not found"));
        };
        if agent.enabled == 0 {
            return Err(ApiError::bad_request("selected agent is disabled"));
        }
        (
            "manual".to_string(),
            vec![],
            Some(aid),
            normalize_caps(&req.required_capabilities),
        )
    } else {
        let mut caps = normalize_caps(&req.required_capabilities);
        if caps.is_empty() {
            caps = infer_capabilities(&prompt);
        }
        ("auto".to_string(), vec![], None, caps)
    };

    let task_id = new_id("task");
    let now = now_iso();
    let status = if req.requires_approval {
        "waiting_approval"
    } else {
        "pending"
    };
    // Task, its nodes and optional approval are inserted atomically: a failure
    // halfway must not leave an empty or partially populated task behind.
    let mut tx = state.pool.begin().await.map_err(super::db_err)?;
    sqlx::query(
        "INSERT INTO tasks(id, title, prompt, mode, status, priority, required_capabilities, agent_id, max_retries, timeout_sec, attempt, requires_approval, context, created_at) VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?, ?)",
    )
    .bind(&task_id)
    .bind(&title)
    .bind(&prompt)
    .bind(&final_mode)
    .bind(status)
    .bind(priority)
    .bind(serde_json::to_string(&required_caps).unwrap_or_else(|_| "[]".into()))
    .bind(&agent_id)
    .bind(max_retries)
    .bind(timeout_sec)
    .bind(if req.requires_approval { 1 } else { 0 })
    .bind(context.to_string())
    .bind(&now)
    .execute(&mut *tx)
    .await
    .map_err(super::db_err)?;

    for (i, n) in nodes.drain(..).enumerate() {
        let nid = new_id("node");
        let node_retries = n.max_retries.unwrap_or(max_retries).clamp(0, 10);
        sqlx::query(
            "INSERT INTO task_nodes(id, task_id, node_key, name, prompt, agent_id, required_capabilities, depends_on, writes, status, attempt, max_retries, order_index, tried_agents) VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', 0, ?, ?, '[]')",
        )
        .bind(&nid)
        .bind(&task_id)
        .bind(&n.node_key)
        .bind(&n.name)
        .bind(&n.prompt)
        .bind(&n.agent_id)
        .bind(serde_json::to_string(&n.required_capabilities).unwrap_or_else(|_| "[]".into()))
        .bind(serde_json::to_string(&n.depends_on).unwrap_or_else(|_| "[]".into()))
        .bind(serde_json::to_string(&n.writes).unwrap_or_else(|_| "[]".into()))
        .bind(node_retries)
        .bind(i as i64)
        .execute(&mut *tx)
        .await
        .map_err(super::db_err)?;
    }

    if req.requires_approval {
        let appr_id = new_id("appr");
        sqlx::query("INSERT INTO approvals(id, task_id, kind, title, description, payload, status, created_at) VALUES(?, ?, 'task_creation', ?, ?, ?, 'pending', ?)")
            .bind(&appr_id)
            .bind(&task_id)
            .bind(format!("Approve task: {title}"))
            .bind(format!("mode={final_mode}, priority={priority}"))
            .bind(json!({"mode": final_mode, "prompt_preview": crate::scheduler::truncate(&prompt, 200)}).to_string())
            .bind(&now)
            .execute(&mut *tx)
            .await
            .map_err(super::db_err)?;
    }
    tx.commit().await.map_err(super::db_err)?;

    audit(
        &state.pool,
        "api",
        "task.create",
        "task",
        &task_id,
        json!({"mode": final_mode, "title": title}),
    )
    .await;
    state
        .orchestrator
        .emit(crate::scheduler::EmitEvent {
            task_id: Some(task_id.clone()),
            kind: "task.created".into(),
            message: format!("task created ({final_mode}): {title}"),
            data: json!({"mode": final_mode}),
            ..Default::default()
        })
        .await;
    if !req.requires_approval {
        state.orchestrator.wake();
    }

    let detail = build_detail(&state, &task_id).await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

#[derive(Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub q: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
}

pub async fn list_tasks(
    State(state): State<Arc<AppState>>,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let offset = q.offset.unwrap_or(0).max(0);
    let status = q.status.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let mode = q.mode.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let search = q.q.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let agent_id = q
        .agent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    // Filter, count and paginate in SQL. The old implementation fetched only
    // the newest 1000 rows and filtered in memory, so older matches vanished
    // and `total` was capped at 1000.
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM tasks
         WHERE (?1 IS NULL OR status = ?1)
           AND (?2 IS NULL OR mode = ?2)
           AND (?3 IS NULL OR instr(lower(title), lower(?3)) > 0
                           OR instr(lower(prompt), lower(?3)) > 0)
           AND (?4 IS NULL OR agent_id = ?4)",
    )
    .bind(status)
    .bind(mode)
    .bind(search)
    .bind(agent_id)
    .fetch_one(&state.pool)
    .await
    .map_err(super::db_err)?;
    let rows = sqlx::query_as::<_, TaskRow>(
        "SELECT * FROM tasks
         WHERE (?1 IS NULL OR status = ?1)
           AND (?2 IS NULL OR mode = ?2)
           AND (?3 IS NULL OR instr(lower(title), lower(?3)) > 0
                           OR instr(lower(prompt), lower(?3)) > 0)
           AND (?4 IS NULL OR agent_id = ?4)
         ORDER BY priority DESC, created_at DESC, rowid DESC
         LIMIT ?5 OFFSET ?6",
    )
    .bind(status)
    .bind(mode)
    .bind(search)
    .bind(agent_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&state.pool)
    .await
    .map_err(super::db_err)?;
    let names = agent_names(&state).await;
    let list: Vec<Value> = rows
        .iter()
        .map(|t| {
            task_to_json(
                t,
                t.agent_id
                    .as_ref()
                    .and_then(|id| names.get(id))
                    .map(|s| s.as_str()),
            )
        })
        .collect();
    Ok(Json(
        json!({"tasks": list, "total": total, "limit": limit, "offset": offset}),
    ))
}

async fn build_detail(state: &AppState, task_id: &str) -> ApiResult<Value> {
    let task = sqlx::query_as::<_, TaskRow>("SELECT * FROM tasks WHERE id = ?")
        .bind(task_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(super::db_err)?
        .ok_or_else(|| ApiError::not_found("task not found"))?;
    let names = agent_names(state).await;
    let nodes = sqlx::query_as::<_, NodeRow>(
        "SELECT * FROM task_nodes WHERE task_id = ? ORDER BY order_index ASC",
    )
    .bind(task_id)
    .fetch_all(&state.pool)
    .await
    .map_err(super::db_err)?;
    let runs = sqlx::query_as::<_, RunRow>(
        "SELECT * FROM task_runs WHERE task_id = ? ORDER BY started_at ASC",
    )
    .bind(task_id)
    .fetch_all(&state.pool)
    .await
    .map_err(super::db_err)?;
    let approvals = sqlx::query_as::<_, ApprovalRow>(
        "SELECT * FROM approvals WHERE task_id = ? ORDER BY created_at DESC",
    )
    .bind(task_id)
    .fetch_all(&state.pool)
    .await
    .map_err(super::db_err)?;
    let mut artifacts: Vec<String> = Vec::new();
    for r in &runs {
        if let Value::Array(arr) = parse_json(&r.artifacts) {
            for a in arr {
                if let Some(s) = a.as_str() {
                    if !artifacts.contains(&s.to_string()) {
                        artifacts.push(s.to_string());
                    }
                }
            }
        }
    }
    let nodes_json: Vec<Value> = nodes
        .iter()
        .map(|n| {
            node_to_json(
                n,
                n.agent_id
                    .as_ref()
                    .and_then(|id| names.get(id))
                    .map(|s| s.as_str()),
            )
        })
        .collect();
    let runs_json: Vec<Value> = runs.iter().map(run_to_json).collect();
    let approvals_json: Vec<Value> = approvals
        .iter()
        .map(|a| {
            json!({
                "id": a.id, "task_id": a.task_id, "kind": a.kind, "title": a.title, "description": a.description,
                "payload": parse_json(&a.payload), "status": a.status, "created_at": a.created_at,
                "decided_at": a.decided_at, "decided_by": a.decided_by, "note": a.note,
            })
        })
        .collect();
    let mut v = task_to_json(
        &task,
        task.agent_id
            .as_ref()
            .and_then(|id| names.get(id))
            .map(|s| s.as_str()),
    );
    if let Value::Object(ref mut m) = v {
        m.insert("nodes".into(), json!(nodes_json));
        m.insert("runs".into(), json!(runs_json));
        m.insert("approvals".into(), json!(approvals_json));
        m.insert("artifacts".into(), json!(artifacts));
        m.insert(
            "workspace".into(),
            json!(state.orchestrator.workspace_path(task_id).to_string_lossy()),
        );
        m.insert(
            "active".into(),
            json!(state.orchestrator.active_of_task(task_id).len()),
        );
    }
    Ok(json!({"task": v}))
}

pub async fn get_task(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(build_detail(&state, &id).await?))
}

#[derive(Deserialize)]
pub struct EventsQuery {
    #[serde(default)]
    pub after_id: Option<i64>,
    #[serde(default)]
    pub limit: Option<i64>,
}

pub async fn get_events(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(q): Query<EventsQuery>,
) -> ApiResult<Json<Value>> {
    let exists: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tasks WHERE id = ?")
        .bind(&id)
        .fetch_one(&state.pool)
        .await
        .map_err(super::db_err)?;
    if exists == 0 {
        return Err(ApiError::not_found("task not found"));
    }
    let after = q.after_id.unwrap_or(0);
    let limit = q.limit.unwrap_or(500).clamp(1, 2000);
    let rows = sqlx::query_as::<_, EventRow>(
        "SELECT * FROM task_events WHERE task_id = ? AND id > ? ORDER BY id ASC LIMIT ?",
    )
    .bind(&id)
    .bind(after)
    .bind(limit)
    .fetch_all(&state.pool)
    .await
    .map_err(super::db_err)?;
    let list: Vec<Value> = rows.iter().map(event_to_json).collect();
    Ok(Json(json!({"events": list, "after_id": after})))
}

pub async fn delete_task(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let Some(task) = state.orchestrator.get_task(&id).await else {
        return Err(ApiError::not_found("task not found"));
    };
    if matches!(
        task.status.as_str(),
        "running" | "pending" | "paused" | "waiting_approval"
    ) {
        return Err(ApiError::conflict(format!(
            "task is {}; cancel it before deleting",
            task.status
        )));
    }
    // Delete all child rows and the task in one transaction so a failure
    // halfway cannot leave a task without events/runs/nodes (or orphan rows).
    let mut tx = state.pool.begin().await.map_err(super::db_err)?;
    for sql in [
        "DELETE FROM task_events WHERE task_id = ?",
        "DELETE FROM task_runs WHERE task_id = ?",
        "DELETE FROM task_nodes WHERE task_id = ?",
        "DELETE FROM approvals WHERE task_id = ?",
        "DELETE FROM tasks WHERE id = ?",
    ] {
        sqlx::query(sql)
            .bind(&id)
            .execute(&mut *tx)
            .await
            .map_err(super::db_err)?;
    }
    tx.commit().await.map_err(super::db_err)?;
    Ok(Json(json!({"deleted": id})))
}

// ---------- control actions ----------

pub async fn cancel_task(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    state
        .orchestrator
        .cancel_task(&id)
        .await
        .map_err(ApiError::bad_request)?;
    Ok(Json(json!({"ok": true, "task_id": id, "action": "cancel"})))
}

pub async fn pause_task(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    state
        .orchestrator
        .pause_task(&id)
        .await
        .map_err(ApiError::bad_request)?;
    Ok(Json(json!({"ok": true, "task_id": id, "action": "pause"})))
}

pub async fn resume_task(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    state
        .orchestrator
        .resume_task(&id)
        .await
        .map_err(ApiError::bad_request)?;
    Ok(Json(json!({"ok": true, "task_id": id, "action": "resume"})))
}

pub async fn retry_task(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    state
        .orchestrator
        .retry_task(&id)
        .await
        .map_err(ApiError::bad_request)?;
    Ok(Json(json!({"ok": true, "task_id": id, "action": "retry"})))
}

#[derive(Deserialize)]
pub struct ReassignReq {
    pub agent_id: String,
}

pub async fn reassign_task(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<ReassignReq>,
) -> ApiResult<Json<Value>> {
    state
        .orchestrator
        .reassign_task(&id, &req.agent_id)
        .await
        .map_err(ApiError::bad_request)?;
    Ok(Json(
        json!({"ok": true, "task_id": id, "action": "reassign", "agent_id": req.agent_id}),
    ))
}

#[derive(Deserialize)]
pub struct DecideReq {
    #[serde(default)]
    pub note: Option<String>,
}

pub async fn approve_task(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    ext: axum::http::Extensions,
    req: Option<Json<DecideReq>>,
) -> ApiResult<Json<Value>> {
    let actor = ext
        .get::<AuthCtx>()
        .map(|c| c.username.clone())
        .unwrap_or_else(|| "api".into());
    let note = req.and_then(|j| j.0.note);
    decide_task(&state, &id, true, &actor, note).await
}

pub async fn reject_task(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    ext: axum::http::Extensions,
    req: Option<Json<DecideReq>>,
) -> ApiResult<Json<Value>> {
    let actor = ext
        .get::<AuthCtx>()
        .map(|c| c.username.clone())
        .unwrap_or_else(|| "api".into());
    let note = req.and_then(|j| j.0.note);
    decide_task(&state, &id, false, &actor, note).await
}

async fn decide_task(
    state: &AppState,
    task_id: &str,
    approve: bool,
    actor: &str,
    note: Option<String>,
) -> ApiResult<Json<Value>> {
    let approval = sqlx::query_as::<_, ApprovalRow>("SELECT * FROM approvals WHERE task_id = ? AND status = 'pending' ORDER BY created_at DESC LIMIT 1")
        .bind(task_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(super::db_err)?
        .ok_or_else(|| ApiError::not_found("no pending approval for this task"))?;
    let v = state
        .orchestrator
        .decide_approval(&approval.id, approve, actor, note)
        .await
        .map_err(ApiError::bad_request)?;
    audit(
        &state.pool,
        actor,
        if approve {
            "task.approve"
        } else {
            "task.reject"
        },
        "task",
        task_id,
        v.clone(),
    )
    .await;
    Ok(Json(v))
}

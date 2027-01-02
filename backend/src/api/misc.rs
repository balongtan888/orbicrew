//! Dashboard, monitoring, settings, approvals, audit and health endpoints.

use axum::extract::{Path, Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

use super::agents::agent_to_json;
use super::tasks::{event_to_json, task_to_json};
use super::{ApiError, ApiResult};
use crate::api::auth::AuthCtx;
use crate::db::{audit, set_setting};
use crate::models::{parse_json, AgentRow, ApprovalRow, EventRow, TaskRow};
use crate::state::AppState;

pub async fn health(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({
        "status": "ok",
        "service": "orbicrew",
        "version": state.settings.version,
        "uptime_sec": state.started.elapsed().as_secs(),
    }))
}

fn read_meminfo() -> (Option<u64>, Option<u64>) {
    let Ok(text) = std::fs::read_to_string("/proc/meminfo") else {
        return (None, None);
    };
    let mut total = None;
    let mut avail = None;
    for line in text.lines() {
        let mut it = line.split_whitespace();
        match it.next() {
            Some("MemTotal:") => total = it.next().and_then(|v| v.parse::<u64>().ok()),
            Some("MemAvailable:") => avail = it.next().and_then(|v| v.parse::<u64>().ok()),
            _ => {}
        }
    }
    (total, avail)
}

pub fn system_resources() -> Value {
    let loadavg: Vec<f64> = std::fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|s| {
            let parts: Vec<f64> = s
                .split_whitespace()
                .take(3)
                .filter_map(|x| x.parse().ok())
                .collect();
            if parts.len() == 3 {
                Some(parts)
            } else {
                None
            }
        })
        .unwrap_or_default();
    let (total_kb, avail_kb) = read_meminfo();
    json!({
        "platform": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "cpu_count": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        "loadavg": loadavg,
        "memory_total_mb": total_kb.map(|k| k / 1024),
        "memory_available_mb": avail_kb.map(|k| k / 1024),
        "memory_used_percent": match (total_kb, avail_kb) {
            (Some(t), Some(a)) if t > 0 => Some(((t.saturating_sub(a)) as f64 / t as f64 * 1000.0).round() / 10.0),
            _ => None,
        },
    })
}

async fn agents_json(state: &AppState) -> Vec<Value> {
    let agents = sqlx::query_as::<_, AgentRow>(
        "SELECT * FROM agents ORDER BY priority DESC, created_at ASC",
    )
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();
    let running = state.orchestrator.running_counts();
    agents
        .iter()
        .map(|a| agent_to_json(a, *running.get(&a.id).unwrap_or(&0)))
        .collect()
}

pub async fn dashboard(State(state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    let tasks =
        sqlx::query_as::<_, TaskRow>("SELECT * FROM tasks ORDER BY created_at DESC LIMIT 1000")
            .fetch_all(&state.pool)
            .await
            .map_err(super::db_err)?;
    let agents: Vec<AgentRow> = sqlx::query_as("SELECT * FROM agents")
        .fetch_all(&state.pool)
        .await
        .unwrap_or_default();
    let names: HashMap<String, String> = agents
        .iter()
        .map(|a| (a.id.clone(), a.name.clone()))
        .collect();

    let mut counts: HashMap<String, i64> = HashMap::new();
    let mut total_cost = 0.0f64;
    let mut total_tokens = 0i64;
    for t in &tasks {
        *counts.entry(t.status.clone()).or_insert(0) += 1;
        total_cost += t.cost_usd;
        total_tokens += t.tokens;
    }
    let today = crate::crypto::now_iso()
        .chars()
        .take(10)
        .collect::<String>();
    let tasks_today = tasks
        .iter()
        .filter(|t| t.created_at.starts_with(&today))
        .count();
    let running_counts = state.orchestrator.running_counts();
    let busy_agents = agents
        .iter()
        .filter(|a| *running_counts.get(&a.id).unwrap_or(&0) > 0)
        .count();
    let healthy_agents = agents
        .iter()
        .filter(|a| a.enabled == 1 && a.health == "healthy")
        .count();
    let enabled_agents = agents.iter().filter(|a| a.enabled == 1).count();

    let recent: Vec<Value> = tasks
        .iter()
        .take(8)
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

    let events =
        sqlx::query_as::<_, EventRow>("SELECT * FROM task_events ORDER BY id DESC LIMIT 15")
            .fetch_all(&state.pool)
            .await
            .unwrap_or_default();
    let recent_events: Vec<Value> = events.iter().rev().map(event_to_json).collect();

    let pending_approvals: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM approvals WHERE status='pending'")
            .fetch_one(&state.pool)
            .await
            .unwrap_or(0);

    Ok(Json(json!({
        "version": state.settings.version,
        "uptime_sec": state.started.elapsed().as_secs(),
        "counts": {
            "total": tasks.len(),
            "pending": counts.get("pending").copied().unwrap_or(0),
            "running": counts.get("running").copied().unwrap_or(0),
            "paused": counts.get("paused").copied().unwrap_or(0),
            "waiting_approval": counts.get("waiting_approval").copied().unwrap_or(0),
            "completed": counts.get("completed").copied().unwrap_or(0),
            "failed": counts.get("failed").copied().unwrap_or(0),
            "cancelled": counts.get("cancelled").copied().unwrap_or(0),
            "tasks_today": tasks_today,
        },
        "agents": {
            "total": agents.len(),
            "enabled": enabled_agents,
            "healthy": healthy_agents,
            "busy": busy_agents,
        },
        "usage": {"cost_usd": total_cost, "tokens": total_tokens},
        "pending_approvals": pending_approvals,
        "recent_tasks": recent,
        "recent_events": recent_events,
        "system": system_resources(),
        "planner_configured": state.settings.planner_configured(),
    })))
}

pub async fn monitor(State(state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    let agents = agents_json(&state).await;
    let active_tasks = sqlx::query_as::<_, TaskRow>(
        "SELECT * FROM tasks WHERE status IN ('running','paused','pending','waiting_approval') ORDER BY priority DESC, created_at ASC LIMIT 100",
    )
    .fetch_all(&state.pool)
    .await
    .map_err(super::db_err)?;
    let names: HashMap<String, String> = sqlx::query_as::<_, AgentRow>("SELECT * FROM agents")
        .fetch_all(&state.pool)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|a| (a.id, a.name))
        .collect();
    let active: Vec<Value> = active_tasks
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
    let events =
        sqlx::query_as::<_, EventRow>("SELECT * FROM task_events ORDER BY id DESC LIMIT 100")
            .fetch_all(&state.pool)
            .await
            .unwrap_or_default();
    let recent_events: Vec<Value> = events.iter().rev().map(event_to_json).collect();
    Ok(Json(json!({
        "agents": agents,
        "active_tasks": active,
        "recent_events": recent_events,
        "system": system_resources(),
        "uptime_sec": state.started.elapsed().as_secs(),
        "version": state.settings.version,
    })))
}

pub async fn get_settings(State(state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    let rows =
        sqlx::query_as::<_, crate::models::SettingRow>("SELECT * FROM settings ORDER BY key ASC")
            .fetch_all(&state.pool)
            .await
            .map_err(super::db_err)?;
    let mut map = serde_json::Map::new();
    for r in rows {
        let v = serde_json::from_str::<Value>(&r.value).unwrap_or(Value::String(r.value.clone()));
        map.insert(r.key, v);
    }
    Ok(Json(json!({
        "settings": Value::Object(map),
        "runtime": {
            "version": state.settings.version,
            "auth_enabled": state.settings.auth_enabled,
            "data_dir": state.settings.data_dir.to_string_lossy(),
            "workspace_root": state.settings.workspace_root.to_string_lossy(),
            "plugins_dir": state.settings.plugins_dir.to_string_lossy(),
            "planner_configured": state.settings.planner_configured(),
            "planner_model": state.settings.planner_model,
        }
    })))
}

#[derive(Deserialize)]
pub struct SettingsUpdate {
    #[serde(default)]
    pub default_timeout_sec: Option<i64>,
    #[serde(default)]
    pub default_max_retries: Option<i64>,
    #[serde(default)]
    pub auto_route_enabled: Option<bool>,
    #[serde(default)]
    pub max_global_concurrency: Option<i64>,
}

pub async fn update_settings(
    State(state): State<Arc<AppState>>,
    Json(req): Json<SettingsUpdate>,
) -> ApiResult<Json<Value>> {
    if let Some(v) = req.default_timeout_sec {
        set_setting(
            &state.pool,
            "default_timeout_sec",
            &v.clamp(5, 7200).to_string(),
        )
        .await
        .map_err(super::db_err)?;
    }
    if let Some(v) = req.default_max_retries {
        set_setting(
            &state.pool,
            "default_max_retries",
            &v.clamp(0, 10).to_string(),
        )
        .await
        .map_err(super::db_err)?;
    }
    if let Some(v) = req.auto_route_enabled {
        set_setting(
            &state.pool,
            "auto_route_enabled",
            if v { "true" } else { "false" },
        )
        .await
        .map_err(super::db_err)?;
    }
    if let Some(v) = req.max_global_concurrency {
        set_setting(
            &state.pool,
            "max_global_concurrency",
            &v.clamp(1, 64).to_string(),
        )
        .await
        .map_err(super::db_err)?;
    }
    audit(
        &state.pool,
        "api",
        "settings.update",
        "settings",
        "",
        json!({}),
    )
    .await;
    get_settings(State(state)).await
}

pub async fn system_info(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({
        "version": state.settings.version,
        "platform": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "cpu_count": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        "system": system_resources(),
        "planner_configured": state.settings.planner_configured(),
        "planner_model": state.settings.planner_model,
        "auth_enabled": state.settings.auth_enabled,
        "uptime_sec": state.started.elapsed().as_secs(),
    }))
}

pub async fn list_approvals(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let status_filter = q.get("status").map(|s| s.trim()).unwrap_or("");
    // Filter before LIMIT so older pending approvals are not hidden behind
    // newer approvals of another status.
    let rows = if status_filter.is_empty() {
        sqlx::query_as::<_, ApprovalRow>(
            "SELECT * FROM approvals ORDER BY created_at DESC LIMIT 200",
        )
        .fetch_all(&state.pool)
        .await
        .map_err(super::db_err)?
    } else {
        sqlx::query_as::<_, ApprovalRow>(
            "SELECT * FROM approvals WHERE status = ? ORDER BY created_at DESC LIMIT 200",
        )
        .bind(status_filter)
        .fetch_all(&state.pool)
        .await
        .map_err(super::db_err)?
    };
    let list: Vec<Value> = rows
        .iter()
        .map(|a| {
            json!({
                "id": a.id, "task_id": a.task_id, "node_id": a.node_id, "kind": a.kind, "title": a.title,
                "description": a.description, "payload": parse_json(&a.payload), "status": a.status,
                "created_at": a.created_at, "decided_at": a.decided_at, "decided_by": a.decided_by, "note": a.note,
            })
        })
        .collect();
    Ok(Json(json!({"approvals": list})))
}

#[derive(Deserialize)]
pub struct ApprovalDecide {
    #[serde(default)]
    pub note: Option<String>,
}

pub async fn approve_approval(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    ext: axum::http::Extensions,
    req: Option<Json<ApprovalDecide>>,
) -> ApiResult<Json<Value>> {
    let actor = ext
        .get::<AuthCtx>()
        .map(|c| c.username.clone())
        .unwrap_or_else(|| "api".into());
    let note = req.and_then(|j| j.0.note);
    let v = state
        .orchestrator
        .decide_approval(&id, true, &actor, note)
        .await
        .map_err(ApiError::bad_request)?;
    audit(
        &state.pool,
        &actor,
        "approval.approve",
        "approval",
        &id,
        v.clone(),
    )
    .await;
    Ok(Json(v))
}

pub async fn reject_approval(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    ext: axum::http::Extensions,
    req: Option<Json<ApprovalDecide>>,
) -> ApiResult<Json<Value>> {
    let actor = ext
        .get::<AuthCtx>()
        .map(|c| c.username.clone())
        .unwrap_or_else(|| "api".into());
    let note = req.and_then(|j| j.0.note);
    let v = state
        .orchestrator
        .decide_approval(&id, false, &actor, note)
        .await
        .map_err(ApiError::bad_request)?;
    audit(
        &state.pool,
        &actor,
        "approval.reject",
        "approval",
        &id,
        v.clone(),
    )
    .await;
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct AuditQuery {
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub action: Option<String>,
}

pub async fn list_audit(
    State(state): State<Arc<AppState>>,
    Query(q): Query<AuditQuery>,
) -> ApiResult<Json<Value>> {
    let limit = q.limit.unwrap_or(200).clamp(1, 1000);
    let action = q.action.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let rows = sqlx::query_as::<_, (i64, String, String, String, String, String, String)>(
        "SELECT id, ts, actor, action, resource_type, resource_id, detail FROM audit_logs WHERE (?1 IS NULL OR action = ?1) ORDER BY id DESC LIMIT ?2",
    )
    .bind(action)
    .bind(limit)
    .fetch_all(&state.pool)
    .await
    .map_err(super::db_err)?;
    let list: Vec<Value> = rows
        .into_iter()
        .map(|(id, ts, actor, action, rt, rid, detail)| {
            json!({"id": id, "ts": ts, "actor": actor, "action": action, "resource_type": rt, "resource_id": rid, "detail": parse_json(&detail)})
        })
        .collect();
    Ok(Json(json!({"logs": list})))
}

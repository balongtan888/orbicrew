//! Agents & adapters API.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;

use super::{ApiError, ApiResult};
use crate::adapters::AuthStatus;
use crate::crypto::{decrypt_json, encrypt_json, new_id, now_iso};
use crate::db::audit;
use crate::models::{parse_json, AgentRow};
use crate::routing::{normalize_caps, parse_caps};
use crate::state::AppState;

pub fn agent_to_json(a: &AgentRow, running: i64) -> Value {
    let status = if a.enabled == 0 {
        "disabled"
    } else if running > 0 {
        "busy"
    } else {
        match a.health.as_str() {
            "healthy" => "online",
            "unhealthy" => "error",
            _ => "unknown",
        }
    };
    json!({
        "id": a.id,
        "name": a.name,
        "vendor": a.vendor,
        "kind": a.kind,
        "adapter_type": a.adapter_type,
        "description": a.description,
        "config": parse_json(&a.config),
        "capabilities": parse_caps(&a.capabilities),
        "secret_keys": parse_json(&a.secret_keys),
        "has_secrets": a.secrets_enc.as_deref().map(|s| !s.is_empty()).unwrap_or(false),
        "concurrency_limit": a.concurrency_limit,
        "priority": a.priority,
        "enabled": a.enabled != 0,
        "health": a.health,
        "health_detail": a.health_detail,
        "last_health_at": a.last_health_at,
        "status": status,
        "running": running,
        "stats": {
            "total_tasks": a.total_tasks,
            "success_tasks": a.success_tasks,
            "failed_tasks": a.failed_tasks,
            "total_runtime_ms": a.total_runtime_ms,
            "total_cost_usd": a.total_cost_usd,
            "total_tokens": a.total_tokens,
        },
        "created_at": a.created_at,
        "updated_at": a.updated_at,
    })
}

pub async fn list_adapters(State(state): State<Arc<AppState>>) -> Json<Value> {
    let adapters: Vec<Value> = state
        .registry
        .list()
        .into_iter()
        .map(|i| json!(i))
        .collect();
    Json(json!({"adapters": adapters}))
}

pub async fn list_agents(State(state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    let agents = sqlx::query_as::<_, AgentRow>(
        "SELECT * FROM agents ORDER BY priority DESC, created_at ASC",
    )
    .fetch_all(&state.pool)
    .await
    .map_err(super::db_err)?;
    let running = state.orchestrator.running_counts();
    let list: Vec<Value> = agents
        .iter()
        .map(|a| agent_to_json(a, *running.get(&a.id).unwrap_or(&0)))
        .collect();
    Ok(Json(json!({"agents": list})))
}

pub async fn get_agent(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let a = sqlx::query_as::<_, AgentRow>("SELECT * FROM agents WHERE id = ?")
        .bind(&id)
        .fetch_optional(&state.pool)
        .await
        .map_err(super::db_err)?
        .ok_or_else(|| ApiError::not_found("agent not found"))?;
    let running = state.orchestrator.running_counts();
    Ok(Json(
        json!({"agent": agent_to_json(&a, *running.get(&a.id).unwrap_or(&0))}),
    ))
}

#[derive(Deserialize)]
pub struct AgentCreate {
    pub name: String,
    #[serde(default)]
    pub vendor: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    pub adapter_type: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub config: Value,
    #[serde(default)]
    pub secrets: Value,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub concurrency_limit: Option<i64>,
    #[serde(default)]
    pub priority: Option<i64>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

fn encrypt_secrets(
    secret_key: &str,
    secrets: &Value,
) -> Result<(Option<String>, String), ApiError> {
    let Some(obj) = secrets.as_object() else {
        if secrets.is_null() {
            return Ok((None, "[]".into()));
        }
        return Err(ApiError::bad_request("secrets must be an object"));
    };
    if obj.is_empty() {
        return Ok((None, "[]".into()));
    }
    let keys: Vec<String> = obj.keys().cloned().collect();
    let enc = encrypt_json(secret_key, secrets).map_err(ApiError::internal)?;
    Ok((
        Some(enc),
        serde_json::to_string(&keys).unwrap_or_else(|_| "[]".into()),
    ))
}

pub async fn create_agent(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AgentCreate>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = req.name.trim().to_string();
    if name.is_empty() {
        return Err(ApiError::bad_request("agent name is required"));
    }
    if state.registry.get(&req.adapter_type).is_none() {
        return Err(ApiError::bad_request(format!(
            "unknown adapter type `{}`; see GET /api/adapters",
            req.adapter_type
        )));
    }
    let (secrets_enc, secret_keys) = encrypt_secrets(&state.settings.secret_key, &req.secrets)?;
    let id = new_id("agent");
    let now = now_iso();
    let caps = normalize_caps(&req.capabilities);
    let kind = req.kind.clone().unwrap_or_else(|| {
        if req.adapter_type.ends_with("_api") || req.adapter_type == "openai_compatible" {
            "api".into()
        } else if req.adapter_type == "mcp" || req.adapter_type == "a2a" {
            "protocol".into()
        } else {
            "cli".into()
        }
    });
    sqlx::query(
        "INSERT INTO agents(id, name, vendor, kind, adapter_type, description, config, secrets_enc, secret_keys, capabilities, concurrency_limit, priority, enabled, health, created_at, updated_at) VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'unknown', ?, ?)",
    )
    .bind(&id)
    .bind(&name)
    .bind(req.vendor.clone().unwrap_or_default())
    .bind(&kind)
    .bind(&req.adapter_type)
    .bind(req.description.clone().unwrap_or_default())
    .bind(req.config.to_string())
    .bind(&secrets_enc)
    .bind(&secret_keys)
    .bind(serde_json::to_string(&caps).unwrap_or_else(|_| "[]".into()))
    .bind(req.concurrency_limit.unwrap_or(1).max(1))
    .bind(req.priority.unwrap_or(0))
    .bind(if req.enabled.unwrap_or(true) { 1 } else { 0 })
    .bind(&now)
    .bind(&now)
    .execute(&state.pool)
    .await
    .map_err(super::db_err)?;
    audit(
        &state.pool,
        "api",
        "agent.create",
        "agent",
        &id,
        json!({"name": name, "adapter_type": req.adapter_type}),
    )
    .await;
    let a = sqlx::query_as::<_, AgentRow>("SELECT * FROM agents WHERE id = ?")
        .bind(&id)
        .fetch_one(&state.pool)
        .await
        .map_err(super::db_err)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"agent": agent_to_json(&a, 0)})),
    ))
}

#[derive(Deserialize)]
pub struct AgentUpdate {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub vendor: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub adapter_type: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub config: Option<Value>,
    #[serde(default)]
    pub secrets: Option<Value>,
    #[serde(default)]
    pub capabilities: Option<Vec<String>>,
    #[serde(default)]
    pub concurrency_limit: Option<i64>,
    #[serde(default)]
    pub priority: Option<i64>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

pub async fn update_agent(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<AgentUpdate>,
) -> ApiResult<Json<Value>> {
    let current = sqlx::query_as::<_, AgentRow>("SELECT * FROM agents WHERE id = ?")
        .bind(&id)
        .fetch_optional(&state.pool)
        .await
        .map_err(super::db_err)?
        .ok_or_else(|| ApiError::not_found("agent not found"))?;

    let name = req.name.unwrap_or(current.name).trim().to_string();
    if name.is_empty() {
        return Err(ApiError::bad_request("agent name is required"));
    }
    let vendor = req.vendor.unwrap_or(current.vendor);
    let kind = req.kind.unwrap_or(current.kind);
    let adapter_type = req.adapter_type.unwrap_or(current.adapter_type);
    if state.registry.get(&adapter_type).is_none() {
        return Err(ApiError::bad_request(format!(
            "unknown adapter type `{adapter_type}`"
        )));
    }
    let description = req.description.unwrap_or(current.description);
    let config = match req.config {
        Some(c) => c.to_string(),
        None => current.config,
    };
    let (secrets_enc, secret_keys) = match req.secrets {
        Some(s) => {
            let (e, k) = encrypt_secrets(&state.settings.secret_key, &s)?;
            (e, k)
        }
        None => (current.secrets_enc, current.secret_keys),
    };
    let capabilities = match req.capabilities {
        Some(c) => serde_json::to_string(&normalize_caps(&c)).unwrap_or_else(|_| "[]".into()),
        None => current.capabilities,
    };
    let concurrency_limit = req
        .concurrency_limit
        .unwrap_or(current.concurrency_limit)
        .max(1);
    let priority = req.priority.unwrap_or(current.priority);
    let enabled = req
        .enabled
        .map(|b| if b { 1 } else { 0 })
        .unwrap_or(current.enabled);
    sqlx::query(
        "UPDATE agents SET name=?, vendor=?, kind=?, adapter_type=?, description=?, config=?, secrets_enc=?, secret_keys=?, capabilities=?, concurrency_limit=?, priority=?, enabled=?, updated_at=? WHERE id=?",
    )
    .bind(&name)
    .bind(&vendor)
    .bind(&kind)
    .bind(&adapter_type)
    .bind(&description)
    .bind(&config)
    .bind(&secrets_enc)
    .bind(&secret_keys)
    .bind(&capabilities)
    .bind(concurrency_limit)
    .bind(priority)
    .bind(enabled)
    .bind(now_iso())
    .bind(&id)
    .execute(&state.pool)
    .await
    .map_err(super::db_err)?;
    audit(
        &state.pool,
        "api",
        "agent.update",
        "agent",
        &id,
        json!({"name": name}),
    )
    .await;
    let a = sqlx::query_as::<_, AgentRow>("SELECT * FROM agents WHERE id = ?")
        .bind(&id)
        .fetch_one(&state.pool)
        .await
        .map_err(super::db_err)?;
    let running = state.orchestrator.running_counts();
    Ok(Json(
        json!({"agent": agent_to_json(&a, *running.get(&id).unwrap_or(&0))}),
    ))
}

pub async fn delete_agent(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let running = state.orchestrator.running_counts();
    if *running.get(&id).unwrap_or(&0) > 0 {
        return Err(ApiError::conflict(
            "agent has running tasks; wait or cancel them first",
        ));
    }
    let res = sqlx::query("DELETE FROM agents WHERE id = ?")
        .bind(&id)
        .execute(&state.pool)
        .await
        .map_err(super::db_err)?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("agent not found"));
    }
    audit(&state.pool, "api", "agent.delete", "agent", &id, json!({})).await;
    Ok(Json(json!({"deleted": id})))
}

fn instantiate(
    state: &AppState,
    agent: &AgentRow,
) -> Result<Arc<dyn crate::adapters::AgentAdapter>, ApiError> {
    let config = parse_json(&agent.config);
    let secrets = match &agent.secrets_enc {
        Some(enc) if !enc.is_empty() => decrypt_json(&state.settings.secret_key, enc)
            .map_err(|e| ApiError::internal(format!("failed to decrypt secrets: {e}")))?,
        _ => json!({}),
    };
    state
        .registry
        .create(&agent.adapter_type, config, secrets)
        .map_err(ApiError::bad_request)
}

pub async fn test_connection(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let agent = sqlx::query_as::<_, AgentRow>("SELECT * FROM agents WHERE id = ?")
        .bind(&id)
        .fetch_optional(&state.pool)
        .await
        .map_err(super::db_err)?
        .ok_or_else(|| ApiError::not_found("agent not found"))?;
    let adapter = instantiate(&state, &agent)?;
    let auth: AuthStatus = adapter.check_auth().await;
    let (health, detail) = if !auth.installed {
        ("unhealthy", auth.detail.clone())
    } else if auth.authenticated {
        ("healthy", auth.detail.clone())
    } else {
        ("unknown", auth.detail.clone())
    };
    sqlx::query(
        "UPDATE agents SET health=?, health_detail=?, last_health_at=?, updated_at=? WHERE id=?",
    )
    .bind(health)
    .bind(&detail)
    .bind(now_iso())
    .bind(now_iso())
    .bind(&id)
    .execute(&state.pool)
    .await
    .map_err(super::db_err)?;
    Ok(Json(
        json!({"agent_id": id, "health": health, "auth": auth}),
    ))
}

pub async fn discover(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let agent = sqlx::query_as::<_, AgentRow>("SELECT * FROM agents WHERE id = ?")
        .bind(&id)
        .fetch_optional(&state.pool)
        .await
        .map_err(super::db_err)?
        .ok_or_else(|| ApiError::not_found("agent not found"))?;
    let adapter = instantiate(&state, &agent)?;
    let discovered = adapter.discover().await;
    let mut caps: Vec<String> = parse_caps(&agent.capabilities);
    let before = caps.len();
    for c in &discovered {
        if !caps.contains(c) {
            caps.push(c.clone());
        }
    }
    if !discovered.is_empty() {
        sqlx::query("UPDATE agents SET capabilities=?, updated_at=? WHERE id=?")
            .bind(serde_json::to_string(&caps).unwrap_or_else(|_| "[]".into()))
            .bind(now_iso())
            .bind(&id)
            .execute(&state.pool)
            .await
            .map_err(super::db_err)?;
    }
    Ok(Json(
        json!({"agent_id": id, "discovered": discovered, "capabilities": caps, "added": caps.len() - before}),
    ))
}

/// Test helper exposing dedup for capabilities.
#[allow(dead_code)]
pub fn dedup_caps(caps: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    caps.into_iter()
        .filter(|c| seen.insert(c.clone()))
        .collect()
}

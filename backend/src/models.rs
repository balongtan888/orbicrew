//! Database row structs (sqlx::FromRow) shared across the backend.

use serde_json::Value;
use sqlx::FromRow;

pub fn parse_json(s: &str) -> Value {
    serde_json::from_str(s).unwrap_or(Value::Null)
}

pub fn parse_json_or(s: &str, fallback: Value) -> Value {
    serde_json::from_str(s).unwrap_or(fallback)
}

pub fn to_json_string(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".into())
}

#[derive(Debug, Clone, FromRow)]
pub struct AgentRow {
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub kind: String,
    pub adapter_type: String,
    pub description: String,
    pub config: String,
    pub secrets_enc: Option<String>,
    pub secret_keys: String,
    pub capabilities: String,
    pub concurrency_limit: i64,
    pub priority: i64,
    pub enabled: i64,
    pub health: String,
    pub health_detail: Option<String>,
    pub last_health_at: Option<String>,
    pub total_tasks: i64,
    pub success_tasks: i64,
    pub failed_tasks: i64,
    pub total_runtime_ms: i64,
    pub total_cost_usd: f64,
    pub total_tokens: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, FromRow)]
pub struct TaskRow {
    pub id: String,
    pub title: String,
    pub prompt: String,
    pub mode: String,
    pub status: String,
    pub priority: i64,
    pub required_capabilities: String,
    pub agent_id: Option<String>,
    pub max_retries: i64,
    pub timeout_sec: i64,
    pub attempt: i64,
    pub requires_approval: i64,
    pub routing_reason: Option<String>,
    pub result: Option<String>,
    pub error: Option<String>,
    pub session_id: Option<String>,
    pub context: String,
    pub cost_usd: f64,
    pub tokens: i64,
    pub tried_agents: String,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, FromRow)]
pub struct NodeRow {
    pub id: String,
    pub task_id: String,
    pub node_key: String,
    pub name: String,
    pub prompt: String,
    pub agent_id: Option<String>,
    pub required_capabilities: String,
    pub depends_on: String,
    pub writes: String,
    pub status: String,
    pub result: Option<String>,
    pub error: Option<String>,
    pub attempt: i64,
    pub max_retries: i64,
    pub order_index: i64,
    pub session_id: Option<String>,
    pub routing_reason: Option<String>,
    pub tried_agents: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, FromRow)]
pub struct RunRow {
    pub id: String,
    pub task_id: String,
    pub node_id: Option<String>,
    pub agent_id: String,
    pub adapter_type: String,
    pub status: String,
    pub exit_code: Option<i64>,
    pub error: Option<String>,
    pub result_excerpt: Option<String>,
    pub cost_usd: f64,
    pub tokens: i64,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub duration_ms: i64,
    pub artifacts: String,
}

#[derive(Debug, Clone, FromRow)]
pub struct EventRow {
    pub id: i64,
    pub ts: String,
    pub task_id: Option<String>,
    pub node_id: Option<String>,
    pub agent_id: Option<String>,
    pub kind: String,
    pub level: String,
    pub message: String,
    pub data: String,
}

#[derive(Debug, Clone, FromRow)]
pub struct ApprovalRow {
    pub id: String,
    pub task_id: String,
    pub node_id: Option<String>,
    pub kind: String,
    pub title: String,
    pub description: String,
    pub payload: String,
    pub status: String,
    pub created_at: String,
    pub decided_at: Option<String>,
    pub decided_by: Option<String>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, FromRow)]
pub struct UserRow {
    pub id: String,
    pub username: String,
    pub password_hash: String,
    pub role: String,
    pub disabled: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, FromRow)]
pub struct SettingRow {
    pub key: String,
    pub value: String,
    pub updated_at: String,
}

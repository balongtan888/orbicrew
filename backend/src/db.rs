//! SQLite pool initialization, schema creation and bootstrap seeding.

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::SqlitePool;

use crate::config::Settings;
use crate::crypto::{hash_password, now_iso, verify_password};

const SCHEMA: &[&str] = &[
    r#"CREATE TABLE IF NOT EXISTS users (
        id TEXT PRIMARY KEY,
        username TEXT NOT NULL UNIQUE,
        password_hash TEXT NOT NULL,
        role TEXT NOT NULL DEFAULT 'operator',
        disabled INTEGER NOT NULL DEFAULT 0,
        created_at TEXT NOT NULL
    )"#,
    r#"CREATE TABLE IF NOT EXISTS agents (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        vendor TEXT NOT NULL DEFAULT 'custom',
        kind TEXT NOT NULL DEFAULT 'custom',
        adapter_type TEXT NOT NULL,
        description TEXT NOT NULL DEFAULT '',
        config TEXT NOT NULL DEFAULT '{}',
        secrets_enc TEXT,
        secret_keys TEXT NOT NULL DEFAULT '[]',
        capabilities TEXT NOT NULL DEFAULT '[]',
        concurrency_limit INTEGER NOT NULL DEFAULT 1,
        priority INTEGER NOT NULL DEFAULT 5,
        enabled INTEGER NOT NULL DEFAULT 1,
        health TEXT NOT NULL DEFAULT 'unknown',
        health_detail TEXT,
        last_health_at TEXT,
        total_tasks INTEGER NOT NULL DEFAULT 0,
        success_tasks INTEGER NOT NULL DEFAULT 0,
        failed_tasks INTEGER NOT NULL DEFAULT 0,
        total_runtime_ms INTEGER NOT NULL DEFAULT 0,
        total_cost_usd REAL NOT NULL DEFAULT 0,
        total_tokens INTEGER NOT NULL DEFAULT 0,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    )"#,
    r#"CREATE TABLE IF NOT EXISTS tasks (
        id TEXT PRIMARY KEY,
        title TEXT NOT NULL,
        prompt TEXT NOT NULL,
        mode TEXT NOT NULL DEFAULT 'manual',
        status TEXT NOT NULL DEFAULT 'pending',
        priority INTEGER NOT NULL DEFAULT 5,
        required_capabilities TEXT NOT NULL DEFAULT '[]',
        agent_id TEXT,
        max_retries INTEGER NOT NULL DEFAULT 1,
        timeout_sec INTEGER NOT NULL DEFAULT 600,
        attempt INTEGER NOT NULL DEFAULT 0,
        requires_approval INTEGER NOT NULL DEFAULT 0,
        routing_reason TEXT,
        result TEXT,
        error TEXT,
        session_id TEXT,
        context TEXT NOT NULL DEFAULT '{}',
        cost_usd REAL NOT NULL DEFAULT 0,
        tokens INTEGER NOT NULL DEFAULT 0,
        tried_agents TEXT NOT NULL DEFAULT '[]',
        created_at TEXT NOT NULL,
        started_at TEXT,
        finished_at TEXT
    )"#,
    r#"CREATE TABLE IF NOT EXISTS task_nodes (
        id TEXT PRIMARY KEY,
        task_id TEXT NOT NULL,
        node_key TEXT NOT NULL,
        name TEXT NOT NULL,
        prompt TEXT NOT NULL,
        agent_id TEXT,
        required_capabilities TEXT NOT NULL DEFAULT '[]',
        depends_on TEXT NOT NULL DEFAULT '[]',
        writes TEXT NOT NULL DEFAULT '[]',
        status TEXT NOT NULL DEFAULT 'pending',
        result TEXT,
        error TEXT,
        attempt INTEGER NOT NULL DEFAULT 0,
        max_retries INTEGER NOT NULL DEFAULT 1,
        order_index INTEGER NOT NULL DEFAULT 0,
        session_id TEXT,
        routing_reason TEXT,
        tried_agents TEXT NOT NULL DEFAULT '[]',
        started_at TEXT,
        finished_at TEXT
    )"#,
    r#"CREATE TABLE IF NOT EXISTS task_runs (
        id TEXT PRIMARY KEY,
        task_id TEXT NOT NULL,
        node_id TEXT,
        agent_id TEXT NOT NULL,
        adapter_type TEXT NOT NULL,
        status TEXT NOT NULL,
        exit_code INTEGER,
        error TEXT,
        result_excerpt TEXT,
        cost_usd REAL NOT NULL DEFAULT 0,
        tokens INTEGER NOT NULL DEFAULT 0,
        started_at TEXT NOT NULL,
        finished_at TEXT,
        duration_ms INTEGER NOT NULL DEFAULT 0,
        artifacts TEXT NOT NULL DEFAULT '[]'
    )"#,
    r#"CREATE TABLE IF NOT EXISTS task_events (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        ts TEXT NOT NULL,
        task_id TEXT,
        node_id TEXT,
        agent_id TEXT,
        kind TEXT NOT NULL,
        level TEXT NOT NULL DEFAULT 'info',
        message TEXT NOT NULL DEFAULT '',
        data TEXT NOT NULL DEFAULT '{}'
    )"#,
    r#"CREATE TABLE IF NOT EXISTS approvals (
        id TEXT PRIMARY KEY,
        task_id TEXT NOT NULL,
        node_id TEXT,
        kind TEXT NOT NULL DEFAULT 'task',
        title TEXT NOT NULL DEFAULT '',
        description TEXT NOT NULL DEFAULT '',
        payload TEXT NOT NULL DEFAULT '{}',
        status TEXT NOT NULL DEFAULT 'pending',
        created_at TEXT NOT NULL,
        decided_at TEXT,
        decided_by TEXT,
        note TEXT
    )"#,
    r#"CREATE TABLE IF NOT EXISTS audit_logs (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        ts TEXT NOT NULL,
        actor TEXT NOT NULL DEFAULT 'system',
        action TEXT NOT NULL,
        resource_type TEXT NOT NULL DEFAULT '',
        resource_id TEXT NOT NULL DEFAULT '',
        detail TEXT NOT NULL DEFAULT '{}'
    )"#,
    r#"CREATE TABLE IF NOT EXISTS settings (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL,
        updated_at TEXT NOT NULL
    )"#,
    "CREATE INDEX IF NOT EXISTS idx_tasks_status ON tasks(status, priority, created_at)",
    "CREATE INDEX IF NOT EXISTS idx_nodes_task ON task_nodes(task_id, order_index)",
    "CREATE INDEX IF NOT EXISTS idx_runs_task ON task_runs(task_id, started_at)",
    "CREATE INDEX IF NOT EXISTS idx_events_task ON task_events(task_id, id)",
    "CREATE INDEX IF NOT EXISTS idx_events_ts ON task_events(ts)",
    "CREATE INDEX IF NOT EXISTS idx_events_node ON task_events(node_id, id)",
    "CREATE INDEX IF NOT EXISTS idx_approvals_task ON approvals(task_id, status)",
    "CREATE INDEX IF NOT EXISTS idx_approvals_status_created ON approvals(status, created_at DESC)",
    "CREATE INDEX IF NOT EXISTS idx_audit_logs_ts ON audit_logs(ts DESC)",
    "CREATE INDEX IF NOT EXISTS idx_agents_enabled ON agents(enabled, health)",
];

pub async fn init_pool(settings: &Settings) -> Result<SqlitePool, sqlx::Error> {
    let path = settings.sqlite_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // Use the path directly instead of round-tripping it through a SQLite
    // URL: characters such as `?` or `#` in a data directory would otherwise
    // be parsed as URL query/fragment delimiters and open the wrong file.
    let opts = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .busy_timeout(std::time::Duration::from_secs(10));
    let pool = SqlitePoolOptions::new()
        .max_connections(8)
        .connect_with(opts)
        .await?;
    for stmt in SCHEMA {
        sqlx::query(stmt).execute(&pool).await?;
    }
    seed(&pool, settings).await?;
    Ok(pool)
}

async fn seed(pool: &SqlitePool, settings: &Settings) -> Result<(), sqlx::Error> {
    let now = now_iso();
    // default settings
    let defaults = [
        (
            "default_timeout_sec",
            settings.default_timeout_sec.to_string(),
        ),
        (
            "default_max_retries",
            settings.default_max_retries.to_string(),
        ),
        ("auto_route_enabled", "true".to_string()),
        ("max_global_concurrency", "8".to_string()),
    ];
    for (k, v) in defaults {
        sqlx::query("INSERT OR IGNORE INTO settings(key, value, updated_at) VALUES(?, ?, ?)")
            .bind(k)
            .bind(v)
            .bind(&now)
            .execute(pool)
            .await?;
    }
    if settings.auth_enabled {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
            .fetch_one(pool)
            .await?;
        if count == 0 {
            let hash = hash_password(&settings.admin_password);
            sqlx::query("INSERT INTO users(id, username, password_hash, role, disabled, created_at) VALUES(?, ?, ?, 'admin', 0, ?)")
                .bind(crate::crypto::new_id("user"))
                .bind(&settings.admin_user)
                .bind(hash)
                .bind(&now)
                .execute(pool)
                .await?;
        } else {
            // keep env password in sync only when the stored hash doesn't match (operator reset)
            if let Ok(Some(user)) = sqlx::query_as::<_, crate::models::UserRow>(
                "SELECT * FROM users WHERE username = ?",
            )
            .bind(&settings.admin_user)
            .fetch_optional(pool)
            .await
            {
                if !verify_password(&settings.admin_password, &user.password_hash) {
                    // Do not silently overwrite an operator-changed password.
                }
            }
        }
    }
    Ok(())
}

pub async fn get_setting(pool: &SqlitePool, key: &str) -> Option<String> {
    sqlx::query_scalar::<_, String>("SELECT value FROM settings WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
}

pub async fn set_setting(pool: &SqlitePool, key: &str, value: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO settings(key, value, updated_at) VALUES(?, ?, ?) ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at",
    )
    .bind(key)
    .bind(value)
    .bind(now_iso())
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn audit(
    pool: &SqlitePool,
    actor: &str,
    action: &str,
    restype: &str,
    resid: &str,
    detail: serde_json::Value,
) {
    let _ = sqlx::query(
        "INSERT INTO audit_logs(ts, actor, action, resource_type, resource_id, detail) VALUES(?, ?, ?, ?, ?, ?)",
    )
    .bind(now_iso())
    .bind(actor)
    .bind(action)
    .bind(restype)
    .bind(resid)
    .bind(detail.to_string())
    .execute(pool)
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn init_pool_uses_literal_path_with_url_special_characters() {
        let root = std::env::temp_dir().join(format!(
            "orbicrew-db-special-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let path = root.join("db?#special.sqlite");
        let settings = Settings {
            data_dir: root.clone(),
            database_url: format!("sqlite://{}", path.display()),
            secret_key: "test-secret".into(),
            auth_enabled: false,
            admin_user: "admin".into(),
            admin_password: "test".into(),
            plugins_dir: root.join("plugins"),
            frontend_dist: root.join("dist"),
            workspace_root: root.join("workspaces"),
            default_timeout_sec: 600,
            default_max_retries: 1,
            planner_base_url: None,
            planner_api_key: None,
            planner_model: None,
            host: "127.0.0.1".into(),
            port: 0,
            version: "test".into(),
        };
        let pool = init_pool(&settings).await.unwrap();
        assert!(
            path.exists(),
            "database must be created at the literal path"
        );
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM settings")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(count >= 4);
        pool.close().await;
        let _ = std::fs::remove_dir_all(&root);
    }
}

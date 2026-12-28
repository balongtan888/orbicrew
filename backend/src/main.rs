//! OrbiCrew server entrypoint.

use orbicrew_server::adapters::AdapterRegistry;
use orbicrew_server::config::Settings;
use orbicrew_server::events::EventBus;
use orbicrew_server::scheduler::Orchestrator;
use orbicrew_server::state::AppState;
use orbicrew_server::{build_router, crypto, db};
use std::sync::Arc;
use std::time::Instant;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "orbicrew_server=info,tower_http=warn".into()),
        )
        .init();

    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("orbicrew {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("OrbiCrew — universal multi-agent orchestration workbench\n\nUsage:\n  orbicrew                      start the server\n  orbicrew passwd <user> <pw>   create or reset a local user password\n  orbicrew --version            print version\n\nConfiguration is done via environment variables (see .env.example).");
        return;
    }

    let settings = Settings::load();
    let pool = match db::init_pool(&settings).await {
        Ok(p) => p,
        Err(e) => {
            eprintln!("failed to initialize database: {e}");
            std::process::exit(1);
        }
    };

    if args.get(1).map(|s| s.as_str()) == Some("passwd") {
        if args.len() < 4 {
            eprintln!("usage: orbicrew passwd <username> <password>");
            std::process::exit(2);
        }
        let username = &args[2];
        let password = &args[3];
        let existing: Option<(String,)> = sqlx::query_as("SELECT id FROM users WHERE username = ?")
            .bind(username)
            .fetch_optional(&pool)
            .await
            .unwrap_or(None);
        let hash = crypto::hash_password(password);
        match existing {
            Some((id,)) => {
                let _ =
                    sqlx::query("UPDATE users SET password_hash = ?, disabled = 0 WHERE id = ?")
                        .bind(&hash)
                        .bind(&id)
                        .execute(&pool)
                        .await;
                println!("password updated for user {username}");
            }
            None => {
                let id = crypto::new_id("user");
                let _ = sqlx::query("INSERT INTO users(id, username, password_hash, role, disabled, created_at) VALUES(?, ?, ?, 'admin', 0, ?)")
                    .bind(&id)
                    .bind(username)
                    .bind(&hash)
                    .bind(crypto::now_iso())
                    .execute(&pool)
                    .await;
                println!("created admin user {username}");
            }
        }
        return;
    }

    let mut registry = AdapterRegistry::new();
    let loaded = registry.load_plugins(&settings.plugins_dir);
    if !loaded.is_empty() {
        tracing::info!(
            "loaded {} plugin adapter(s) from {}",
            loaded.len(),
            settings.plugins_dir.display()
        );
    }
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

    let app = build_router(state);
    let addr = format!("{}:{}", settings.host, settings.port);
    let listener = match tokio::net::TcpListener::bind(&addr).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("failed to bind {addr}: {e}");
            std::process::exit(1);
        }
    };
    tracing::info!(
        "OrbiCrew {} listening on http://{addr} (data dir: {})",
        settings.version,
        settings.data_dir.display()
    );

    let orch_for_shutdown = orchestrator.clone();
    let server = axum::serve(listener, app).with_graceful_shutdown(async move {
        let _ = tokio::signal::ctrl_c().await;
        tracing::info!("shutdown signal received");
        orch_for_shutdown.stop();
    });
    if let Err(e) = server.await {
        eprintln!("server error: {e}");
    }
}

//! OrbiCrew server library: re-exports modules and builds the Axum application.

pub mod adapters;
pub mod api;
pub mod config;
pub mod crypto;
pub mod db;
pub mod events;
pub mod models;
pub mod planner;
pub mod routing;
pub mod scheduler;
pub mod state;

use axum::http::StatusCode;
use axum::response::Html;
use axum::routing::{delete, get, post};
use axum::{middleware, Json, Router};
use serde_json::json;
use std::sync::Arc;
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;

use crate::state::AppState;

async fn no_frontend() -> (StatusCode, Html<&'static str>) {
    (
        StatusCode::OK,
        Html(
            "<!doctype html><html><head><meta charset=\"utf-8\"><title>OrbiCrew</title></head><body style=\"font-family:system-ui,sans-serif;max-width:640px;margin:60px auto;line-height:1.6\"><h1>OrbiCrew API is running</h1><p>The Rust/WASM workbench bundle (<code>frontend/dist</code>) has not been built yet.</p><p>Build it with <code>./scripts/build_frontend.sh</code> or check the REST API at <a href=\"/api/health\">/api/health</a>.</p></body></html>",
        ),
    )
}

/// Build the complete Axum router (REST API + WebSocket + static frontend).
pub fn build_router(state: Arc<AppState>) -> Router {
    let api: Router<Arc<AppState>> = Router::new()
        .route("/health", get(api::misc::health))
        .route("/system", get(api::misc::system_info))
        .route("/auth/login", post(api::auth::login))
        .route("/auth/me", get(api::auth::me))
        .route(
            "/users",
            get(api::auth::list_users).post(api::auth::create_user),
        )
        .route("/users/{id}", delete(api::auth::delete_user))
        .route("/adapters", get(api::agents::list_adapters))
        .route(
            "/agents",
            get(api::agents::list_agents).post(api::agents::create_agent),
        )
        .route(
            "/agents/{id}",
            get(api::agents::get_agent)
                .patch(api::agents::update_agent)
                .delete(api::agents::delete_agent),
        )
        .route(
            "/agents/{id}/test-connection",
            post(api::agents::test_connection),
        )
        .route("/agents/{id}/discover", post(api::agents::discover))
        .route("/tasks/plan", post(api::tasks::preview_plan))
        .route(
            "/tasks",
            get(api::tasks::list_tasks).post(api::tasks::create_task),
        )
        .route(
            "/tasks/{id}",
            get(api::tasks::get_task).delete(api::tasks::delete_task),
        )
        .route("/tasks/{id}/events", get(api::tasks::get_events))
        .route("/tasks/{id}/cancel", post(api::tasks::cancel_task))
        .route("/tasks/{id}/pause", post(api::tasks::pause_task))
        .route("/tasks/{id}/resume", post(api::tasks::resume_task))
        .route("/tasks/{id}/retry", post(api::tasks::retry_task))
        .route("/tasks/{id}/reassign", post(api::tasks::reassign_task))
        .route("/tasks/{id}/approve", post(api::tasks::approve_task))
        .route("/tasks/{id}/reject", post(api::tasks::reject_task))
        .route("/dashboard", get(api::misc::dashboard))
        .route("/monitor", get(api::misc::monitor))
        .route(
            "/settings",
            get(api::misc::get_settings).put(api::misc::update_settings),
        )
        .route("/approvals", get(api::misc::list_approvals))
        .route("/approvals/{id}/approve", post(api::misc::approve_approval))
        .route("/approvals/{id}/reject", post(api::misc::reject_approval))
        .route("/audit", get(api::misc::list_audit))
        .route("/ws", get(api::ws::ws_handler));

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let dist = state.settings.frontend_dist.clone();
    let index = dist.join("index.html");
    let has_frontend = index.exists();

    let app = Router::new()
        .nest("/api", api)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            api::auth::auth_mw,
        ))
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state);

    if has_frontend {
        app.fallback_service(ServeDir::new(&dist).fallback(ServeFile::new(index)))
    } else {
        app.fallback(no_frontend)
    }
}

/// JSON 404/405 fallback for /api routes that don't exist.
#[allow(dead_code)]
pub async fn api_not_found() -> Json<serde_json::Value> {
    Json(json!({"detail": "not found"}))
}

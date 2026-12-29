//! Authentication: login, signed token middleware (admin / operator / viewer).

use axum::extract::{Request, State};
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

use super::{ApiError, ApiResult};
use crate::crypto::{hash_password, make_token, new_id, now_iso, verify_password, verify_token};
use crate::db::audit;
use crate::models::UserRow;
use crate::state::AppState;

const TOKEN_TTL_SECS: i64 = 7 * 24 * 3600;

#[derive(Debug, Clone)]
pub struct AuthCtx {
    pub username: String,
    pub role: String,
}

fn role_rank(role: &str) -> u8 {
    match role {
        "admin" => 3,
        "operator" => 2,
        "viewer" => 1,
        _ => 0,
    }
}

/// Extract the token from an `Authorization` header. HTTP auth schemes are
/// case-insensitive, so `bearer`, `Bearer` and `BEARER` must all work. A raw
/// token without a scheme remains accepted for backwards compatibility.
fn bearer_token(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let first = parts.next().unwrap_or("");
    if first.eq_ignore_ascii_case("bearer") {
        let rest = parts.next().unwrap_or("").trim();
        return (!rest.is_empty()).then(|| rest.to_string());
    }
    Some(trimmed.to_string())
}

/// Global middleware for `/api/*`. No-op when auth is disabled.
pub async fn auth_mw(State(state): State<Arc<AppState>>, mut req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let method = req.method().clone();
    if !state.settings.auth_enabled
        || !path.starts_with("/api")
        || path == "/api/health"
        || path == "/api/auth/login"
    {
        return next.run(req).await;
    }

    let header_token = req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(bearer_token);
    let query_token = req.uri().query().and_then(|q| {
        q.split('&')
            .find_map(|kv| kv.strip_prefix("token=").map(|s| s.to_string()))
    });
    let token = header_token.filter(|t| !t.is_empty()).or(query_token);

    let Some(token) = token else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"detail": "authentication required"})),
        )
            .into_response();
    };
    let Some(claims) = verify_token(&state.settings.secret_key, &token) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"detail": "invalid or expired token"})),
        )
            .into_response();
    };
    // Tokens are stateless, so verify the account still exists, is enabled and
    // still has the role embedded in the token. Otherwise deleting/disabling a
    // user (or changing their role) would leave their token live for 7 days.
    let account =
        sqlx::query_as::<_, (String, i64)>("SELECT role, disabled FROM users WHERE username = ?")
            .bind(&claims.sub)
            .fetch_optional(&state.pool)
            .await;
    match account {
        Ok(Some((role, disabled))) if disabled == 0 && role == claims.role => {}
        Ok(_) => {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({"detail": "account is disabled or no longer exists"})),
            )
                .into_response();
        }
        Err(e) => {
            tracing::error!(target: "orbicrew::auth", "account lookup failed: {e}");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"detail": "authentication lookup failed"})),
            )
                .into_response();
        }
    }

    let need: u8 = if path.starts_with("/api/users")
        || (path.starts_with("/api/settings") && method != Method::GET)
        || (path.starts_with("/api/audit") && method != Method::GET)
    {
        3
    } else if method == Method::GET || method == Method::HEAD {
        1
    } else {
        2
    };
    if role_rank(&claims.role) < need {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"detail": "insufficient role for this operation"})),
        )
            .into_response();
    }
    req.extensions_mut().insert(AuthCtx {
        username: claims.sub,
        role: claims.role,
    });
    next.run(req).await
}

#[derive(Deserialize)]
pub struct LoginReq {
    pub username: String,
    pub password: String,
}

pub async fn login(
    State(state): State<Arc<AppState>>,
    Json(req): Json<LoginReq>,
) -> ApiResult<Json<Value>> {
    if !state.settings.auth_enabled {
        let token = make_token(&state.settings.secret_key, "local", "admin", TOKEN_TTL_SECS);
        return Ok(Json(json!({
            "token": token,
            "auth_enabled": false,
            "user": {"username": "local", "role": "admin"}
        })));
    }
    let user = sqlx::query_as::<_, UserRow>("SELECT * FROM users WHERE username = ?")
        .bind(&req.username)
        .fetch_optional(&state.pool)
        .await
        .map_err(super::db_err)?;
    let Some(u) = user else {
        return Err(ApiError::unauthorized("invalid username or password"));
    };
    if u.disabled != 0 || !verify_password(&req.password, &u.password_hash) {
        return Err(ApiError::unauthorized("invalid username or password"));
    }
    let token = make_token(
        &state.settings.secret_key,
        &u.username,
        &u.role,
        TOKEN_TTL_SECS,
    );
    Ok(Json(json!({
        "token": token,
        "auth_enabled": true,
        "user": {"username": u.username, "role": u.role}
    })))
}

pub async fn me(State(state): State<Arc<AppState>>, req: Request) -> Json<Value> {
    if !state.settings.auth_enabled {
        return Json(
            json!({"auth_enabled": false, "authenticated": true, "username": "local", "role": "admin"}),
        );
    }
    let ctx = req.extensions().get::<AuthCtx>();
    match ctx {
        Some(c) => Json(
            json!({"auth_enabled": true, "authenticated": true, "username": c.username, "role": c.role}),
        ),
        None => Json(
            json!({"auth_enabled": true, "authenticated": false, "username": null, "role": null}),
        ),
    }
}

pub async fn list_users(State(state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    let users = sqlx::query_as::<_, UserRow>("SELECT * FROM users ORDER BY created_at ASC")
        .fetch_all(&state.pool)
        .await
        .map_err(super::db_err)?;
    let list: Vec<Value> = users
        .iter()
        .map(|u| json!({"id": u.id, "username": u.username, "role": u.role, "disabled": u.disabled != 0, "created_at": u.created_at}))
        .collect();
    Ok(Json(json!({"users": list})))
}

#[derive(Deserialize)]
pub struct UserCreate {
    pub username: String,
    pub password: String,
    #[serde(default = "default_role")]
    pub role: String,
}

fn default_role() -> String {
    "operator".into()
}

pub async fn create_user(
    State(state): State<Arc<AppState>>,
    Json(req): Json<UserCreate>,
) -> ApiResult<Json<Value>> {
    if !["admin", "operator", "viewer"].contains(&req.role.as_str()) {
        return Err(ApiError::bad_request(
            "role must be admin, operator or viewer",
        ));
    }
    if req.username.trim().len() < 2 || req.password.len() < 4 {
        return Err(ApiError::bad_request(
            "username must be >=2 chars and password >=4 chars",
        ));
    }
    let exists: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE username = ?")
        .bind(&req.username)
        .fetch_one(&state.pool)
        .await
        .map_err(super::db_err)?;
    if exists > 0 {
        return Err(ApiError::conflict("username already exists"));
    }
    let id = new_id("user");
    sqlx::query("INSERT INTO users(id, username, password_hash, role, disabled, created_at) VALUES(?, ?, ?, ?, 0, ?)")
        .bind(&id)
        .bind(&req.username)
        .bind(hash_password(&req.password))
        .bind(&req.role)
        .bind(now_iso())
        .execute(&state.pool)
        .await
        .map_err(super::db_err)?;
    audit(
        &state.pool,
        "admin",
        "user.create",
        "user",
        &id,
        json!({"username": req.username, "role": req.role}),
    )
    .await;
    Ok(Json(
        json!({"id": id, "username": req.username, "role": req.role}),
    ))
}

pub async fn delete_user(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> ApiResult<Json<Value>> {
    let users = sqlx::query_as::<_, UserRow>("SELECT * FROM users WHERE id = ?")
        .bind(&id)
        .fetch_optional(&state.pool)
        .await
        .map_err(super::db_err)?;
    let Some(u) = users else {
        return Err(ApiError::not_found("user not found"));
    };
    if u.role == "admin" {
        let admins: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE role='admin' AND disabled=0")
                .fetch_one(&state.pool)
                .await
                .map_err(super::db_err)?;
        if admins <= 1 {
            return Err(ApiError::bad_request("cannot delete the last admin"));
        }
    }
    sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(&id)
        .execute(&state.pool)
        .await
        .map_err(super::db_err)?;
    Ok(Json(json!({"deleted": id})))
}

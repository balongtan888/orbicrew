//! Global UI state stored in a thread-local (WASM is single-threaded).

use serde_json::Value;
use std::cell::RefCell;

pub const TOKEN_KEY: &str = "orbicrew_token";

#[derive(Default)]
pub struct AppState {
    pub token: String,
    pub connected: bool,
    pub route: String,
    pub me: Value,
    pub detail_task_id: Option<String>,
    pub detail_task: Option<Value>,
    pub detail_events: Vec<Value>,
    pub detail_after_id: i64,
    pub tasks_cache: Vec<Value>,
    pub task_filter: String,
    pub show_agent_form: bool,
    pub edit_agent_id: Option<String>,
    pub agents_cache: Vec<Value>,
    pub adapters_cache: Vec<Value>,
    pub approvals_cache: Vec<Value>,
    pub ws_started: bool,
}

thread_local! {
    static STATE: RefCell<AppState> = RefCell::new(AppState::default());
}

pub fn with<R>(f: impl FnOnce(&mut AppState) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

pub fn token() -> String {
    with(|s| s.token.clone())
}

pub fn load_token() {
    if let Some(storage) = crate::dom::window().local_storage().ok().flatten() {
        if let Ok(Some(t)) = storage.get_item(TOKEN_KEY) {
            with(|s| s.token = t);
        }
    }
}

pub fn save_token(t: &str) {
    if let Some(storage) = crate::dom::window().local_storage().ok().flatten() {
        let _ = storage.set_item(TOKEN_KEY, t);
    }
}

pub fn set_token(t: &str) {
    with(|s| s.token = t.to_string());
    save_token(t);
}

pub fn clear_token() {
    with(|s| s.token.clear());
    if let Some(storage) = crate::dom::window().local_storage().ok().flatten() {
        let _ = storage.remove_item(TOKEN_KEY);
    }
}

pub fn role() -> String {
    with(|s| {
        s.me.pointer("/role")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    })
}

pub fn username() -> String {
    with(|s| {
        s.me.pointer("/username")
            .and_then(|v| v.as_str())
            .unwrap_or("local")
            .to_string()
    })
}

pub fn auth_enabled() -> bool {
    with(|s| {
        s.me.pointer("/auth_enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    })
}

//! Hash router, sidebar rendering and live-event driven refresh scheduling.

use serde_json::Value;
use std::cell::Cell;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

use crate::dom;

thread_local! {
    static REFRESH_TIMER: Cell<Option<i32>> = const { Cell::new(None) };
    static STARTED: Cell<bool> = const { Cell::new(false) };
}

const NAV: &[(&str, &str, &str)] = &[
    ("#/dashboard", "总览", "▦"),
    ("#/tasks", "任务", "☰"),
    ("#/tasks/new", "新建任务", "＋"),
    ("#/agents", "智能体", "⬡"),
    ("#/monitor", "监控", "◉"),
    ("#/approvals", "审批", "✓"),
    ("#/settings", "设置", "⚙"),
];

pub fn start() {
    if STARTED.with(|s| s.replace(true)) {
        route();
        return;
    }
    let on_hash = Closure::<dyn FnMut()>::new(move || {
        route();
    });
    let _ = dom::window()
        .add_event_listener_with_callback("hashchange", on_hash.as_ref().unchecked_ref());
    on_hash.forget();

    let tick = Closure::<dyn FnMut()>::new(move || {
        tick_refresh();
    });
    let _ = dom::window().set_interval_with_callback_and_timeout_and_arguments_0(
        tick.as_ref().unchecked_ref(),
        10000,
    );
    tick.forget();

    route();
}

pub fn current_route() -> String {
    crate::state::with(|s| s.route.clone())
}

pub fn render_sidebar() {
    let route = current_route();
    let connected = crate::state::with(|s| s.connected);
    let version = crate::dom::esc(env!("CARGO_PKG_VERSION"));
    let mut items = String::new();
    for (href, label, icon) in NAV {
        let target = href.trim_start_matches('#');
        let active = if target == "/tasks" {
            route == "/tasks" || (route.starts_with("/tasks/") && route != "/tasks/new")
        } else {
            route == target
        };
        items.push_str(&format!(
            r##"<a href="{href}" class="nav-item{}"><span class="nav-ico">{icon}</span><span>{label}</span></a>"##,
            if active { " active" } else { "" }
        ));
    }
    let user = dom::esc(&crate::state::username());
    let role = dom::esc(&crate::state::role());
    let logout_btn = if crate::state::auth_enabled() {
        format!(
            r#"<div class="sidebar-user"><div><div class="su-name">{user}</div><div class="su-role">{role}</div></div><button class="btn btn-xs" data-action="logout">退出</button></div>"#
        )
    } else {
        String::new()
    };
    let html = format!(
        r##"<div class="brand"><div class="logo">◈</div><div><div class="brand-name">OrbiCrew</div><div class="brand-sub">Universal Agent Workbench</div></div></div>
<nav class="nav">{items}</nav>
<div class="sidebar-foot">
  {logout_btn}
  <div class="ws-row"><span class="ws-dot {}"></span><span>{}</span></div>
  <div class="ver">v{version} · Rust / WebAssembly</div>
</div>"##,
        if connected { "on" } else { "off" },
        if connected {
            "实时连接正常"
        } else {
            "实时连接断开，重连中…"
        }
    );
    dom::set_html("sidebar", &html);
}

pub fn route() {
    let loc = dom::window().location();
    let raw = loc.hash().unwrap_or_default();
    let hash = if raw.is_empty() || raw == "#" || raw == "#/" {
        "#/dashboard".to_string()
    } else {
        raw
    };
    let path = hash
        .trim_start_matches('#')
        .trim_start_matches('/')
        .to_string();
    let clean = path.split('?').next().unwrap_or("").to_string();
    let segs: Vec<&str> = clean.split('/').filter(|s| !s.is_empty()).collect();
    crate::state::with(|s| s.route = format!("/{clean}"));
    render_sidebar();

    match segs.as_slice() {
        [] | ["dashboard"] => spawn_local(crate::pages::dashboard::load()),
        ["tasks"] => spawn_local(crate::pages::tasks::load()),
        ["tasks", "new"] => spawn_local(crate::pages::new_task::load()),
        ["tasks", id] => {
            let id = id.to_string();
            spawn_local(crate::pages::task_detail::load(id));
        }
        ["agents"] => spawn_local(crate::pages::agents::load()),
        ["monitor"] => spawn_local(crate::pages::monitor::load()),
        ["approvals"] => spawn_local(crate::pages::approvals::load()),
        ["settings"] => spawn_local(crate::pages::settings::load()),
        _ => {
            dom::set_html(
                "view",
                r##"<div class="empty"><div class="empty-ico">◌</div><h3>页面不存在</h3><p>请从左侧导航重新进入。</p><a class="btn" href="#/dashboard">返回总览</a></div>"##,
            );
        }
    }
}

/// Re-fetch and re-render whatever page is currently visible.
pub fn refresh_current() {
    let route = current_route();
    let segs: Vec<&str> = route
        .trim_start_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    match segs.as_slice() {
        [] | ["dashboard"] => spawn_local(crate::pages::dashboard::load()),
        ["tasks"] => spawn_local(crate::pages::tasks::load()),
        ["tasks", "new"] => spawn_local(crate::pages::new_task::load()),
        ["tasks", id] => {
            let id = id.to_string();
            spawn_local(crate::pages::task_detail::load(id));
        }
        ["agents"] => spawn_local(crate::pages::agents::load()),
        ["monitor"] => spawn_local(crate::pages::monitor::load()),
        ["approvals"] => spawn_local(crate::pages::approvals::load()),
        ["settings"] => spawn_local(crate::pages::settings::load()),
        _ => {}
    }
}

fn tick_refresh() {
    let route = current_route();
    if route == "/dashboard" || route == "/monitor" {
        refresh_current();
    } else if let Some(id) = route.strip_prefix("/tasks/") {
        if !id.is_empty() && id != "new" {
            let running = crate::state::with(|s| {
                s.detail_task
                    .as_ref()
                    .map(|t| {
                        matches!(
                            t.get("status").and_then(|v| v.as_str()).unwrap_or(""),
                            "running" | "pending" | "waiting_approval" | "paused"
                        )
                    })
                    .unwrap_or(true)
            });
            if running {
                refresh_current();
            }
        }
    }
}

/// Called from the WebSocket message handler with each `event` payload.
pub fn on_live_event(ev: &Value) {
    let route = current_route();
    let ev_task = ev.get("task_id").and_then(|t| t.as_str()).unwrap_or("");
    if let Some(id) = route.strip_prefix("/tasks/") {
        if !id.is_empty() && id != "new" && id == ev_task {
            schedule_refresh();
        }
    } else if matches!(
        route.as_str(),
        "/tasks" | "/dashboard" | "/monitor" | "/approvals"
    ) {
        schedule_refresh();
    }
}

pub fn schedule_refresh() {
    REFRESH_TIMER.with(|timer| {
        if timer.get().is_some() {
            return;
        }
        let cb = Closure::once_into_js(|| {
            REFRESH_TIMER.with(|t| t.set(None));
            crate::router::refresh_current();
        });
        let id = dom::window()
            .set_timeout_with_callback_and_timeout_and_arguments_0(cb.unchecked_ref(), 200)
            .unwrap_or(0);
        timer.set(Some(id));
    });
}

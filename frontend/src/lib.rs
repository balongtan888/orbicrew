//! OrbiCrew workbench frontend — pure Rust compiled to WebAssembly.
//!
//! - No npm, no JS framework: DOM is rendered with hand-written HTML templates
//!   from Rust, SVG workflow DAGs are generated in Rust, and all API calls go
//!   through a small fetch wrapper around web-sys.
//! - Entry point: `start()` (wasm-bindgen start), which boots the shell,
//!   checks auth, opens the WebSocket and starts the hash router.

mod api;
mod dag;
mod dom;
mod pages;
mod router;
mod state;
mod ws;

use serde_json::json;
use std::cell::Cell;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

thread_local! {
    static HANDLERS_INSTALLED: Cell<bool> = const { Cell::new(false) };
}

const SHELL: &str = r#"<div class="shell"><aside id="sidebar" class="sidebar"></aside><main id="view" class="view"><div class="boot"><span class="spinner"></span>加载 OrbiCrew…</div></main></div>"#;

#[wasm_bindgen(start)]
pub fn start() {
    std::panic::set_hook(Box::new(|info| {
        web_sys::console::error_1(&JsValue::from_str(&format!("OrbiCrew panic: {info}")));
    }));
    state::load_token();
    spawn_local(async {
        dom::set_html("app", SHELL);
        install_handlers();
        boot_after_auth().await;
    });
}

/// Check auth state, then either show the login page or boot the workbench.
pub async fn boot_after_auth() {
    match api::get("/api/auth/me").await {
        Ok(me) => {
            let auth_enabled = me
                .get("auth_enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let authenticated = me
                .get("authenticated")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if auth_enabled && !authenticated {
                pages::login::show(None);
                return;
            }
            state::with(|s| s.me = me);
            dom::set_html("app", SHELL);
            let first = state::with(|s| {
                let was = s.ws_started;
                s.ws_started = true;
                !was
            });
            if first {
                ws::connect();
            }
            router::start();
        }
        Err(e) => {
            if e == "UNAUTHORIZED" {
                pages::login::show(None);
            } else {
                dom::set_html(
                    "app",
                    &format!(
                        r#"<div class="login-wrap"><div class="login-card"><div class="alert alert-error">⚠ 无法连接后端：{}</div><button class="btn btn-primary" data-action="reload">重试</button></div></div>"#,
                        dom::esc(&e)
                    ),
                );
            }
        }
    }
}

pub fn toast(msg: &str, kind: &str) {
    let Some(container) = dom::by_id("toasts") else {
        return;
    };
    let doc = dom::document();
    let Ok(el) = doc.create_element("div") else {
        return;
    };
    el.set_class_name(&format!("toast toast-{kind}"));
    el.set_text_content(Some(msg));
    let _ = container.append_child(&el);
    let el2 = el.clone();
    let cb = Closure::once_into_js(move || {
        if let Some(parent) = el2.parent_node() {
            let _ = parent.remove_child(&el2);
        }
    });
    let _ = dom::window()
        .set_timeout_with_callback_and_timeout_and_arguments_0(cb.unchecked_ref(), 4500);
}

fn install_handlers() {
    if HANDLERS_INSTALLED.with(|c| c.replace(true)) {
        return;
    }
    let doc = dom::document();

    let click = Closure::<dyn FnMut(web_sys::MouseEvent)>::new(move |e: web_sys::MouseEvent| {
        let Some(target) = e.target() else { return };
        let Ok(el) = target.dyn_into::<web_sys::Element>() else {
            return;
        };
        let Some(action_el) = el.closest("[data-action]").ok().flatten() else {
            return;
        };
        let action = dom::attr(&action_el, "data-action");
        e.prevent_default();
        handle_action(&action, &action_el);
    });
    let _ = doc.add_event_listener_with_callback("click", click.as_ref().unchecked_ref());
    click.forget();

    let change = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
        let Some(target) = e.target() else { return };
        let Ok(el) = target.dyn_into::<web_sys::Element>() else {
            return;
        };
        let Some(action_el) = el.closest("[data-onchange]").ok().flatten() else {
            return;
        };
        let action = dom::attr(&action_el, "data-onchange");
        handle_change(&action, &action_el);
    });
    let _ = doc.add_event_listener_with_callback("change", change.as_ref().unchecked_ref());
    change.forget();

    let keydown =
        Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(move |e: web_sys::KeyboardEvent| {
            if e.key() == "Enter" {
                if let Some(target) = e.target() {
                    if let Ok(el) = target.dyn_into::<web_sys::Element>() {
                        let id = el.id();
                        if id == "login-pass" || id == "login-user" {
                            handle_action("login-submit", &el);
                        } else if id == "nt-prompt" && (e.ctrl_key() || e.meta_key()) {
                            handle_action("submit-task", &el);
                        }
                    }
                }
            }
        });
    let _ = doc.add_event_listener_with_callback("keydown", keydown.as_ref().unchecked_ref());
    keydown.forget();
}

fn handle_change(action: &str, el: &web_sys::Element) {
    match action {
        "task-filter" => {
            let v = el
                .dyn_ref::<web_sys::HtmlSelectElement>()
                .map(|s| s.value())
                .unwrap_or_default();
            state::with(|s| s.task_filter = v);
            pages::tasks::render();
        }
        "adapter-select" => {
            let v = el
                .dyn_ref::<web_sys::HtmlSelectElement>()
                .map(|s| s.value())
                .unwrap_or_default();
            dom::set_value("af-config", pages::agents::adapter_template(&v));
        }
        _ => {}
    }
}

fn confirm(msg: &str) -> bool {
    dom::window().confirm_with_message(msg).unwrap_or(false)
}

fn toggles_icon(kind: &str) -> &'static str {
    match kind {
        "ok" => "ok",
        "error" => "error",
        _ => "info",
    }
}

fn handle_action(action: &str, el: &web_sys::Element) {
    let id = dom::attr(el, "data-id");
    match action {
        "reload" => {
            let _ = dom::window().location().reload();
        }
        "logout" => {
            state::clear_token();
            let _ = dom::window().location().reload();
        }
        "refresh" => router::refresh_current(),
        "login-submit" => spawn_local(pages::login::submit()),
        "submit-task" => spawn_local(pages::new_task::submit()),
        "plan-preview" => spawn_local(pages::new_task::preview()),
        "fill-prompt" => {
            let text = dom::attr(el, "data-text");
            dom::set_value("nt-prompt", &text);
            toast(
                "已填入示例任务，可点击「生成执行计划」预览或直接创建",
                toggles_icon("info"),
            );
        }
        "reset-task" => spawn_local(pages::new_task::load()),
        "task-cancel" => {
            let id2 = id.clone();
            spawn_local(async move {
                match api::post(&format!("/api/tasks/{id2}/cancel"), json!({})).await {
                    Ok(_) => {
                        toast("已请求取消任务", "ok");
                        router::refresh_current();
                    }
                    Err(e) => toast(&format!("取消失败：{e}"), "error"),
                }
            });
        }
        "task-pause" => {
            let id2 = id.clone();
            spawn_local(async move {
                match api::post(&format!("/api/tasks/{id2}/pause"), json!({})).await {
                    Ok(_) => {
                        toast("任务已暂停", "ok");
                        router::refresh_current();
                    }
                    Err(e) => toast(&format!("暂停失败：{e}"), "error"),
                }
            });
        }
        "task-resume" => {
            let id2 = id.clone();
            spawn_local(async move {
                match api::post(&format!("/api/tasks/{id2}/resume"), json!({})).await {
                    Ok(_) => {
                        toast("任务已继续", "ok");
                        router::refresh_current();
                    }
                    Err(e) => toast(&format!("继续失败：{e}"), "error"),
                }
            });
        }
        "task-retry" => {
            let id2 = id.clone();
            spawn_local(async move {
                match api::post(&format!("/api/tasks/{id2}/retry"), json!({})).await {
                    Ok(_) => {
                        toast("任务已重新入队", "ok");
                        router::refresh_current();
                    }
                    Err(e) => toast(&format!("重试失败：{e}"), "error"),
                }
            });
        }
        "task-delete" => {
            if !confirm("确认删除该任务及其事件/执行记录？此操作不可恢复。")
            {
                return;
            }
            let id2 = id.clone();
            spawn_local(async move {
                match api::delete(&format!("/api/tasks/{id2}")).await {
                    Ok(_) => {
                        toast("任务已删除", "ok");
                        let route = router::current_route();
                        if route.starts_with("/tasks/") && route != "/tasks/new" {
                            let _ = dom::window().location().set_hash("#/tasks");
                        } else {
                            router::refresh_current();
                        }
                    }
                    Err(e) => toast(&format!("删除失败：{e}"), "error"),
                }
            });
        }
        "task-approve" | "task-reject" => {
            let id2 = id.clone();
            let approve = action == "task-approve";
            spawn_local(async move {
                let path = if approve {
                    format!("/api/tasks/{id2}/approve")
                } else {
                    format!("/api/tasks/{id2}/reject")
                };
                match api::post(&path, json!({})).await {
                    Ok(_) => {
                        toast(
                            if approve {
                                "已批准，任务进入调度队列"
                            } else {
                                "已拒绝，任务已取消"
                            },
                            "ok",
                        );
                        router::refresh_current();
                    }
                    Err(e) => toast(&format!("操作失败：{e}"), "error"),
                }
            });
        }
        "task-reassign" => {
            let agent_id = dom::select_val("reassign-agent");
            if agent_id.is_empty() {
                toast("请先选择智能体", "error");
                return;
            }
            let id2 = id.clone();
            spawn_local(async move {
                match api::post(
                    &format!("/api/tasks/{id2}/reassign"),
                    json!({"agent_id": agent_id}),
                )
                .await
                {
                    Ok(_) => {
                        toast("已重新指派并重新入队", "ok");
                        router::refresh_current();
                    }
                    Err(e) => toast(&format!("重新指派失败：{e}"), "error"),
                }
            });
        }
        "agent-new" => {
            state::with(|s| {
                s.show_agent_form = true;
                s.edit_agent_id = None;
            });
            pages::agents::render();
            scroll_to_form();
        }
        "agent-edit" => {
            state::with(|s| {
                s.show_agent_form = true;
                s.edit_agent_id = Some(id.clone());
            });
            pages::agents::render();
            scroll_to_form();
        }
        "agent-form-cancel" => {
            state::with(|s| {
                s.show_agent_form = false;
                s.edit_agent_id = None;
            });
            pages::agents::render();
        }
        "agent-save" => {
            let el2 = el.clone();
            spawn_local(async move {
                pages::agents::save(&el2).await;
            });
        }
        "agent-test" => {
            let id2 = id.clone();
            spawn_local(async move {
                match api::post(&format!("/api/agents/{id2}/test-connection"), json!({})).await {
                    Ok(v) => {
                        let health = v
                            .get("health")
                            .and_then(|x| x.as_str())
                            .unwrap_or("unknown")
                            .to_string();
                        let detail = v
                            .pointer("/auth/detail")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string();
                        let installed = v
                            .pointer("/auth/installed")
                            .and_then(|x| x.as_bool())
                            .unwrap_or(false);
                        let ok = installed && health == "healthy";
                        toast(
                            &format!("连接测试 · {}：{}", pages::status_label(&health), detail),
                            if ok { "ok" } else { "info" },
                        );
                        router::refresh_current();
                    }
                    Err(e) => toast(&format!("测试连接失败：{e}"), "error"),
                }
            });
        }
        "agent-discover" => {
            let id2 = id.clone();
            spawn_local(async move {
                match api::post(&format!("/api/agents/{id2}/discover"), json!({})).await {
                    Ok(v) => {
                        let d = v
                            .get("discovered")
                            .and_then(|x| x.as_array())
                            .cloned()
                            .unwrap_or_default();
                        let added = v.get("added").and_then(|x| x.as_i64()).unwrap_or(0);
                        toast(
                            &format!("能力发现完成：共 {} 项，新增 {} 项", d.len(), added),
                            "ok",
                        );
                        router::refresh_current();
                    }
                    Err(e) => toast(&format!("发现能力失败：{e}"), "error"),
                }
            });
        }
        "agent-toggle" => {
            let was_enabled = dom::attr(el, "data-enabled") == "true";
            let id2 = id.clone();
            spawn_local(async move {
                match api::patch(
                    &format!("/api/agents/{id2}"),
                    json!({"enabled": !was_enabled}),
                )
                .await
                {
                    Ok(_) => {
                        toast(
                            if was_enabled {
                                "智能体已禁用"
                            } else {
                                "智能体已启用"
                            },
                            "ok",
                        );
                        router::refresh_current();
                    }
                    Err(e) => toast(&format!("操作失败：{e}"), "error"),
                }
            });
        }
        "agent-delete" => {
            if !confirm("确认删除该智能体？历史任务记录会保留，但无法再被调度。")
            {
                return;
            }
            let id2 = id.clone();
            spawn_local(async move {
                match api::delete(&format!("/api/agents/{id2}")).await {
                    Ok(_) => {
                        toast("智能体已删除", "ok");
                        router::refresh_current();
                    }
                    Err(e) => toast(&format!("删除失败：{e}"), "error"),
                }
            });
        }
        "approval-approve" | "approval-reject" => {
            let id2 = id.clone();
            let approve = action == "approval-approve";
            spawn_local(async move {
                let path = if approve {
                    format!("/api/approvals/{id2}/approve")
                } else {
                    format!("/api/approvals/{id2}/reject")
                };
                match api::post(&path, json!({})).await {
                    Ok(_) => {
                        toast(if approve { "已批准" } else { "已拒绝" }, "ok");
                        router::refresh_current();
                    }
                    Err(e) => toast(&format!("操作失败：{e}"), "error"),
                }
            });
        }
        "settings-save" => spawn_local(pages::settings::save()),
        "user-create" => spawn_local(pages::settings::create_user()),
        "user-delete" => {
            if !confirm("确认删除该用户？") {
                return;
            }
            let id2 = id.clone();
            spawn_local(async move {
                match api::delete(&format!("/api/users/{id2}")).await {
                    Ok(_) => {
                        toast("用户已删除", "ok");
                        router::refresh_current();
                    }
                    Err(e) => toast(&format!("删除失败：{e}"), "error"),
                }
            });
        }
        _ => {}
    }
}

fn scroll_to_form() {
    if let Some(form) = dom::by_id("agent-form-card") {
        form.scroll_into_view();
    }
}

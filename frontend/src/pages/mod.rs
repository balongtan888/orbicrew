//! Page modules rendering into `#view`.

pub mod agents;
pub mod approvals;
pub mod dashboard;
pub mod login;
pub mod monitor;
pub mod new_task;
pub mod settings;
pub mod task_detail;
pub mod tasks;

use crate::dom::esc;
use serde_json::Value;

pub fn page_header(title: &str, subtitle: &str, actions: &str) -> String {
    format!(
        r#"<div class="page-head"><div><h1>{}</h1><p class="sub">{}</p></div><div class="head-actions">{}</div></div>"#,
        esc(title),
        esc(subtitle),
        actions
    )
}

pub fn loading() -> String {
    r#"<div class="boot"><span class="spinner"></span>加载中…</div>"#.to_string()
}

pub fn error_box(msg: &str) -> String {
    format!(r#"<div class="alert alert-error">⚠ {}</div>"#, esc(msg))
}

pub fn empty_state(icon: &str, title: &str, hint: &str) -> String {
    format!(
        r#"<div class="empty"><div class="empty-ico">{icon}</div><h3>{}</h3><p>{}</p></div>"#,
        esc(title),
        esc(hint)
    )
}

pub fn status_badge(status: &str) -> String {
    format!(
        r#"<span class="badge st-{}">{}</span>"#,
        esc(status),
        esc(&status_label(status))
    )
}

pub fn chips(items: &[String]) -> String {
    items
        .iter()
        .filter(|c| !c.is_empty())
        .map(|c| format!(r#"<span class="chip">{}</span>"#, esc(c)))
        .collect::<Vec<_>>()
        .join("")
}

pub fn str_list(v: Option<&Value>) -> Vec<String> {
    v.and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|i| i.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

pub fn mode_label(mode: &str) -> &'static str {
    match mode {
        "manual" => "手动指定",
        "auto" => "自动路由",
        "workflow" => "工作流",
        other => {
            let _ = other;
            "任务"
        }
    }
}

pub fn status_label(s: &str) -> String {
    match s {
        "pending" => "待调度",
        "waiting_approval" => "待审批",
        "running" => "运行中",
        "paused" => "已暂停",
        "completed" => "已完成",
        "failed" => "失败",
        "cancelled" => "已取消",
        "skipped" => "已跳过",
        "online" => "在线",
        "busy" => "忙碌",
        "unknown" => "状态未知",
        "error" => "异常",
        "disabled" => "已禁用",
        "healthy" => "健康",
        "unhealthy" => "不可用",
        other => return other.to_string(),
    }
    .to_string()
}

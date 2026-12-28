//! Tasks list page.

use crate::dom::{esc, fmt_rel, set_html};
use crate::pages::{chips, error_box, loading, mode_label, page_header, status_badge, str_list};
use crate::router::current_route;
use serde_json::Value;

const FILTERS: &[(&str, &str)] = &[
    ("", "全部状态"),
    ("pending", "待调度"),
    ("running", "运行中"),
    ("paused", "已暂停"),
    ("waiting_approval", "待审批"),
    ("completed", "已完成"),
    ("failed", "失败"),
    ("cancelled", "已取消"),
];

pub async fn load() {
    if current_route() != "/tasks" {
        return;
    }
    let head = page_header(
        "任务中心",
        "所有已发布任务的调度状态、路由结果与执行结果",
        r##"<button class="btn" data-action="refresh">刷新</button><a class="btn btn-primary" href="#/tasks/new">＋ 新建任务</a>"##,
    );
    if crate::dom::by_id("tasks-root").is_none() {
        set_html(
            "view",
            &format!("{head}<div id=\"tasks-root\">{}</div>", loading()),
        );
    }
    match crate::api::get("/api/tasks?limit=500").await {
        Ok(v) => {
            let tasks = v
                .get("tasks")
                .and_then(|t| t.as_array())
                .cloned()
                .unwrap_or_default();
            crate::state::with(|s| s.tasks_cache = tasks);
            render();
        }
        Err(e) => {
            if current_route() == "/tasks" {
                set_html("view", &format!("{head}{}", error_box(&e)));
            }
        }
    }
}

pub fn render() {
    if current_route() != "/tasks" {
        return;
    }
    let (tasks, filter) = crate::state::with(|s| (s.tasks_cache.clone(), s.task_filter.clone()));
    let options: String = FILTERS
        .iter()
        .map(|(val, label)| {
            format!(
                r#"<option value="{val}"{}>{label}</option>"#,
                if *val == filter { " selected" } else { "" }
            )
        })
        .collect();
    let filtered: Vec<&Value> = tasks
        .iter()
        .filter(|t| {
            filter.is_empty() || t.get("status").and_then(|s| s.as_str()) == Some(filter.as_str())
        })
        .collect();

    let body = if filtered.is_empty() {
        crate::pages::empty_state(
            "☰",
            if tasks.is_empty() {
                "还没有任务"
            } else {
                "没有符合筛选条件的任务"
            },
            "点击右上角「新建任务」，体验手动调度、自动路由与多 Agent 协作。",
        )
    } else {
        let rows: String = filtered
            .iter()
            .map(|t| task_row(t))
            .collect::<Vec<_>>()
            .join("");
        format!(
            r#"<div class="table-wrap"><table class="table"><thead><tr><th>任务</th><th>状态</th><th>智能体</th><th>执行进度</th><th>创建时间</th><th class="ta-r">操作</th></tr></thead><tbody>{rows}</tbody></table></div>"#
        )
    };

    let html = format!(
        r##"<div class="toolbar">
  <div class="hint">共 {} 个任务{}</div>
  <div class="toolbar-right"><label class="toolbar-label">筛选</label><select id="task-filter" data-onchange="task-filter" class="select-sm">{options}</select></div>
</div>
<div class="card card-flush">{body}</div>"##,
        tasks.len(),
        if filter.is_empty() {
            String::new()
        } else {
            format!("，当前筛选 {} 个", filtered.len())
        }
    );
    set_html("tasks-root", &html);
}

fn task_row(t: &Value) -> String {
    let id = t.get("id").and_then(|v| v.as_str()).unwrap_or("");
    let title = t
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("(无标题)");
    let status = t.get("status").and_then(|v| v.as_str()).unwrap_or("");
    let mode = t.get("mode").and_then(|v| v.as_str()).unwrap_or("");
    let agent = t
        .get("agent_name")
        .and_then(|v| v.as_str())
        .unwrap_or("自动路由");
    let attempt = t.get("attempt").and_then(|v| v.as_i64()).unwrap_or(0);
    let max_retries = t.get("max_retries").and_then(|v| v.as_i64()).unwrap_or(0);
    let created = t.get("created_at").and_then(|v| v.as_str()).unwrap_or("");
    let caps = str_list(t.get("required_capabilities"));
    let caps_html = if caps.is_empty() {
        String::new()
    } else {
        chips(&caps)
    };

    let mut actions = format!(r##"<a class="btn btn-sm" href="#/tasks/{id}">详情</a>"##);
    match status {
        "pending" | "running" => {
            actions.push_str(&format!(r##"<button class="btn btn-sm" data-action="task-pause" data-id="{id}">暂停</button><button class="btn btn-sm btn-danger-ghost" data-action="task-cancel" data-id="{id}">取消</button>"##));
        }
        "paused" => {
            actions.push_str(&format!(r##"<button class="btn btn-sm btn-primary-ghost" data-action="task-resume" data-id="{id}">继续</button><button class="btn btn-sm btn-danger-ghost" data-action="task-cancel" data-id="{id}">取消</button>"##));
        }
        "waiting_approval" => {
            actions.push_str(&format!(r##"<button class="btn btn-sm btn-primary-ghost" data-action="task-approve" data-id="{id}">批准</button><button class="btn btn-sm btn-danger-ghost" data-action="task-reject" data-id="{id}">拒绝</button>"##));
        }
        "failed" | "cancelled" => {
            actions.push_str(&format!(r##"<button class="btn btn-sm btn-primary-ghost" data-action="task-retry" data-id="{id}">重试</button><button class="btn btn-sm btn-danger-ghost" data-action="task-delete" data-id="{id}">删除</button>"##));
        }
        "completed" => {
            actions.push_str(&format!(r##"<button class="btn btn-sm btn-danger-ghost" data-action="task-delete" data-id="{id}">删除</button>"##));
        }
        _ => {}
    }

    format!(
        r##"<tr>
  <td><div class="t-title-cell"><a class="t-title" href="#/tasks/{id}">{}</a><div class="t-sub"><span class="chip chip-mode">{}</span>{caps_html}</div></div></td>
  <td>{}</td>
  <td><span class="mono-sm">{}</span></td>
  <td><span class="mono-sm">{attempt}</span><span class="muted"> / {max_retries} 次重试 · 第 {attempt} 次尝试</span></td>
  <td><span title="{}">{}</span></td>
  <td class="ta-r"><div class="row-actions">{actions}</div></td>
</tr>"##,
        esc(title),
        mode_label(mode),
        status_badge(status),
        esc(agent),
        crate::dom::fmt_ts(created),
        fmt_rel(created),
    )
}

//! Approvals page: pending & decided approvals with approve/reject actions.

use crate::dom::{esc, fmt_ts, set_html};
use crate::pages::{empty_state, error_box, loading, page_header, status_badge};
use crate::router::current_route;
use serde_json::Value;

pub async fn load() {
    if current_route() != "/approvals" {
        return;
    }
    let head = page_header(
        "审批中心",
        "需要人工确认后才能进入调度队列的任务",
        r##"<button class="btn" data-action="refresh">刷新</button>"##,
    );
    if crate::dom::by_id("approvals-root").is_none() {
        set_html(
            "view",
            &format!("{head}<div id=\"approvals-root\">{}</div>", loading()),
        );
    }
    match crate::api::get("/api/approvals").await {
        Ok(v) => {
            let list = v
                .get("approvals")
                .and_then(|a| a.as_array())
                .cloned()
                .unwrap_or_default();
            crate::state::with(|s| s.approvals_cache = list);
            render();
        }
        Err(e) => {
            if current_route() == "/approvals" {
                set_html("view", &format!("{head}{}", error_box(&e)));
            }
        }
    }
}

pub fn render() {
    if current_route() != "/approvals" {
        return;
    }
    let list = crate::state::with(|s| s.approvals_cache.clone());
    let mut pending: Vec<&Value> = list
        .iter()
        .filter(|a| a.get("status").and_then(|v| v.as_str()) == Some("pending"))
        .collect();
    let mut decided: Vec<&Value> = list
        .iter()
        .filter(|a| a.get("status").and_then(|v| v.as_str()) != Some("pending"))
        .collect();
    pending.sort_by(|a, b| {
        b.get("created_at")
            .and_then(|v| v.as_str())
            .cmp(&a.get("created_at").and_then(|v| v.as_str()))
    });
    decided.sort_by(|a, b| {
        b.get("created_at")
            .and_then(|v| v.as_str())
            .cmp(&a.get("created_at").and_then(|v| v.as_str()))
    });

    let pending_html = if pending.is_empty() {
        empty_state(
            "✓",
            "没有待处理的审批",
            "当任务勾选「需要人工审批」时，会出现在这里等待确认。",
        )
    } else {
        pending
            .iter()
            .map(|a| approval_card(a, true))
            .collect::<Vec<_>>()
            .join("")
    };
    let decided_html = if decided.is_empty() {
        String::new()
    } else {
        format!(
            r#"<div class="section-title">已处理（{}）</div>{}"#,
            decided.len(),
            decided
                .iter()
                .map(|a| approval_card(a, false))
                .collect::<Vec<_>>()
                .join("")
        )
    };

    let html = format!(
        r##"<div class="approvals-list"><div class="section-title">待处理（{}）</div>{pending_html}{decided_html}</div>"##,
        pending.len()
    );
    set_html("approvals-root", &html);
}

fn approval_card(a: &Value, pending: bool) -> String {
    let id = a.get("id").and_then(|v| v.as_str()).unwrap_or("");
    let task_id = a.get("task_id").and_then(|v| v.as_str()).unwrap_or("");
    let title = a.get("title").and_then(|v| v.as_str()).unwrap_or("");
    let desc = a.get("description").and_then(|v| v.as_str()).unwrap_or("");
    let status = a.get("status").and_then(|v| v.as_str()).unwrap_or("");
    let created = a.get("created_at").and_then(|v| v.as_str()).unwrap_or("");
    let payload = a
        .get("payload")
        .map(|p| serde_json::to_string_pretty(p).unwrap_or_default())
        .unwrap_or_default();
    let decided_by = a.get("decided_by").and_then(|v| v.as_str()).unwrap_or("");
    let decided_at = a.get("decided_at").and_then(|v| v.as_str()).unwrap_or("");
    let note = a.get("note").and_then(|v| v.as_str()).unwrap_or("");

    let actions = if pending {
        format!(
            r##"<button class="btn btn-primary" data-action="approval-approve" data-id="{id}">✓ 批准</button><button class="btn btn-danger-ghost" data-action="approval-reject" data-id="{id}">✕ 拒绝</button>"##
        )
    } else {
        format!(
            r#"<span class="muted">{} {}{}</span>"#,
            esc(decided_by),
            if decided_at.is_empty() {
                String::new()
            } else {
                format!(" · {}", fmt_ts(decided_at))
            },
            if note.is_empty() {
                String::new()
            } else {
                format!(" · 备注：{}", esc(note))
            }
        )
    };
    let badge = match status {
        "approved" => r#"<span class="badge st-completed">已批准</span>"#.to_string(),
        "rejected" => r#"<span class="badge st-cancelled">已拒绝</span>"#.to_string(),
        _ => status_badge("waiting_approval"),
    };
    format!(
        r##"<div class="approval-card">
  <div class="ap-head"><div class="ap-title">{}</div><div class="ap-badges">{}<a class="link" href="#/tasks/{task_id}">查看任务 →</a></div></div>
  <div class="ap-desc">{}</div>
  <details class="ap-payload"><summary>载荷详情</summary><pre class="result-pre">{}</pre></details>
  <div class="ap-foot"><span class="muted">发起于 {}</span><div class="ap-actions">{actions}</div></div>
</div>"##,
        esc(title),
        badge,
        esc(desc),
        esc(&payload),
        fmt_ts(created),
        actions = actions,
    )
}

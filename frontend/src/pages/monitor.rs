//! Monitor page: live agent load, active tasks, event stream, system resources.

use crate::dom::{esc, fmt_rel, set_html};
use crate::pages::dashboard::event_rows;
use crate::pages::{error_box, loading, page_header, status_badge};
use crate::router::current_route;
use serde_json::Value;

pub async fn load() {
    if current_route() != "/monitor" {
        return;
    }
    let head = page_header(
        "运行监控",
        "实时查看每个智能体的负载、活动任务与事件流",
        r##"<button class="btn" data-action="refresh">刷新</button>"##,
    );
    if crate::dom::by_id("monitor-root").is_none() {
        set_html(
            "view",
            &format!("{head}<div id=\"monitor-root\">{}</div>", loading()),
        );
    }
    match crate::api::get("/api/monitor").await {
        Ok(data) => {
            if current_route() == "/monitor" {
                set_html("monitor-root", &render(&data));
            }
        }
        Err(e) => {
            if current_route() == "/monitor" {
                set_html("view", &format!("{head}{}", error_box(&e)));
            }
        }
    }
}

fn render(data: &Value) -> String {
    let agents = data
        .get("agents")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let active = data
        .get("active_tasks")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let events = data
        .get("recent_events")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let sys = data.get("system").cloned().unwrap_or(Value::Null);
    let uptime = data.get("uptime_sec").and_then(|v| v.as_i64()).unwrap_or(0);

    let agents_html: String = if agents.is_empty() {
        r#"<div class="hint">还没有配置智能体</div>"#.into()
    } else {
        agents
            .iter()
            .map(|a| {
                let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let st = a.get("status").and_then(|v| v.as_str()).unwrap_or("unknown");
                let running = a.get("running").and_then(|v| v.as_i64()).unwrap_or(0);
                let conc = a.get("concurrency_limit").and_then(|v| v.as_i64()).unwrap_or(1);
                let pct = if conc > 0 { (running as f64 / conc as f64 * 100.0).min(100.0) } else { 0.0 };
                let total = a.pointer("/stats/total_tasks").and_then(|v| v.as_i64()).unwrap_or(0);
                let ok = a.pointer("/stats/success_tasks").and_then(|v| v.as_i64()).unwrap_or(0);
                let fail = a.pointer("/stats/failed_tasks").and_then(|v| v.as_i64()).unwrap_or(0);
                format!(
                    r##"<div class="live-agent">
  <div class="la-top"><span class="la-name">{}</span>{}</div>
  <div class="la-load"><span>并发占用 {running}/{conc}</span><span class="muted">累计 {total} · 成功 {ok} · 失败 {fail}</span></div>
  <div class="bar"><div class="bar-fill {}" style="width:{pct:.1}%"></div></div>
</div>"##,
                    esc(name),
                    status_badge(st),
                    if pct >= 100.0 { "bar-amber" } else { "bar-green" },
                )
            })
            .collect()
    };

    let active_html = if active.is_empty() {
        r#"<div class="hint">当前没有排队或运行中的任务</div>"#.to_string()
    } else {
        let rows: String = active
            .iter()
            .map(|t| {
                let id = t.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let title = t.get("title").and_then(|v| v.as_str()).unwrap_or("");
                let st = t.get("status").and_then(|v| v.as_str()).unwrap_or("");
                let agent = t.get("agent_name").and_then(|v| v.as_str()).unwrap_or("自动路由");
                let created = t.get("created_at").and_then(|v| v.as_str()).unwrap_or("");
                format!(
                    r##"<tr><td><a class="t-title" href="#/tasks/{id}">{}</a></td><td>{}</td><td>{}</td><td><span title="{}">{}</span></td></tr>"##,
                    esc(title),
                    status_badge(st),
                    esc(agent),
                    crate::dom::fmt_ts(created),
                    fmt_rel(created)
                )
            })
            .collect();
        format!(
            r#"<div class="table-wrap"><table class="table"><thead><tr><th>任务</th><th>状态</th><th>智能体</th><th>创建时间</th></tr></thead><tbody>{rows}</tbody></table></div>"#
        )
    };

    let loadavg: Vec<String> = sys
        .get("loadavg")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_f64())
                .map(|x| format!("{x:.2}"))
                .collect()
        })
        .unwrap_or_default();
    let mem_pct = sys
        .get("memory_used_percent")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let mem_total = sys
        .get("memory_total_mb")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let mem_avail = sys
        .get("memory_available_mb")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let cpu = sys.get("cpu_count").and_then(|v| v.as_i64()).unwrap_or(0);
    let up_h = uptime / 3600;
    let up_m = (uptime % 3600) / 60;

    format!(
        r##"<div class="grid2">
  <div class="col">
    <div class="card"><div class="card-head"><div class="card-title">活动任务（{}）</div></div>{active_html}</div>
    <div class="card"><div class="card-head"><div class="card-title">实时事件流</div><span class="hint">最近 {}</span></div><div class="event-list" id="mon-events">{}</div></div>
  </div>
  <div class="col">
    <div class="card"><div class="card-head"><div class="card-title">智能体负载</div><a class="link" href="#/agents">管理 →</a></div><div class="live-agents">{agents_html}</div></div>
    <div class="card"><div class="card-title">系统资源</div>
      <div class="res-row"><span>CPU 核心 / 负载 (1,5,15m)</span><b>{cpu} 核 · {}</b></div>
      <div class="res-row"><span>内存</span><b>{mem_pct:.1}%（可用 {mem_avail} MB / 共 {mem_total} MB）</b></div>
      <div class="bar"><div class="bar-fill {}" style="width:{mem_pct:.1}%"></div></div>
      <div class="res-row" style="margin-top:10px"><span>服务运行时长</span><b>{up_h} 小时 {up_m} 分</b></div>
      <div class="hint">{} / {} · 数据每 10 秒及每次事件时自动刷新</div>
    </div>
  </div>
</div>"##,
        active.len(),
        events.len(),
        event_rows(&events),
        if loadavg.is_empty() {
            "—".to_string()
        } else {
            loadavg.join(" / ")
        },
        if mem_pct > 85.0 {
            "bar-red"
        } else if mem_pct > 65.0 {
            "bar-amber"
        } else {
            "bar-green"
        },
        esc(sys.get("platform").and_then(|v| v.as_str()).unwrap_or("")),
        esc(sys.get("arch").and_then(|v| v.as_str()).unwrap_or("")),
    )
}

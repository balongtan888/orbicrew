//! Dashboard page: counts, recent tasks, live events, resources.

use crate::dom::{esc, fmt_money, fmt_rel, set_html};
use crate::pages::{error_box, loading, page_header};
use crate::router::current_route;
use serde_json::Value;

fn num(v: &Value, ptr: &str) -> i64 {
    v.pointer(ptr).and_then(|x| x.as_i64()).unwrap_or(0)
}

fn uptime(secs: i64) -> String {
    if secs < 60 {
        format!("{secs} 秒")
    } else if secs < 3600 {
        format!("{} 分 {} 秒", secs / 60, secs % 60)
    } else if secs < 86400 {
        format!("{} 小时 {} 分", secs / 3600, (secs % 3600) / 60)
    } else {
        format!("{} 天 {} 小时", secs / 86400, (secs % 86400) / 3600)
    }
}

pub fn event_rows(events: &[Value]) -> String {
    if events.is_empty() {
        return r#"<div class="hint">暂无事件</div>"#.to_string();
    }
    events
        .iter()
        .map(|e| {
            let ts = e.get("ts").and_then(|x| x.as_str()).unwrap_or("");
            let kind = e.get("kind").and_then(|x| x.as_str()).unwrap_or("");
            let level = e.get("level").and_then(|x| x.as_str()).unwrap_or("info");
            let msg = e.get("message").and_then(|x| x.as_str()).unwrap_or("");
            format!(
                r#"<div class="ev-row lv-{level}"><span class="ev-time">{}</span><span class="ev-kind k-{}">{}</span><span class="ev-msg">{}</span></div>"#,
                crate::dom::fmt_hms(ts),
                kind.replace('.', "-"),
                esc(kind),
                esc(msg)
            )
        })
        .collect::<Vec<_>>()
        .join("")
}

pub async fn load() {
    if current_route() != "/dashboard" {
        return;
    }
    let head = page_header(
        "工作台总览",
        "统一接入、调度与协作 — 所有接入 Agent 的实时运行态势",
        r##"<button class="btn" data-action="refresh">刷新</button><a class="btn btn-primary" href="#/tasks/new">＋ 新建任务</a>"##,
    );
    if crate::dom::by_id("dash-root").is_none() {
        set_html(
            "view",
            &format!("{head}<div id=\"dash-root\">{}</div>", loading()),
        );
    }
    let res = crate::api::get("/api/dashboard").await;
    if current_route() != "/dashboard" {
        return;
    }
    let data = match res {
        Ok(d) => d,
        Err(e) => {
            set_html("view", &format!("{head}{}", error_box(&e)));
            return;
        }
    };
    let c_total = num(&data, "/counts/total");
    let c_pending = num(&data, "/counts/pending");
    let c_running = num(&data, "/counts/running");
    let c_paused = num(&data, "/counts/paused");
    let c_waiting = num(&data, "/counts/waiting_approval");
    let c_completed = num(&data, "/counts/completed");
    let c_failed = num(&data, "/counts/failed");
    let c_cancelled = num(&data, "/counts/cancelled");
    let c_today = num(&data, "/counts/tasks_today");
    let a_total = num(&data, "/agents/total");
    let a_enabled = num(&data, "/agents/enabled");
    let a_healthy = num(&data, "/agents/healthy");
    let a_busy = num(&data, "/agents/busy");
    let cost = data
        .pointer("/usage/cost_usd")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let tokens = num(&data, "/usage/tokens");
    let pending_approvals = num(&data, "/pending_approvals");
    let up = uptime(num(&data, "/uptime_sec"));
    let planner = data
        .get("planner_configured")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let sys = data.get("system").cloned().unwrap_or(Value::Null);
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
    let cpu = num(&sys, "/cpu_count");

    let recent_tasks = data
        .get("recent_tasks")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let recent_events = data
        .get("recent_events")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let tasks_html = if recent_tasks.is_empty() {
        crate::pages::empty_state(
            "▦",
            "还没有任务",
            "点击右上角「新建任务」发布第一个多 Agent 任务。",
        )
    } else {
        recent_tasks
            .iter()
            .map(|t| {
                let id = t.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let title = t.get("title").and_then(|v| v.as_str()).unwrap_or("");
                let status = t.get("status").and_then(|v| v.as_str()).unwrap_or("");
                let agent = t.get("agent_name").and_then(|v| v.as_str()).unwrap_or("自动路由");
                let created = t.get("created_at").and_then(|v| v.as_str()).unwrap_or("");
                format!(
                    r##"<a class="mini-task" href="#/tasks/{id}"><div class="mt-main"><div class="mt-title">{}</div><div class="mt-meta">{} · {}</div></div>{}</a>"##,
                    esc(title),
                    esc(agent),
                    esc(&fmt_rel(created)),
                    crate::pages::status_badge(status)
                )
            })
            .collect::<Vec<_>>()
            .join("")
    };

    let html = format!(
        r##"<div class="stats-grid">
  <div class="stat"><div class="stat-ico si-indigo">▦</div><div><div class="stat-num">{c_total}</div><div class="stat-label">任务总数 · 今日 {c_today}</div></div></div>
  <div class="stat"><div class="stat-ico si-blue">▶</div><div><div class="stat-num">{c_running}</div><div class="stat-label">运行中 · 待调度 {c_pending} · 暂停 {c_paused}</div></div></div>
  <div class="stat"><div class="stat-ico si-green">✓</div><div><div class="stat-num">{c_completed}</div><div class="stat-label">已完成 · 取消 {c_cancelled}</div></div></div>
  <div class="stat"><div class="stat-ico si-red">✕</div><div><div class="stat-num">{c_failed}</div><div class="stat-label">失败</div></div></div>
  <div class="stat"><div class="stat-ico si-violet">⬡</div><div><div class="stat-num">{a_busy}<span class="stat-dim">/{a_enabled}</span></div><div class="stat-label">智能体忙碌 · 健康 {a_healthy} · 共 {a_total}</div></div></div>
  <div class="stat"><div class="stat-ico si-amber">✓</div><div><div class="stat-num">{pending_approvals}</div><div class="stat-label">待审批 · 待审批任务 {c_waiting}</div></div></div>
</div>
<div class="grid2">
  <div class="col">
    <div class="card"><div class="card-head"><div class="card-title">最近任务</div><a class="link" href="#/tasks">全部任务 →</a></div>{tasks_html}</div>
    <div class="card"><div class="card-head"><div class="card-title">实时事件</div><a class="link" href="#/monitor">监控中心 →</a></div><div class="event-list" id="dash-events">{}</div></div>
  </div>
  <div class="col">
    <div class="card"><div class="card-title">使用统计</div>
      <div class="kv-grid">
        <div><div class="kv-num">{}</div><div class="kv-label">累计成本</div></div>
        <div><div class="kv-num">{}</div><div class="kv-label">累计 Tokens</div></div>
        <div><div class="kv-num">{up}</div><div class="kv-label">运行时长</div></div>
      </div>
      <div class="hint" style="margin-top:12px">智能规划器：{}</div>
    </div>
    <div class="card"><div class="card-title">系统资源</div>
      <div class="res-row"><span>CPU 核心</span><b>{cpu}</b></div>
      <div class="res-row"><span>负载均值 (1/5/15m)</span><b>{}</b></div>
      <div class="res-row"><span>内存用量</span><b>{mem_pct:.1}%（{mem_avail} / {mem_total} MB 可用）</b></div>
      <div class="bar"><div class="bar-fill {}" style="width:{:.1}%"></div></div>
      <div class="hint" style="margin-top:10px">{} / {} · OrbiCrew v{}</div>
    </div>
    <div class="card"><div class="card-title">快捷操作</div>
      <div class="quick-grid">
        <a class="quick" href="#/tasks/new"><b>＋ 发布任务</b><span>手动 / 自动路由 / 智能规划</span></a>
        <a class="quick" href="#/agents"><b>⬡ 智能体</b><span>接入 Codex、Claude Code、MCP 等</span></a>
        <a class="quick" href="#/approvals"><b>✓ 审批中心</b><span>处理待审批的任务</span></a>
        <a class="quick" href="#/settings"><b>⚙ 系统设置</b><span>默认超时、并发与账户</span></a>
      </div>
    </div>
  </div>
</div>"##,
        event_rows(&recent_events),
        fmt_money(cost),
        tokens,
        if planner {
            "已配置 LLM 规划模型"
        } else {
            "未配置（使用内置启发式规划器）"
        },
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
        mem_pct,
        esc(sys
            .get("platform")
            .and_then(|v| v.as_str())
            .unwrap_or("linux")),
        esc(sys.get("arch").and_then(|v| v.as_str()).unwrap_or("")),
        esc(env!("CARGO_PKG_VERSION"))
    );
    set_html("dash-root", &html);
}

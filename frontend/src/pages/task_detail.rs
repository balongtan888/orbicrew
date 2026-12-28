//! Task detail page: status, controls, workflow DAG, node cards, runs, live log.

use crate::dag::render_dag;
use crate::dom::{by_id, esc, fmt_hms, fmt_money, fmt_ms, fmt_ts, set_html};
use crate::pages::{chips, error_box, loading, mode_label, status_badge, str_list};
use crate::router::current_route;
use serde_json::Value;

pub async fn load(task_id: String) {
    let expected = format!("/tasks/{task_id}");
    if current_route() != expected {
        return;
    }
    let switched = crate::state::with(|s| {
        let sw = s.detail_task_id.as_deref() != Some(task_id.as_str());
        if sw {
            s.detail_task_id = Some(task_id.clone());
            s.detail_events.clear();
            s.detail_after_id = 0;
            s.detail_task = None;
        }
        sw
    });
    if switched || by_id("td-root").is_none() {
        set_html("view", &loading());
    }
    refresh().await;
}

pub async fn refresh() {
    let Some(task_id) = crate::state::with(|s| s.detail_task_id.clone()) else {
        return;
    };
    let expected = format!("/tasks/{task_id}");
    if current_route() != expected {
        return;
    }
    let detail = match crate::api::get(&format!("/api/tasks/{task_id}")).await {
        Ok(d) => d,
        Err(e) => {
            if current_route() == expected {
                set_html(
                    "view",
                    &format!(
                        r##"<div class="td-head"><a class="back" href="#/tasks">← 任务列表</a></div>{}"##,
                        error_box(&e)
                    ),
                );
            }
            return;
        }
    };
    let after = crate::state::with(|s| s.detail_after_id);
    let ev_res = crate::api::get(&format!(
        "/api/tasks/{task_id}/events?after_id={after}&limit=1000"
    ))
    .await;
    let need_agents = crate::state::with(|s| s.agents_cache.is_empty());
    if need_agents {
        if let Ok(av) = crate::api::get("/api/agents").await {
            let agents = av
                .get("agents")
                .and_then(|a| a.as_array())
                .cloned()
                .unwrap_or_default();
            crate::state::with(|s| s.agents_cache = agents);
        }
    }
    crate::state::with(|s| {
        s.detail_task = detail.get("task").cloned();
        if let Ok(ev) = ev_res {
            if let Some(arr) = ev.get("events").and_then(|e| e.as_array()) {
                for e in arr {
                    if let Some(id) = e.get("id").and_then(|i| i.as_i64()) {
                        if id > s.detail_after_id {
                            s.detail_after_id = id;
                        }
                    }
                    s.detail_events.push(e.clone());
                }
                if s.detail_events.len() > 1500 {
                    let cut = s.detail_events.len() - 1500;
                    s.detail_events.drain(0..cut);
                }
            }
        }
    });
    if current_route() != expected {
        return;
    }
    let (task, events, agents) = crate::state::with(|s| {
        (
            s.detail_task.clone(),
            s.detail_events.clone(),
            s.agents_cache.clone(),
        )
    });
    let Some(task) = task else { return };
    let stick = by_id("td-log")
        .map(|el| {
            let st = el.scroll_top();
            let sh = el.scroll_height();
            let ch = el.client_height();
            (sh - ch - st) < 80
        })
        .unwrap_or(true);
    set_html("view", &render_page(&task, &events, &agents));
    if stick {
        crate::dom::scroll_bottom("td-log");
    }
}

fn agent_name(agents: &[Value], id: &str) -> String {
    agents
        .iter()
        .find(|a| a.get("id").and_then(|v| v.as_str()) == Some(id))
        .and_then(|a| a.get("name").and_then(|v| v.as_str()))
        .map(|s| s.to_string())
        .unwrap_or_else(|| id.to_string())
}

fn log_rows(events: &[Value]) -> String {
    let start = events.len().saturating_sub(500);
    events[start..]
        .iter()
        .map(|e| {
            let ts = e.get("ts").and_then(|x| x.as_str()).unwrap_or("");
            let kind = e.get("kind").and_then(|x| x.as_str()).unwrap_or("");
            let level = e.get("level").and_then(|x| x.as_str()).unwrap_or("info");
            let msg = e.get("message").and_then(|x| x.as_str()).unwrap_or("");
            format!(
                r#"<div class="log-row lv-{level}"><span class="log-time">{}</span><span class="log-kind k-{}">{}</span><span class="log-msg">{}</span></div>"#,
                fmt_hms(ts),
                kind.replace('.', "-"),
                esc(kind),
                esc(msg)
            )
        })
        .collect()
}

fn render_page(t: &Value, events: &[Value], agents: &[Value]) -> String {
    let id = t.get("id").and_then(|v| v.as_str()).unwrap_or("");
    let title = t
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("(无标题)");
    let status = t.get("status").and_then(|v| v.as_str()).unwrap_or("");
    let mode = t.get("mode").and_then(|v| v.as_str()).unwrap_or("");
    let prompt = t.get("prompt").and_then(|v| v.as_str()).unwrap_or("");
    let result = t.get("result").and_then(|v| v.as_str());
    let error = t.get("error").and_then(|v| v.as_str());
    let routing_reason = t
        .get("routing_reason")
        .and_then(|v| v.as_str())
        .unwrap_or("—");
    let task_agent = t
        .get("agent_name")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| {
            t.get("agent_id")
                .and_then(|v| v.as_str())
                .map(|aid| agent_name(agents, aid))
        });
    let caps = str_list(t.get("required_capabilities"));
    let attempt = t.get("attempt").and_then(|v| v.as_i64()).unwrap_or(0);
    let max_retries = t.get("max_retries").and_then(|v| v.as_i64()).unwrap_or(0);
    let timeout_sec = t.get("timeout_sec").and_then(|v| v.as_i64()).unwrap_or(0);
    let priority = t.get("priority").and_then(|v| v.as_i64()).unwrap_or(0);
    let cost = t.get("cost_usd").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let tokens = t.get("tokens").and_then(|v| v.as_i64()).unwrap_or(0);
    let created = t.get("created_at").and_then(|v| v.as_str()).unwrap_or("");
    let started = t.get("started_at").and_then(|v| v.as_str());
    let finished = t.get("finished_at").and_then(|v| v.as_str());
    let session_id = t.get("session_id").and_then(|v| v.as_str()).unwrap_or("—");
    let workspace = t.get("workspace").and_then(|v| v.as_str()).unwrap_or("");
    let artifacts = str_list(t.get("artifacts"));
    let nodes = t
        .get("nodes")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let runs = t
        .get("runs")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let approvals = t
        .get("approvals")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    // ---- header + actions ----
    let mut actions = String::new();
    match status {
        "pending" | "running" => {
            actions.push_str(&format!(
                r##"<button class="btn" data-action="task-pause" data-id="{id}">⏸ 暂停</button>"##
            ));
        }
        "paused" => {
            actions.push_str(&format!(r##"<button class="btn btn-primary" data-action="task-resume" data-id="{id}">▶ 继续</button>"##));
        }
        "waiting_approval" => {}
        "failed" | "cancelled" => {
            actions.push_str(&format!(r##"<button class="btn btn-primary" data-action="task-retry" data-id="{id}">↻ 重试</button>"##));
        }
        _ => {}
    }
    if matches!(
        status,
        "pending" | "running" | "paused" | "waiting_approval"
    ) {
        actions.push_str(&format!(r##"<button class="btn btn-danger-ghost" data-action="task-cancel" data-id="{id}">✕ 取消</button>"##));
    }
    if matches!(status, "completed" | "failed" | "cancelled") {
        actions.push_str(&format!(r##"<button class="btn btn-danger-ghost" data-action="task-delete" data-id="{id}">删除</button>"##));
    }

    // reassign for single tasks
    let reassign_html = if nodes.is_empty() && !matches!(status, "running" | "waiting_approval") {
        let mut opts = String::new();
        let cur = t.get("agent_id").and_then(|v| v.as_str()).unwrap_or("");
        for a in agents {
            let aid = a.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let enabled = a.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
            if !enabled {
                continue;
            }
            opts.push_str(&format!(
                r#"<option value="{aid}"{}>{name}</option>"#,
                if aid == cur { " selected" } else { "" },
                aid = esc(aid),
                name = esc(name)
            ));
        }
        if opts.is_empty() {
            String::new()
        } else {
            format!(
                r##"<div class="reassign"><select id="reassign-agent" class="select-sm">{opts}</select><button class="btn btn-sm" data-action="task-reassign" data-id="{id}">重新指派</button></div>"##
            )
        }
    } else {
        String::new()
    };

    let head = format!(
        r##"<div class="td-head">
  <div class="td-head-left">
    <a class="back" href="#/tasks">← 任务列表</a>
    <div class="td-title-row"><h1>{}</h1>{}</div>
    <div class="td-sub mono-sm">{} · {} · 创建于 {}</div>
  </div>
  <div class="td-actions"><button class="btn" data-action="refresh">刷新</button>{actions}</div>
</div>
{reassign_html}"##,
        esc(title),
        status_badge(status),
        esc(id),
        mode_label(mode),
        fmt_ts(created),
        actions = actions,
    );

    // ---- approval banner ----
    let approval_banner = if status == "waiting_approval" {
        let pending = approvals
            .iter()
            .find(|a| a.get("status").and_then(|v| v.as_str()) == Some("pending"));
        let desc = pending
            .map(|a| {
                format!(
                    "{} — {}",
                    a.get("title").and_then(|v| v.as_str()).unwrap_or(""),
                    a.get("description").and_then(|v| v.as_str()).unwrap_or("")
                )
            })
            .unwrap_or_else(|| "此任务需要人工审批后才能进入调度队列".to_string());
        format!(
            r##"<div class="banner banner-amber"><div>⏳ <b>等待人工审批</b><span class="banner-desc">{}</span></div><div class="banner-actions"><button class="btn btn-primary btn-sm" data-action="task-approve" data-id="{id}">✓ 批准执行</button><button class="btn btn-danger-ghost btn-sm" data-action="task-reject" data-id="{id}">✕ 拒绝</button></div></div>"##,
            esc(&desc)
        )
    } else {
        String::new()
    };

    let error_html = error
        .filter(|e| !e.is_empty())
        .map(|e| {
            format!(
                r##"<div class="alert alert-error">⚠ <b>执行失败：</b>{}</div>"##,
                esc(e)
            )
        })
        .unwrap_or_default();

    // ---- result card ----
    let result_card = if let Some(r) = result.filter(|r| !r.trim().is_empty()) {
        format!(
            r##"<div class="card"><div class="card-head"><div class="card-title">{}</div><span class="hint">{} 字符</span></div><pre class="result-pre">{}</pre></div>"##,
            if nodes.is_empty() {
                "执行结果"
            } else {
                "最终结果（各节点汇总）"
            },
            r.chars().count(),
            esc(r)
        )
    } else if matches!(
        status,
        "running" | "pending" | "paused" | "waiting_approval"
    ) && nodes.is_empty()
    {
        r##"<div class="card"><div class="card-title">执行结果</div><div class="hint">任务尚未完成，结果将实时显示在这里…</div></div>"##.to_string()
    } else {
        String::new()
    };

    // ---- prompt card ----
    let prompt_card = format!(
        r##"<details class="card card-details"><summary><span class="card-title">原始任务描述</span><span class="hint">点击展开</span></summary><pre class="prompt-pre">{}</pre></details>"##,
        esc(prompt)
    );

    // ---- workflow DAG + node cards ----
    let workflow_html = if nodes.is_empty() {
        String::new()
    } else {
        let svg = render_dag(&nodes);
        let completed_n = nodes
            .iter()
            .filter(|n| n.get("status").and_then(|v| v.as_str()) == Some("completed"))
            .count();
        let running_n = nodes
            .iter()
            .filter(|n| n.get("status").and_then(|v| v.as_str()) == Some("running"))
            .count();
        let pending_n = nodes
            .iter()
            .filter(|n| n.get("status").and_then(|v| v.as_str()) == Some("pending"))
            .count();
        let failed_n = nodes
            .iter()
            .filter(|n| n.get("status").and_then(|v| v.as_str()) == Some("failed"))
            .count();
        let cards: String = nodes
            .iter()
            .map(|n| node_card(n, agents))
            .collect::<Vec<_>>()
            .join("");
        format!(
            r##"<div class="card"><div class="card-head"><div class="card-title">工作流 DAG</div><span class="hint">{} 个节点 · {} 完成 · {} 运行中 · {} 等待{} · 支持并行执行（writes 冲突检测）</span></div><div class="dag-wrap">{svg}</div></div>
<div class="section-title">节点详情</div>{cards}"##,
            nodes.len(),
            completed_n,
            running_n,
            pending_n,
            if failed_n > 0 {
                format!(" · {} 失败", failed_n)
            } else {
                String::new()
            },
        )
    };

    // ---- meta card ----
    let meta_items: Vec<(&str, String)> = vec![
        (
            "执行智能体",
            task_agent
                .map(|s| esc(&s))
                .unwrap_or_else(|| "自动路由（尚未分配）".into()),
        ),
        ("路由原因", esc(routing_reason)),
        (
            "能力要求",
            if caps.is_empty() {
                "—".into()
            } else {
                chips(&caps)
            },
        ),
        ("优先级", priority.to_string()),
        ("尝试次数 / 最大重试", format!("{attempt} / {max_retries}")),
        ("超时", format!("{timeout_sec}s")),
        ("成本 / Tokens", format!("{} · {}", fmt_money(cost), tokens)),
        (
            "开始时间",
            started.map(fmt_ts).unwrap_or_else(|| "—".into()),
        ),
        (
            "结束时间",
            finished.map(fmt_ts).unwrap_or_else(|| "—".into()),
        ),
        (
            "会话 ID (session)",
            format!(r#"<span class="mono-sm">{}</span>"#, esc(session_id)),
        ),
        (
            "工作区",
            format!(r#"<span class="mono-sm">{}</span>"#, esc(workspace)),
        ),
        (
            "产物文件",
            if artifacts.is_empty() {
                "—".into()
            } else {
                chips(&artifacts)
            },
        ),
    ];
    let meta_html: String = meta_items
        .iter()
        .map(|(k, v)| format!(r#"<div class="meta-item"><div class="meta-k">{}</div><div class="meta-v">{}</div></div>"#, esc(k), v))
        .collect();
    let meta_card = format!(
        r##"<div class="card"><div class="card-title">任务信息</div><div class="meta-grid">{meta_html}</div></div>"##
    );

    // ---- runs table ----
    let runs_card = if runs.is_empty() {
        String::new()
    } else {
        let rows: String = runs
            .iter()
            .map(|r| {
                let run_status = r.get("status").and_then(|v| v.as_str()).unwrap_or("");
                let run_agent = r.get("agent_id").and_then(|v| v.as_str()).map(|a| agent_name(agents, a)).unwrap_or_default();
                let adapter = r.get("adapter_type").and_then(|v| v.as_str()).unwrap_or("");
                let node_label = r
                    .get("node_id")
                    .and_then(|v| v.as_str())
                    .and_then(|nid| nodes.iter().find(|n| n.get("id").and_then(|v| v.as_str()) == Some(nid)))
                    .and_then(|n| n.get("name").and_then(|v| v.as_str()))
                    .unwrap_or("单任务");
                let exit = r.get("exit_code").and_then(|v| v.as_i64()).map(|c| c.to_string()).unwrap_or_else(|| "—".into());
                let dur = r.get("duration_ms").and_then(|v| v.as_i64()).unwrap_or(0);
                let rc = r.get("cost_usd").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let rt = r.get("tokens").and_then(|v| v.as_i64()).unwrap_or(0);
                let run_artifacts = str_list(r.get("artifacts"));
                let excerpt = r.get("result_excerpt").and_then(|v| v.as_str()).unwrap_or("");
                let run_error = r.get("error").and_then(|v| v.as_str()).unwrap_or("");
                let started_at = r.get("started_at").and_then(|v| v.as_str()).unwrap_or("");
                let cost = format!("{} · {}", fmt_money(rc), rt);
                let arts = if run_artifacts.is_empty() {
                    String::new()
                } else {
                    format!(r#"<div class="run-arts">{}</div>"#, chips(&run_artifacts))
                };
                format!(
                    r##"<tr><td><span title="{}">{}</span></td><td><b>{}</b><div class="muted">{}</div></td><td><span class="chip">{}</span></td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td><div class="run-excerpt" title="{}">{}</div>{}</td></tr>"##,
                    fmt_ts(started_at),
                    fmt_hms(started_at),
                    esc(node_label),
                    esc(&run_agent),
                    esc(adapter),
                    status_badge(run_status),
                    exit,
                    fmt_ms(dur),
                    cost,
                    esc(if run_error.is_empty() { excerpt } else { run_error }),
                    esc(if run_error.is_empty() { excerpt } else { run_error }),
                    arts,
                )
            })
            .collect();
        format!(
            r##"<div class="card card-flush"><div class="card-head" style="padding:16px 18px 0"><div class="card-title">执行记录（{}）</div></div><div class="table-wrap"><table class="table"><thead><tr><th>时间</th><th>节点 / 执行者</th><th>适配器</th><th>状态</th><th>退出码</th><th>耗时</th><th>成本 · Tokens</th><th>摘要 / 错误</th></tr></thead><tbody>{rows}</tbody></table></div></div>"##,
            runs.len()
        )
    };

    // ---- log panel ----
    let log_card = format!(
        r##"<div class="card"><div class="card-head"><div class="card-title">实时日志与事件</div><span class="hint">{} 条事件 · WebSocket 实时推送</span></div><div class="log-panel" id="td-log">{}</div></div>"##,
        events.len(),
        log_rows(events)
    );

    format!(
        r##"<div id="td-root">{head}{approval_banner}{error_html}{result_card}{prompt_card}{workflow_html}{meta_card}{runs_card}{log_card}</div>"##
    )
}

fn node_card(n: &Value, agents: &[Value]) -> String {
    let node_key = n.get("node_key").and_then(|v| v.as_str()).unwrap_or("");
    let name = n.get("name").and_then(|v| v.as_str()).unwrap_or(node_key);
    let status = n
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("pending");
    let agent = n
        .get("agent_name")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| {
            n.get("agent_id")
                .and_then(|v| v.as_str())
                .map(|a| agent_name(agents, a))
        })
        .unwrap_or_else(|| "自动路由中…".into());
    let attempt = n.get("attempt").and_then(|v| v.as_i64()).unwrap_or(0);
    let max_retries = n.get("max_retries").and_then(|v| v.as_i64()).unwrap_or(0);
    let caps = str_list(n.get("required_capabilities"));
    let deps = str_list(n.get("depends_on"));
    let writes = str_list(n.get("writes"));
    let routing = n
        .get("routing_reason")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let result = n.get("result").and_then(|v| v.as_str()).unwrap_or("");
    let error = n.get("error").and_then(|v| v.as_str()).unwrap_or("");

    let mut meta = String::new();
    if !caps.is_empty() {
        meta.push_str(&format!(
            r#"<span class="nc-meta-item">能力 {}</span>"#,
            chips(&caps)
        ));
    }
    meta.push_str(&format!(
        r#"<span class="nc-meta-item">依赖 {}</span>"#,
        if deps.is_empty() {
            "无".into()
        } else {
            esc(&deps.join(", "))
        }
    ));
    if !writes.is_empty() {
        meta.push_str(&format!(
            r#"<span class="nc-meta-item">写入 {}</span>"#,
            esc(&writes.join(", "))
        ));
    }
    if !routing.is_empty() {
        meta.push_str(&format!(
            r#"<span class="nc-meta-item">路由：{}</span>"#,
            esc(routing)
        ));
    }

    let error_html = if error.is_empty() {
        String::new()
    } else {
        format!(r#"<div class="nc-error">⚠ {}</div>"#, esc(error))
    };
    let result_html = if result.is_empty() {
        String::new()
    } else {
        format!(
            r##"<details class="nc-result"><summary>查看节点结果（{} 字符）</summary><pre class="result-pre">{}</pre></details>"##,
            result.chars().count(),
            esc(result)
        )
    };

    format!(
        r##"<div class="node-card nc-{status}">
  <div class="nc-head"><div class="nc-title"><span class="nc-key">{key}</span><b>{name}</b></div><div class="nc-right">{badge}<span class="nc-agent">⬡ {agent}</span><span class="muted">尝试 {attempt}/{max_retries}</span></div></div>
  <div class="nc-meta">{meta}</div>
  {error_html}{result_html}
</div>"##,
        key = esc(node_key),
        name = esc(name),
        badge = status_badge(status),
        agent = esc(&agent),
        meta = meta,
        error_html = error_html,
        result_html = result_html,
    )
}

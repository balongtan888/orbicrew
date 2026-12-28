//! New task page: form, quick examples, planner preview.

use crate::dom::{esc, set_html};
use crate::pages::{chips, page_header, str_list};
use crate::router::current_route;
use serde_json::{json, Value};
use std::cell::RefCell;

thread_local! {
    static PLAN_CACHE: RefCell<Option<Value>> = RefCell::new(None);
}

const EXAMPLES: &[(&str, &str)] = &[
    (
        "示例：开发 + 审查",
        "让 Codex 开发一个 Rust 命令行待办事项工具，然后让 Claude Code 审查代码",
    ),
    (
        "示例：并行方案分析",
        "请同时启动三个 Agent 从不同技术方案角度分析如何为团队搭建知识库，最后汇总结果",
    ),
    (
        "示例：调研 + 报告",
        "调研 MCP 协议的最新进展，然后整理成一份中文报告",
    ),
];

pub async fn load() {
    if current_route() != "/tasks/new" {
        return;
    }
    PLAN_CACHE.with(|p| *p.borrow_mut() = None);
    let res = crate::api::get("/api/agents").await;
    if current_route() != "/tasks/new" {
        return;
    }
    let agents = match res {
        Ok(v) => v
            .get("agents")
            .and_then(|a| a.as_array())
            .cloned()
            .unwrap_or_default(),
        Err(e) => {
            set_html(
                "view",
                &format!(
                    "{}{}",
                    page_header("新建任务", "发布一个多 Agent 任务", ""),
                    crate::pages::error_box(&e)
                ),
            );
            return;
        }
    };
    crate::state::with(|s| s.agents_cache = agents);
    render();
}

fn agent_options() -> String {
    let agents = crate::state::with(|s| s.agents_cache.clone());
    let mut opts = String::new();
    for a in &agents {
        if a.get("enabled").and_then(|v| v.as_bool()) == Some(false) {
            continue;
        }
        let id = a.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let status = a.get("status").and_then(|v| v.as_str()).unwrap_or("");
        let caps = str_list(a.get("capabilities")).join(", ");
        opts.push_str(&format!(
            r#"<option value="{id}">{name} · {status} · [{caps}]</option>"#,
            id = esc(id),
            name = esc(name),
            status = esc(&crate::pages::status_label(status)),
            caps = esc(&caps)
        ));
    }
    if opts.is_empty() {
        opts.push_str(r#"<option value="">（暂无可用智能体，请先到「智能体」页添加）</option>"#);
    }
    opts
}

fn render() {
    if current_route() != "/tasks/new" {
        return;
    }
    let examples: String = EXAMPLES
        .iter()
        .map(|(label, text)| {
            format!(
                r#"<button type="button" class="btn btn-xs" data-action="fill-prompt" data-text="{}">{}</button>"#,
                esc(text),
                esc(label)
            )
        })
        .collect();
    let agents = crate::state::with(|s| s.agents_cache.clone());
    let agents_hint = if agents.is_empty() {
        r##"<div class="alert alert-warn">还没有配置任何智能体。请先前往 <a href="#/agents">智能体</a> 页面添加（例如 generic_cli 演示 Agent、Codex、Claude Code 或 OpenAI 兼容 API）。</div>"##
            .to_string()
    } else {
        format!(
            r#"<div class="agent-mini-list">{}</div>"#,
            agents
                .iter()
                .map(|a| {
                    let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let st = a.get("status").and_then(|v| v.as_str()).unwrap_or("unknown");
                    let caps = str_list(a.get("capabilities"));
                    format!(
                        r#"<div class="agent-mini"><div class="am-top"><span class="am-name">{}</span>{}</div><div class="am-caps">{}</div></div>"#,
                        esc(name),
                        crate::pages::status_badge(st),
                        chips(&caps)
                    )
                })
                .collect::<Vec<_>>()
                .join("")
        )
    };

    let html = format!(
        r##"{head}
<div class="new-grid">
  <div class="card form-card">
    <div class="form-row"><label>标题 <span class="muted">（可选）</span></label><input id="nt-title" placeholder="例如：Rust LRU 缓存开发与代码审查"/></div>
    <div class="form-row"><label>任务描述 <span class="req">*</span></label>
      <textarea id="nt-prompt" rows="6" placeholder="描述要完成的任务。工作流模式下，在描述中点名某个 Agent 与职责，系统会自动指派对应子任务（如：让 Codex 开发……，让 Claude Code 审查……）"></textarea>
      <div class="suggest-row"><span class="muted">快速示例：</span>{examples}</div>
    </div>
    <div class="form-grid2">
      <div class="form-row"><label>执行模式</label>
        <select id="nt-mode">
          <option value="auto">自动路由 — 按能力与健康度自动选择最合适 Agent</option>
          <option value="manual">手动指定 — 固定由某个 Agent 执行</option>
          <option value="auto_plan">智能规划 — 自动拆解为多 Agent 工作流（DAG）</option>
          <option value="workflow">自定义工作流 — 使用下方 JSON 定义节点</option>
        </select>
        <div class="hint">提示：「智能规划」会按描述自动识别并行分析、开发→审查、调研→报告等协作模式。</div>
      </div>
      <div class="form-row"><label>指定智能体 <span class="muted">（仅「手动指定」模式生效）</span></label>
        <select id="nt-agent">{agent_options}</select>
      </div>
    </div>
    <div class="form-row"><label>能力需求 <span class="muted">（可选，逗号分隔；留空则自动推断）</span></label>
      <input id="nt-caps" placeholder="code, review, research, writing, analysis, test, security, planning"/>
    </div>
    <div class="form-grid4">
      <div class="form-row"><label>优先级</label><input id="nt-priority" type="number" value="5" min="0" max="100"/></div>
      <div class="form-row"><label>超时（秒）</label><input id="nt-timeout" type="number" value="600" min="5" max="7200"/></div>
      <div class="form-row"><label>最大重试次数</label><input id="nt-retries" type="number" value="1" min="0" max="10"/></div>
      <div class="form-row check-row"><label class="check"><input id="nt-approval" type="checkbox"/> 创建前需要人工审批</label></div>
    </div>
    <details class="adv">
      <summary>自定义工作流 JSON <span class="muted">（仅「自定义工作流」模式生效）</span></summary>
      <textarea id="nt-nodes" rows="9" spellcheck="false" placeholder='[
  {{"node_key": "dev", "name": "开发实现", "prompt": "{{{{prompt}}}}", "required_capabilities": ["code"], "depends_on": [], "writes": ["*"]}},
  {{"node_key": "review", "name": "代码审查", "prompt": "请审查以下结果：\n{{{{nodes.dev.result}}}}", "required_capabilities": ["review"], "depends_on": ["dev"]}}
]'></textarea>
      <div class="hint">可用占位符：<code>{{{{prompt}}}}</code> 原始任务、<code>{{{{nodes.&lt;node_key&gt;.result}}}}</code> 上游节点结果。节点可指定 agent_id，留空则自动路由；writes 为粗粒度写入声明，冲突的节点不会并行。</div>
    </details>
    <div class="form-actions">
      <button class="btn btn-primary btn-lg" data-action="submit-task">▶ 创建任务</button>
      <button class="btn btn-lg" data-action="reset-task">重置表单</button>
    </div>
  </div>
  <div class="col">
    <div class="card plan-panel">
      <div class="card-head"><div class="card-title">智能规划预览</div></div>
      <p class="hint">先预览系统将如何拆解任务：点击后调用 <code>/api/tasks/plan</code>。创建时选择「智能规划」模式，后端将生成同样的工作流 DAG。</p>
      <button class="btn" data-action="plan-preview">生成执行计划</button>
      <div id="plan-result"></div>
    </div>
    <div class="card">
      <div class="card-head"><div class="card-title">可用智能体</div><a class="link" href="#/agents">管理 →</a></div>
      {agents_hint}
    </div>
  </div>
</div>"##,
        head = page_header(
            "新建任务",
            "发布任务：手动指定、自动路由、智能规划或自定义 DAG 工作流",
            r##"<a class="btn" href="#/tasks">← 返回任务列表</a>"##
        ),
        agent_options = agent_options(),
        agents_hint = agents_hint,
    );
    set_html("view", &html);
}

pub async fn submit() {
    let prompt = crate::dom::textarea_val("nt-prompt").trim().to_string();
    if prompt.is_empty() {
        crate::toast("请先填写任务描述", "error");
        return;
    }
    let mode = crate::dom::select_val("nt-mode");
    let mut body = json!({
        "prompt": prompt,
        "mode": mode,
        "requires_approval": crate::dom::checkbox_checked("nt-approval"),
    });
    let title = crate::dom::input_val("nt-title");
    if !title.trim().is_empty() {
        body["title"] = json!(title.trim());
    }
    if mode == "manual" {
        let agent = crate::dom::select_val("nt-agent");
        if agent.is_empty() {
            crate::toast("手动模式需要先选择一个智能体", "error");
            return;
        }
        body["agent_id"] = json!(agent);
    }
    let caps_raw = crate::dom::input_val("nt-caps");
    let caps: Vec<String> = caps_raw
        .split(|c| c == ',' || c == '，')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !caps.is_empty() {
        body["required_capabilities"] = json!(caps);
    }
    if let Ok(p) = crate::dom::input_val("nt-priority").parse::<i64>() {
        body["priority"] = json!(p);
    }
    if let Ok(t) = crate::dom::input_val("nt-timeout").parse::<i64>() {
        body["timeout_sec"] = json!(t);
    }
    if let Ok(r) = crate::dom::input_val("nt-retries").parse::<i64>() {
        body["max_retries"] = json!(r);
    }
    if mode == "workflow" {
        let raw = crate::dom::textarea_val("nt-nodes");
        if !raw.trim().is_empty() {
            match serde_json::from_str::<Value>(&raw) {
                Ok(Value::Array(arr)) => body["nodes"] = Value::Array(arr),
                Ok(_) => {
                    crate::toast("工作流 JSON 必须是一个数组", "error");
                    return;
                }
                Err(e) => {
                    crate::toast(&format!("工作流 JSON 解析失败：{e}"), "error");
                    return;
                }
            }
        }
    }
    match crate::api::post("/api/tasks", body).await {
        Ok(v) => {
            let id = v
                .pointer("/task/id")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let status = v
                .pointer("/task/status")
                .and_then(|x| x.as_str())
                .unwrap_or("");
            if status == "waiting_approval" {
                crate::toast("任务已创建，等待人工审批", "ok");
            } else {
                crate::toast("任务已创建并进入调度队列", "ok");
            }
            let _ = crate::dom::window()
                .location()
                .set_hash(&format!("#/tasks/{id}"));
        }
        Err(e) => crate::toast(&format!("创建失败：{e}"), "error"),
    }
}

pub async fn preview() {
    let prompt = crate::dom::textarea_val("nt-prompt").trim().to_string();
    if prompt.is_empty() {
        crate::toast("请先填写任务描述，再生成执行计划", "error");
        return;
    }
    set_html("plan-result", &crate::pages::loading());
    match crate::api::post("/api/tasks/plan", json!({"prompt": prompt})).await {
        Ok(plan) => {
            PLAN_CACHE.with(|p| *p.borrow_mut() = Some(plan.clone()));
            set_html("plan-result", &render_plan(&plan));
        }
        Err(e) => set_html("plan-result", &crate::pages::error_box(&e)),
    }
}

fn render_plan(plan: &Value) -> String {
    let source = plan
        .get("source")
        .and_then(|v| v.as_str())
        .unwrap_or("heuristic");
    let explanation = plan
        .get("explanation")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let nodes = plan
        .get("nodes")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let agents = crate::state::with(|s| s.agents_cache.clone());
    let nodes_html: String = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let key = n.get("node_key").and_then(|v| v.as_str()).unwrap_or("");
            let name = n.get("name").and_then(|v| v.as_str()).unwrap_or(key);
            let agent_id = n.get("agent_id").and_then(|v| v.as_str()).unwrap_or("");
            let agent_name = agents
                .iter()
                .find(|a| a.get("id").and_then(|v| v.as_str()) == Some(agent_id))
                .and_then(|a| a.get("name").and_then(|v| v.as_str()))
                .map(|s| s.to_string())
                .unwrap_or_else(|| if agent_id.is_empty() { "自动路由".into() } else { agent_id.to_string() });
            let caps = str_list(n.get("required_capabilities"));
            let deps = str_list(n.get("depends_on"));
            let writes = str_list(n.get("writes"));
            let dep_html = if deps.is_empty() { "无依赖".to_string() } else { format!("依赖：{}", deps.join(", ")) };
            let write_html = if writes.is_empty() { String::new() } else { format!(" · 写入：{}", writes.join(", ")) };
            format!(
                r##"<div class="plan-node"><div class="pn-idx">{}</div><div class="pn-main"><div class="pn-top"><b>{}</b><span class="mono-sm">{}</span><span class="pn-agent">{}</span></div><div class="pn-meta">{} · {}{}</div><div class="am-caps">{}</div></div></div>"##,
                i + 1,
                esc(name),
                esc(key),
                esc(&agent_name),
                esc(&dep_html),
                if deps.is_empty() { "" } else { " · " },
                esc(&write_html),
                chips(&caps)
            )
        })
        .collect();
    format!(
        r##"<div class="plan-summary"><span class="badge st-running">{}</span><span class="hint">{}</span></div><div class="plan-nodes">{nodes_html}</div>"##,
        if source == "llm" {
            "LLM 规划"
        } else {
            "启发式规划"
        },
        esc(explanation)
    )
}

//! Agents page: agent cards, add/edit form, connection test, capability discovery.

use crate::dom::{esc, fmt_money, fmt_ms, set_html};
use crate::pages::{chips, empty_state, error_box, loading, page_header, str_list};
use crate::router::current_route;
use serde_json::Value;

pub fn adapter_template(t: &str) -> &'static str {
    match t {
        "generic_cli" => {
            r#"{
  "command": "/path/to/agent-cli",
  "args": ["--mode", "echo", "{{prompt}}"],
  "prompt_via": "arg",
  "capabilities": ["code", "review"]
}"#
        }
        "codex" => {
            r#"{
  "model": "",
  "sandbox": "workspace-write",
  "extra_args": []
}"#
        }
        "claude_code" => {
            r#"{
  "permission_mode": "bypassPermissions",
  "model": "",
  "allowed_tools": [],
  "extra_args": []
}"#
        }
        "qwen_code" => {
            r#"{
  "command": "qwen",
  "args": ["-p", "{{prompt}}"],
  "extra_args": []
}"#
        }
        "workbuddy" => {
            r#"{
  "command": "codebuddy",
  "args": ["-p", "{{prompt}}"]
}"#
        }
        "opencode" => {
            r#"{
  "command": "opencode",
  "args": ["run", "{{prompt}}", "--format", "json"]
}"#
        }
        "openai_compatible" => {
            r#"{
  "base_url": "https://api.openai.com/v1",
  "model": "gpt-4o-mini",
  "system_prompt": "You are a helpful assistant."
}"#
        }
        "anthropic_api" => {
            r#"{
  "base_url": "https://api.anthropic.com",
  "model": "claude-sonnet-4-5",
  "max_tokens": 2048
}"#
        }
        "http_api" => {
            r#"{
  "url": "https://example.com/agent",
  "method": "POST",
  "body": "{\"prompt\": \"{{prompt}}\"}",
  "response_path": "output"
}"#
        }
        "mcp" => {
            r#"{
  "transport": "stdio",
  "command": "mcp-server",
  "args": [],
  "tool": "echo"
}"#
        }
        "a2a" => {
            r#"{
  "agent_card_url": "https://example.com/.well-known/agent-card.json"
}"#
        }
        _ => "{}",
    }
}

pub async fn load() {
    if current_route() != "/agents" {
        return;
    }
    let head = page_header(
        "智能体管理",
        "把 Codex、Claude Code、豆包、通义千问、WorkBuddy、OpenCode、MCP、A2A 与任意 HTTP API 统一接入",
        r##"<button class="btn" data-action="refresh">刷新</button><button class="btn btn-primary" data-action="agent-new">＋ 添加智能体</button>"##,
    );
    if crate::dom::by_id("agents-root").is_none() {
        set_html(
            "view",
            &format!("{head}<div id=\"agents-root\">{}</div>", loading()),
        );
    }
    let a_res = crate::api::get("/api/agents").await;
    let d_res = crate::api::get("/api/adapters").await;
    match (a_res, d_res) {
        (Ok(a), Ok(d)) => {
            let agents = a
                .get("agents")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let adapters = d
                .get("adapters")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            crate::state::with(|s| {
                s.agents_cache = agents;
                s.adapters_cache = adapters;
            });
            render();
        }
        (Err(e), _) | (_, Err(e)) => {
            if current_route() == "/agents" {
                set_html("view", &format!("{head}{}", error_box(&e)));
            }
        }
    }
}

pub fn render() {
    if current_route() != "/agents" {
        return;
    }
    let (agents, adapters, show_form, edit_id) = crate::state::with(|s| {
        (
            s.agents_cache.clone(),
            s.adapters_cache.clone(),
            s.show_agent_form,
            s.edit_agent_id.clone(),
        )
    });
    let editing: Option<&Value> = edit_id.as_ref().and_then(|id| {
        agents
            .iter()
            .find(|a| a.get("id").and_then(|v| v.as_str()) == Some(id.as_str()))
    });

    let form_html = if show_form {
        render_form(adapters.as_ref(), editing)
    } else {
        String::new()
    };

    let list_html = if agents.is_empty() {
        empty_state(
            "⬡",
            "还没有接入任何智能体",
            "点击「添加智能体」选择适配器类型（Codex / Claude Code / OpenAI 兼容 API / MCP / A2A / generic_cli …），填写配置即可接入。",
        )
    } else {
        format!(
            r#"<div class="agents-grid">{}</div>"#,
            agents.iter().map(render_card).collect::<Vec<_>>().join("")
        )
    };

    let head = page_header(
        "智能体管理",
        "把 Codex、Claude Code、豆包、通义千问、WorkBuddy、OpenCode、MCP、A2A 与任意 HTTP API 统一接入",
        r##"<button class="btn" data-action="refresh">刷新</button><button class="btn btn-primary" data-action="agent-new">＋ 添加智能体</button>"##,
    );
    set_html(
        "view",
        &format!("{head}<div id=\"agents-root\">{form_html}{list_html}</div>"),
    );
}

fn render_form(adapters: &[Value], editing: Option<&Value>) -> String {
    let adapter_opts: String = adapters
        .iter()
        .map(|a| {
            let t = a.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let n = a.get("name").and_then(|v| v.as_str()).unwrap_or(t);
            let cur_t = editing
                .and_then(|e| e.get("adapter_type").and_then(|v| v.as_str()))
                .unwrap_or("generic_cli");
            format!(
                r#"<option value="{}"{}>{}（{}）</option>"#,
                esc(t),
                if t == cur_t { " selected" } else { "" },
                esc(n),
                esc(t)
            )
        })
        .collect();
    let (name, vendor, desc, config, caps, conc, prio, enabled) = match editing {
        Some(e) => (
            e.get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            e.get("vendor")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            e.get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            e.get("config")
                .map(|c| serde_json::to_string_pretty(c).unwrap_or_default())
                .unwrap_or_default(),
            str_list(e.get("capabilities")).join(", "),
            e.get("concurrency_limit")
                .and_then(|v| v.as_i64())
                .unwrap_or(1),
            e.get("priority").and_then(|v| v.as_i64()).unwrap_or(5),
            e.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true),
        ),
        None => (
            String::new(),
            String::new(),
            String::new(),
            adapter_template("generic_cli").to_string(),
            String::new(),
            1,
            5,
            true,
        ),
    };
    let edit_attr = editing
        .and_then(|e| e.get("id").and_then(|v| v.as_str()))
        .unwrap_or("");
    let secret_hint = editing
        .map(|e| {
            let keys = str_list(e.get("secret_keys"));
            if keys.is_empty() {
                "未配置密钥；留空表示不修改".to_string()
            } else {
                format!("已保存密钥：{}（留空表示保持不变）", keys.join(", "))
            }
        })
        .unwrap_or_else(|| r#"例如 {"api_key": "sk-..."}，保存后加密存储、不回显"#.to_string());

    format!(
        r##"<div class="card form-card" id="agent-form-card">
  <div class="card-head"><div class="card-title">{}</div><button class="btn btn-sm" data-action="agent-form-cancel">收起</button></div>
  <div class="form-grid2">
    <div class="form-row"><label>名称 <span class="req">*</span></label><input id="af-name" value="{}" placeholder="例如：Codex 开发 / Claude 审查 / 豆包助手"/></div>
    <div class="form-row"><label>适配器类型 <span class="req">*</span></label><select id="af-adapter" data-onchange="adapter-select">{adapter_opts}</select></div>
  </div>
  <div class="form-grid2">
    <div class="form-row"><label>厂商 / 提供方</label><input id="af-vendor" value="{}" placeholder="openai / anthropic / alibaba / bytedance / tencent / custom"/></div>
    <div class="form-row"><label>描述</label><input id="af-desc" value="{}" placeholder="这个智能体擅长什么"/></div>
  </div>
  <div class="form-row"><label>配置 JSON <span class="req">*</span></label><textarea id="af-config" rows="8" spellcheck="false">{}</textarea></div>
  <div class="form-row"><label>密钥 JSON <span class="muted">（AES-256-GCM 加密存储）</span></label><textarea id="af-secrets" rows="3" spellcheck="false" placeholder="{{}}"></textarea><div class="hint">{}</div></div>
  <div class="form-grid4">
    <div class="form-row"><label>能力标签（逗号分隔）</label><input id="af-caps" value="{}" placeholder="code, review, writing"/></div>
    <div class="form-row"><label>最大并发</label><input id="af-conc" type="number" min="1" value="{conc}"/></div>
    <div class="form-row"><label>优先级</label><input id="af-prio" type="number" value="{prio}"/></div>
    <div class="form-row check-row"><label class="check"><input id="af-enabled" type="checkbox"{} /> 启用</label></div>
  </div>
  <div class="form-actions"><button class="btn btn-primary" data-action="agent-save" data-id="{edit_attr}">{}</button><button class="btn" data-action="agent-form-cancel">取消</button></div>
</div>"##,
        if editing.is_some() {
            "编辑智能体"
        } else {
            "添加智能体"
        },
        esc(&name),
        esc(&vendor),
        esc(&desc),
        esc(&config),
        esc(&secret_hint),
        esc(&caps),
        if enabled { " checked" } else { "" },
        if editing.is_some() {
            "保存修改"
        } else {
            "创建智能体"
        },
    )
}

fn render_card(a: &Value) -> String {
    let id = a.get("id").and_then(|v| v.as_str()).unwrap_or("");
    let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let vendor = a.get("vendor").and_then(|v| v.as_str()).unwrap_or("");
    let kind = a.get("kind").and_then(|v| v.as_str()).unwrap_or("");
    let adapter_type = a.get("adapter_type").and_then(|v| v.as_str()).unwrap_or("");
    let description = a.get("description").and_then(|v| v.as_str()).unwrap_or("");
    let status = a
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let health_detail = a
        .get("health_detail")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let caps = str_list(a.get("capabilities"));
    let secret_keys = str_list(a.get("secret_keys"));
    let running = a.get("running").and_then(|v| v.as_i64()).unwrap_or(0);
    let conc = a
        .get("concurrency_limit")
        .and_then(|v| v.as_i64())
        .unwrap_or(1);
    let prio = a.get("priority").and_then(|v| v.as_i64()).unwrap_or(0);
    let enabled = a.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
    let total = a
        .pointer("/stats/total_tasks")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let ok = a
        .pointer("/stats/success_tasks")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let runtime = a
        .pointer("/stats/total_runtime_ms")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let cost = a
        .pointer("/stats/total_cost_usd")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let last_health = a
        .get("last_health_at")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let initial: String = name
        .chars()
        .next()
        .map(|c| c.to_string())
        .unwrap_or_else(|| "⬡".into());
    let rate = if total > 0 {
        format!("{:.0}%", ok as f64 / total as f64 * 100.0)
    } else {
        "—".into()
    };
    let avg = if total > 0 {
        fmt_ms(runtime / total)
    } else {
        "—".into()
    };
    let caps_html = if caps.is_empty() {
        r#"<span class="hint">未设置能力标签（可点「发现能力」或编辑补充）</span>"#.to_string()
    } else {
        chips(&caps)
    };
    let secret_html = if secret_keys.is_empty() {
        String::new()
    } else {
        format!(
            r#"<span class="ac-secret">🔑 {}</span>"#,
            esc(&secret_keys.join(", "))
        )
    };
    let health_html = if health_detail.is_empty() {
        String::new()
    } else {
        format!(
            r#"<div class="ac-health" title="最近检测 {}">{}</div>"#,
            esc(last_health),
            esc(&truncate_health(health_detail, 140))
        )
    };
    format!(
        r##"<div class="agent-card">
  <div class="ac-head">
    <div class="ac-name-row"><span class="ac-avatar av-{status}">{}</span><div><div class="ac-name">{}</div><div class="ac-vendor">{} · {} · {}</div></div></div>
    {}
  </div>
  <div class="ac-desc">{}</div>
  <div class="ac-caps">{caps_html}</div>
  <div class="ac-stats">
    <div><b>{total}</b><span>任务</span></div>
    <div><b>{rate}</b><span>成功率</span></div>
    <div><b>{avg}</b><span>平均耗时</span></div>
    <div><b>{}</b><span>成本</span></div>
  </div>
  <div class="ac-meta"><span>并发 {running}/{conc}</span><span>优先级 {prio}</span>{secret_html}</div>
  {health_html}
  <div class="ac-actions">
    <button class="btn btn-sm" data-action="agent-test" data-id="{id}">测试连接</button>
    <button class="btn btn-sm" data-action="agent-discover" data-id="{id}">发现能力</button>
    <button class="btn btn-sm" data-action="agent-edit" data-id="{id}">编辑</button>
    <button class="btn btn-sm" data-action="agent-toggle" data-id="{id}" data-enabled="{enabled}">{}</button>
    <button class="btn btn-sm btn-danger-ghost" data-action="agent-delete" data-id="{id}">删除</button>
  </div>
</div>"##,
        esc(&initial),
        esc(name),
        esc(vendor),
        esc(kind),
        esc(adapter_type),
        crate::pages::status_badge(status),
        if description.is_empty() {
            "—".to_string()
        } else {
            esc(description)
        },
        fmt_money(cost),
        if enabled { "禁用" } else { "启用" },
        enabled = enabled,
    )
}

fn truncate_health(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let t: String = s.chars().take(n).collect();
        format!("{t}…")
    }
}

pub async fn save(el: &web_sys::Element) {
    use crate::dom::{attr, checkbox_checked, input_val, textarea_val};
    let edit_id = attr(el, "data-id");
    let name = input_val("af-name").trim().to_string();
    if name.is_empty() {
        crate::toast("请填写智能体名称", "error");
        return;
    }
    let adapter_type = crate::dom::select_val("af-adapter");
    let config_text = textarea_val("af-config");
    let config: Value = match serde_json::from_str(&config_text) {
        Ok(v @ Value::Object(_)) => v,
        Ok(_) => {
            crate::toast("配置 JSON 必须是一个对象", "error");
            return;
        }
        Err(e) => {
            crate::toast(&format!("配置 JSON 解析失败：{e}"), "error");
            return;
        }
    };
    let secrets_text = textarea_val("af-secrets").trim().to_string();
    let secrets: Option<Value> = if secrets_text.is_empty() {
        None
    } else {
        match serde_json::from_str::<Value>(&secrets_text) {
            Ok(v @ Value::Object(_)) => Some(v),
            Ok(_) => {
                crate::toast("密钥 JSON 必须是一个对象", "error");
                return;
            }
            Err(e) => {
                crate::toast(&format!("密钥 JSON 解析失败：{e}"), "error");
                return;
            }
        }
    };
    let caps: Vec<String> = input_val("af-caps")
        .split(|c| c == ',' || c == '，')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let conc = input_val("af-conc").parse::<i64>().unwrap_or(1).max(1);
    let prio = input_val("af-prio").parse::<i64>().unwrap_or(5);
    let enabled = checkbox_checked("af-enabled");

    let mut body = serde_json::json!({
        "name": name,
        "vendor": input_val("af-vendor").trim(),
        "adapter_type": adapter_type,
        "description": input_val("af-desc").trim(),
        "config": config,
        "capabilities": caps,
        "concurrency_limit": conc,
        "priority": prio,
        "enabled": enabled,
    });
    if let Some(s) = secrets {
        body["secrets"] = s;
    }
    let res = if edit_id.is_empty() {
        crate::api::post("/api/agents", body).await
    } else {
        crate::api::patch(&format!("/api/agents/{edit_id}"), body).await
    };
    match res {
        Ok(_) => {
            crate::toast(
                if edit_id.is_empty() {
                    "智能体已创建"
                } else {
                    "智能体已更新"
                },
                "ok",
            );
            crate::state::with(|s| {
                s.show_agent_form = false;
                s.edit_agent_id = None;
            });
            load().await;
        }
        Err(e) => crate::toast(&format!("保存失败：{e}"), "error"),
    }
}

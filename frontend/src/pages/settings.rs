//! Settings page: global defaults, runtime info, user management.

use crate::dom::{esc, fmt_ts, set_html};
use crate::pages::{error_box, loading, page_header};
use crate::router::current_route;
use serde_json::Value;

fn setting_str(v: &Value, key: &str) -> String {
    match v.pointer(&format!("/settings/{key}")) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

pub async fn load() {
    if current_route() != "/settings" {
        return;
    }
    let head = page_header(
        "系统设置",
        "全局调度默认值、运行时信息与账户管理",
        r##"<button class="btn" data-action="refresh">刷新</button>"##,
    );
    if crate::dom::by_id("settings-root").is_none() {
        set_html(
            "view",
            &format!("{head}<div id=\"settings-root\">{}</div>", loading()),
        );
    }
    let s_res = crate::api::get("/api/settings").await;
    match s_res {
        Ok(v) => {
            let users_res = crate::api::get("/api/users").await.ok();
            if current_route() == "/settings" {
                let html = render(&v, users_res.as_ref());
                set_html("settings-root", &html);
            }
        }
        Err(e) => {
            if current_route() == "/settings" {
                set_html("view", &format!("{head}{}", error_box(&e)));
            }
        }
    }
}

fn render(v: &Value, users: Option<&Value>) -> String {
    let timeout = setting_str(v, "default_timeout_sec");
    let retries = setting_str(v, "default_max_retries");
    let autoroute = setting_str(v, "auto_route_enabled");
    let conc = setting_str(v, "max_global_concurrency");
    let rt = v.get("runtime").cloned().unwrap_or(Value::Null);
    let auth_enabled = rt
        .get("auth_enabled")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    let planner_ok = rt
        .get("planner_configured")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    let planner_model = rt
        .get("planner_model")
        .and_then(|x| x.as_str())
        .unwrap_or("");
    let runtime_rows = [
        ("版本", runtime_str(&rt, "version")),
        (
            "认证",
            if auth_enabled {
                "已启用（admin / operator / viewer）".into()
            } else {
                "未启用（本地免登录）".into()
            },
        ),
        ("数据目录", runtime_str(&rt, "data_dir")),
        ("工作区根目录", runtime_str(&rt, "workspace_root")),
        ("插件目录", runtime_str(&rt, "plugins_dir")),
        (
            "LLM 规划器",
            if planner_ok {
                format!(
                    "已配置 · {}",
                    if planner_model.is_empty() {
                        "模型"
                    } else {
                        planner_model
                    }
                )
            } else {
                "未配置（使用内置启发式规划器）".into()
            },
        ),
    ];
    let runtime_html: String = runtime_rows
        .iter()
        .map(|(k, val)| format!(r#"<div class="meta-item"><div class="meta-k">{}</div><div class="meta-v mono-sm">{}</div></div>"#, esc(k), esc(val)))
        .collect();

    let users_html = match users {
        Some(u) => {
            let list = u
                .get("users")
                .and_then(|x| x.as_array())
                .cloned()
                .unwrap_or_default();
            let me = crate::state::username();
            let rows: String = list
                .iter()
                .map(|user| {
                    let id = user.get("id").and_then(|x| x.as_str()).unwrap_or("");
                    let uname = user.get("username").and_then(|x| x.as_str()).unwrap_or("");
                    let role = user.get("role").and_then(|x| x.as_str()).unwrap_or("");
                    let created = user.get("created_at").and_then(|x| x.as_str()).unwrap_or("");
                    let disabled = user.get("disabled").and_then(|x| x.as_bool()).unwrap_or(false);
                    let del = if uname == me {
                        r#"<span class="muted">当前用户</span>"#.to_string()
                    } else {
                        format!(r##"<button class="btn btn-sm btn-danger-ghost" data-action="user-delete" data-id="{id}">删除</button>"##)
                    };
                    format!(
                        r##"<tr><td><b>{}</b>{}</td><td><span class="chip">{}</span></td><td>{}</td><td class="ta-r">{}</td></tr>"##,
                        esc(uname),
                        if disabled { r#" <span class="badge st-disabled">已禁用</span>"# } else { "" },
                        esc(role),
                        fmt_ts(created),
                        del
                    )
                })
                .collect();
            format!(
                r##"<div class="card"><div class="card-head"><div class="card-title">用户管理</div></div>
<div class="table-wrap"><table class="table"><thead><tr><th>用户名</th><th>角色</th><th>创建时间</th><th class="ta-r">操作</th></tr></thead><tbody>{rows}</tbody></table></div>
<div class="user-form">
  <div class="form-row"><label>用户名</label><input id="uf-username" placeholder="至少 2 个字符"/></div>
  <div class="form-row"><label>密码</label><input id="uf-password" type="password" placeholder="至少 4 个字符"/></div>
  <div class="form-row"><label>角色</label><select id="uf-role"><option value="operator">operator（可操作任务）</option><option value="viewer">viewer（只读）</option><option value="admin">admin（管理员）</option></select></div>
  <div class="form-row check-row"><label>&nbsp;</label><button class="btn btn-primary" data-action="user-create">添加用户</button></div>
</div>
<div class="hint">角色权限：viewer 只读；operator 可创建/控制任务与修改智能体；admin 额外可管理用户与修改系统设置。</div>
</div>"##
            )
        }
        None => String::new(),
    };

    let html = format!(
        r##"<div class="col">
  <div class="card form-card">
    <div class="card-title">调度默认值</div>
    <div class="form-grid2">
      <div class="form-row"><label>默认超时（秒）</label><input id="set-timeout" type="number" value="{timeout}" min="5" max="7200"/></div>
      <div class="form-row"><label>默认最大重试次数</label><input id="set-retries" type="number" value="{retries}" min="0" max="10"/></div>
      <div class="form-row"><label>自动路由</label><select id="set-autoroute"><option value="true"{}>开启</option><option value="false"{}>关闭</option></select></div>
      <div class="form-row"><label>全局最大并发</label><input id="set-conc" type="number" value="{conc}" min="1" max="64"/></div>
    </div>
    <div class="form-actions"><button class="btn btn-primary" data-action="settings-save">保存设置</button></div>
  </div>
  <div class="card"><div class="card-title">运行时信息</div><div class="meta-grid">{runtime_html}</div></div>
  {users_html}
</div>"##,
        if autoroute == "false" {
            ""
        } else {
            " selected"
        },
        if autoroute == "false" {
            " selected"
        } else {
            ""
        },
    );
    html
}

fn runtime_str(rt: &Value, k: &str) -> String {
    rt.get(k)
        .and_then(|x| x.as_str())
        .unwrap_or("—")
        .to_string()
}

pub async fn save() {
    use crate::dom::{input_val, select_val};
    let body = serde_json::json!({
        "default_timeout_sec": input_val("set-timeout").parse::<i64>().unwrap_or(600),
        "default_max_retries": input_val("set-retries").parse::<i64>().unwrap_or(1),
        "auto_route_enabled": select_val("set-autoroute") == "true",
        "max_global_concurrency": input_val("set-conc").parse::<i64>().unwrap_or(8),
    });
    match crate::api::put("/api/settings", body).await {
        Ok(_) => {
            crate::toast("设置已保存", "ok");
            load().await;
        }
        Err(e) => crate::toast(&format!("保存失败：{e}"), "error"),
    }
}

pub async fn create_user() {
    use crate::dom::{input_val, select_val};
    let username = input_val("uf-username").trim().to_string();
    let password = input_val("uf-password");
    let role = select_val("uf-role");
    if username.len() < 2 || password.len() < 4 {
        crate::toast("用户名至少 2 个字符，密码至少 4 个字符", "error");
        return;
    }
    match crate::api::post(
        "/api/users",
        serde_json::json!({"username": username, "password": password, "role": role}),
    )
    .await
    {
        Ok(_) => {
            crate::toast("用户已创建", "ok");
            load().await;
        }
        Err(e) => crate::toast(&format!("创建失败：{e}"), "error"),
    }
}

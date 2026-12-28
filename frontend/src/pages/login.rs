//! Login page (shown only when authentication is enabled and no valid token exists).

use crate::dom::set_html;

pub fn show(message: Option<&str>) {
    let msg = message
        .map(|m| {
            format!(
                r#"<div class="alert alert-error">⚠ {}</div>"#,
                crate::dom::esc(m)
            )
        })
        .unwrap_or_default();
    let html = format!(
        r##"<div class="login-wrap">
  <div class="login-card">
    <div class="login-brand"><div class="logo logo-lg">◈</div><div><div class="login-name">OrbiCrew</div><div class="login-sub">Universal AI Agent Workbench</div></div></div>
    <h2>登录工作台</h2>
    {msg}
    <div class="form-row"><label>用户名</label><input id="login-user" autocomplete="username" placeholder="admin"/></div>
    <div class="form-row"><label>密码</label><input id="login-pass" type="password" autocomplete="current-password" placeholder="••••••••"/></div>
    <button class="btn btn-primary btn-lg btn-block" data-action="login-submit">登录</button>
    <div class="hint" style="margin-top:14px">默认管理员账号由环境变量 ORBICREW_ADMIN_USER / ORBICREW_ADMIN_PASSWORD 初始化；也可用命令行 <code>orbicrew passwd &lt;user&gt; &lt;password&gt;</code> 重置密码。</div>
  </div>
</div>"##
    );
    set_html("app", &html);
}

pub async fn submit() {
    let username = crate::dom::input_val("login-user").trim().to_string();
    let password = crate::dom::input_val("login-pass");
    if username.is_empty() || password.is_empty() {
        crate::toast("请输入用户名和密码", "error");
        return;
    }
    match crate::api::post(
        "/api/auth/login",
        serde_json::json!({"username": username, "password": password}),
    )
    .await
    {
        Ok(v) => {
            let token = v
                .get("token")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string();
            crate::state::set_token(&token);
            crate::toast("登录成功", "ok");
            crate::boot_after_auth().await;
        }
        Err(e) => {
            let msg = if e == "UNAUTHORIZED" {
                "用户名或密码错误".to_string()
            } else {
                e
            };
            show(Some(&msg));
        }
    }
}

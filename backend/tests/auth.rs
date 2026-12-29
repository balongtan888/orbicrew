//! Authentication + RBAC integration tests (auth enabled).

mod common;

use common::{start_with, TestConfig};
use serde_json::{json, Value};
use std::time::Duration;

async fn login(srv: &common::TestServer, user: &str, pass: &str) -> String {
    let (st, v) = srv
        .post(
            "/api/auth/login",
            json!({"username": user, "password": pass}),
        )
        .await;
    assert_eq!(st, 200, "login failed for {user}: {v}");
    v["token"].as_str().expect("token").to_string()
}

async fn req_with_token(
    srv: &common::TestServer,
    method: reqwest::Method,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (u16, Value) {
    let mut rb = srv.client.request(method, srv.url(path));
    if let Some(t) = token {
        rb = rb.bearer_auth(t);
    }
    if let Some(b) = body {
        rb = rb.json(&b);
    }
    let r = rb.send().await.unwrap();
    let status = r.status().as_u16();
    (status, r.json::<Value>().await.unwrap_or(Value::Null))
}

#[tokio::test]
async fn auth_enabled_login_and_rbac() {
    let cfg = TestConfig {
        auth_enabled: true,
        plugins: vec![],
    };
    let srv = start_with("auth", cfg).await;

    // health is exempt
    let (st, _) = req_with_token(&srv, reqwest::Method::GET, "/api/health", None, None).await;
    assert_eq!(st, 200);

    // unauthenticated access is rejected
    let (st, _) = req_with_token(&srv, reqwest::Method::GET, "/api/agents", None, None).await;
    assert_eq!(st, 401);
    let (st, _) = req_with_token(&srv, reqwest::Method::GET, "/api/tasks", None, None).await;
    assert_eq!(st, 401);
    let (st, me) = req_with_token(&srv, reqwest::Method::GET, "/api/auth/me", None, None).await;
    assert_eq!(st, 401, "{me}");

    // wrong password
    let (st, _) = srv
        .post(
            "/api/auth/login",
            json!({"username": "admin", "password": "wrong"}),
        )
        .await;
    assert_eq!(st, 401);

    let admin = login(&srv, "admin", "orbicrew").await;
    let (st, me) = req_with_token(
        &srv,
        reqwest::Method::GET,
        "/api/auth/me",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(st, 200);
    assert_eq!(me["auth_enabled"], true);
    assert_eq!(me["authenticated"], true);
    assert_eq!(me["username"], "admin");
    assert_eq!(me["role"], "admin");

    // HTTP auth schemes are case-insensitive; clients may send "bearer" or
    // "BEARER" instead of the canonical "Bearer".
    for scheme in ["bearer", "BEARER", "bEaReR"] {
        let resp = srv
            .client
            .get(srv.url("/api/auth/me"))
            .header("authorization", format!("{scheme}   {admin}"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200, "scheme {scheme} must work");
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["username"], "admin");
    }
    let bad_scheme = srv
        .client
        .get(srv.url("/api/auth/me"))
        .header("authorization", format!("Basic {admin}"))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_scheme.status().as_u16(), 401);

    // admin can manage users (requires admin)
    let (st, cu) = req_with_token(
        &srv,
        reqwest::Method::POST,
        "/api/users",
        Some(&admin),
        Some(json!({"username": "viewer1", "password": "viewerpass", "role": "viewer"})),
    )
    .await;
    assert_eq!(st, 200, "{cu}");
    let (st, cu) = req_with_token(
        &srv,
        reqwest::Method::POST,
        "/api/users",
        Some(&admin),
        Some(json!({"username": "operator1", "password": "operatorpass", "role": "operator"})),
    )
    .await;
    assert_eq!(st, 200, "{cu}");
    let operator_id = cu["id"].as_str().expect("operator id").to_string();

    let viewer = login(&srv, "viewer1", "viewerpass").await;
    let operator = login(&srv, "operator1", "operatorpass").await;

    // viewer can read, cannot write
    let (st, agents) = req_with_token(
        &srv,
        reqwest::Method::GET,
        "/api/agents",
        Some(&viewer),
        None,
    )
    .await;
    assert_eq!(st, 200, "{agents}");
    let (st, _) = req_with_token(
        &srv,
        reqwest::Method::POST,
        "/api/agents",
        Some(&viewer),
        Some(json!({"name": "x", "adapter_type": "generic_cli"})),
    )
    .await;
    assert_eq!(st, 403);
    let (st, _) = req_with_token(
        &srv,
        reqwest::Method::GET,
        "/api/users",
        Some(&viewer),
        None,
    )
    .await;
    assert_eq!(st, 403, "viewer must not list users");

    // operator can create agents + tasks but cannot touch users/settings
    let demo = srv.demo_agent();
    let (st, created) = req_with_token(
        &srv,
        reqwest::Method::POST,
        "/api/agents",
        Some(&operator),
        Some(json!({
            "name": "Op Agent",
            "adapter_type": "generic_cli",
            "config": {"command": demo, "args": ["--mode", "echo", "--tag", "op", "{{prompt}}"]},
            "capabilities": ["general"]
        })),
    )
    .await;
    assert_eq!(st, 201, "{created}");
    let agent_id = created["agent"]["id"].as_str().unwrap().to_string();
    let (st, task) = req_with_token(
        &srv,
        reqwest::Method::POST,
        "/api/tasks",
        Some(&operator),
        Some(json!({"prompt": "with auth", "mode": "manual", "agent_id": agent_id})),
    )
    .await;
    assert_eq!(st, 201, "{task}");
    let task_id = task["task"]["id"].as_str().unwrap().to_string();
    let (st, _) = req_with_token(
        &srv,
        reqwest::Method::PUT,
        "/api/settings",
        Some(&operator),
        Some(json!({"default_timeout_sec": 60})),
    )
    .await;
    assert_eq!(st, 403, "operator must not update settings");
    let (st, _) = req_with_token(
        &srv,
        reqwest::Method::GET,
        "/api/users",
        Some(&operator),
        None,
    )
    .await;
    assert_eq!(st, 403, "operator must not list users");

    // admin can update settings
    let (st, _) = req_with_token(
        &srv,
        reqwest::Method::PUT,
        "/api/settings",
        Some(&admin),
        Some(json!({"default_timeout_sec": 90, "default_max_retries": 2, "max_global_concurrency": 4})),
    )
    .await;
    assert_eq!(st, 200);

    // wait for the operator task to complete
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let (_, detail) = req_with_token(
            &srv,
            reqwest::Method::GET,
            &format!("/api/tasks/{task_id}"),
            Some(&viewer),
            None,
        )
        .await;
        if detail["task"]["status"] == "completed" {
            assert!(detail["task"]["result"].as_str().unwrap().contains("[op]"));
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "task did not complete: {detail}"
        );
        tokio::time::sleep(Duration::from_millis(80)).await;
    }

    // audit log captured privileged actions
    let (st, audit) =
        req_with_token(&srv, reqwest::Method::GET, "/api/audit", Some(&admin), None).await;
    assert_eq!(st, 200);
    let logs = audit["logs"].as_array().unwrap();
    assert!(logs.iter().any(|l| l["action"] == "task.create"), "{audit}");
    assert!(
        logs.iter().any(|l| l["action"] == "agent.create"),
        "{audit}"
    );

    // Deleting a user must revoke tokens that were already issued to them.
    let (st, deleted) = req_with_token(
        &srv,
        reqwest::Method::DELETE,
        &format!("/api/users/{operator_id}"),
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(st, 200, "{deleted}");
    let (st, after_delete) = req_with_token(
        &srv,
        reqwest::Method::GET,
        "/api/agents",
        Some(&operator),
        None,
    )
    .await;
    assert_eq!(
        st, 401,
        "deleted user's token must be rejected: {after_delete}"
    );
    let (st, me) = req_with_token(
        &srv,
        reqwest::Method::GET,
        "/api/auth/me",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(st, 200, "active admin token must keep working: {me}");
}

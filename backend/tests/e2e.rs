//! End-to-end integration tests for the OrbiCrew orchestration engine.
//! Every test boots a real HTTP server + SQLite database + scheduler loop and
//! drives it through the public REST API, using the bundled Rust `demo_agent`.

mod common;

use common::{demo_cli_agent, respawn_orchestrator, start, start_with, TestConfig};
use serde_json::{json, Value};
use std::time::Duration;

fn node<'a>(task: &'a Value, key: &str) -> &'a Value {
    task["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["node_key"] == key)
        .unwrap_or_else(|| panic!("node {key} missing in {task}"))
}

fn has_event(events: &[Value], kind: &str) -> bool {
    events.iter().any(|e| e["kind"] == kind)
}

#[tokio::test]
async fn manual_task_echo_and_dev_artifact() {
    let srv = start("manual").await;
    let demo = srv.demo_agent();

    let echo_id = srv
        .create_agent(demo_cli_agent(
            &demo,
            "Echo",
            &["general", "code"],
            5,
            &["--mode", "echo", "--tag", "echo"],
        ))
        .await;
    let (st, agent) = srv.get(&format!("/api/agents/{echo_id}")).await;
    assert_eq!(st, 200);
    assert_eq!(agent["agent"]["adapter_type"], "generic_cli");

    // health check through the API (runs demo_agent --mode echo)
    let (st, health) = srv
        .post(&format!("/api/agents/{echo_id}/test-connection"), json!({}))
        .await;
    assert_eq!(st, 200, "{health}");
    assert_eq!(health["health"], "healthy", "{health}");

    let task_id = srv
        .create_task(json!({
            "title": "hello",
            "prompt": "请用一句话介绍 OrbiCrew",
            "mode": "manual",
            "agent_id": echo_id
        }))
        .await;
    let done = srv
        .wait_task(
            &task_id,
            &["completed", "failed", "cancelled"],
            Duration::from_secs(20),
        )
        .await;
    assert_eq!(done["status"], "completed", "{done}");
    let result = done["result"].as_str().unwrap_or("");
    assert!(
        result.contains("[echo] echo:"),
        "unexpected result: {result}"
    );
    assert!(result.contains("OrbiCrew"));
    assert_eq!(done["runs"].as_array().unwrap().len(), 1);
    assert_eq!(done["runs"][0]["exit_code"], 0);
    assert_eq!(done["runs"][0]["status"], "completed");
    let ev = srv.events(&task_id).await;
    assert!(has_event(&ev, "task.created"));
    assert!(has_event(&ev, "task.started"));
    assert!(has_event(&ev, "task.completed"));
    assert!(has_event(&ev, "log"));

    // dev mode writes a file into the task workspace -> tracked as artifact
    let dev_id = srv
        .create_agent(demo_cli_agent(
            &demo,
            "Dev",
            &["code"],
            5,
            &["--mode", "dev", "--tag", "dev"],
        ))
        .await;
    let dev_task = srv
        .create_task(
            json!({"prompt": "实现一个用户注册接口", "mode": "manual", "agent_id": dev_id}),
        )
        .await;
    let done = srv
        .wait_task(&dev_task, &["completed", "failed"], Duration::from_secs(20))
        .await;
    assert_eq!(done["status"], "completed", "{done}");
    let artifacts = done["artifacts"].as_array().unwrap();
    assert!(!artifacts.is_empty(), "expected workspace artifact: {done}");
    let ws = done["workspace"].as_str().unwrap();
    let first = artifacts[0].as_str().unwrap();
    assert!(first.starts_with("demo_output_"), "artifact: {first}");
    assert!(
        std::path::Path::new(ws).join(first).exists(),
        "artifact file missing in {ws}"
    );

    // dashboard reflects completed work
    let (st, dash) = srv.get("/api/dashboard").await;
    assert_eq!(st, 200);
    assert!(dash["counts"]["completed"].as_i64().unwrap() >= 2, "{dash}");
    assert!(dash["agents"]["total"].as_i64().unwrap() >= 2);

    // frontend-less fallback page is served (no dist in test dir)
    let html = srv
        .client
        .get(srv.url("/"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(html.contains("OrbiCrew API is running"));
}

#[tokio::test]
async fn auto_routing_by_capability_and_priority() {
    let srv = start("auto-route").await;
    let demo = srv.demo_agent();
    let writer = srv
        .create_agent(demo_cli_agent(
            &demo,
            "Writer",
            &["writing"],
            5,
            &["--mode", "echo", "--tag", "writer"],
        ))
        .await;
    let coder = srv
        .create_agent(demo_cli_agent(
            &demo,
            "Coder",
            &["code"],
            10,
            &["--mode", "echo", "--tag", "coder"],
        ))
        .await;
    let reviewer = srv
        .create_agent(demo_cli_agent(
            &demo,
            "Reviewer",
            &["review"],
            20,
            &["--mode", "echo", "--tag", "reviewer"],
        ))
        .await;
    let _ = (writer, coder);

    // "审查" infers `review`; Reviewer has the highest priority among matching agents.
    let t1 = srv
        .create_task(json!({"prompt": "请做代码审查：检查实现里的错误处理", "mode": "auto"}))
        .await;
    let d1 = srv
        .wait_task(&t1, &["completed", "failed"], Duration::from_secs(20))
        .await;
    assert_eq!(d1["status"], "completed", "{d1}");
    assert_eq!(d1["agent_id"], reviewer, "should route to Reviewer: {d1}");
    assert!(d1["result"].as_str().unwrap().contains("[reviewer]"));
    assert!(d1["routing_reason"]
        .as_str()
        .map(|s| !s.is_empty())
        .unwrap_or(false));

    // Explicit required capability wins over prompt inference.
    let t2 = srv
        .create_task(
            json!({"prompt": "随便写点东西", "mode": "auto", "required_capabilities": ["writing"]}),
        )
        .await;
    let d2 = srv
        .wait_task(&t2, &["completed", "failed"], Duration::from_secs(20))
        .await;
    assert_eq!(d2["status"], "completed", "{d2}");
    assert_eq!(d2["agent_name"], "Writer");
    assert!(d2["result"].as_str().unwrap().contains("[writer]"));
}

#[tokio::test]
async fn workflow_parallel_nodes_then_dag_aggregation() {
    let srv = start("workflow").await;
    let demo = srv.demo_agent();
    let dev = srv
        .create_agent(demo_cli_agent(
            &demo,
            "Dev",
            &["code"],
            10,
            &["--mode", "dev", "--sleep-ms", "700", "--tag", "dev"],
        ))
        .await;
    let docs = srv
        .create_agent(demo_cli_agent(
            &demo,
            "Docs",
            &["writing"],
            10,
            &["--mode", "sleep", "--sleep-ms", "700", "--tag", "docs"],
        ))
        .await;
    let review = srv
        .create_agent(demo_cli_agent(
            &demo,
            "Review",
            &["review"],
            10,
            &["--mode", "review", "--tag", "review"],
        ))
        .await;
    let _ = (dev, docs, review);

    let task_id = srv
        .create_task(json!({
            "title": "并行工作流",
            "prompt": "为订单服务增加超时重试",
            "mode": "workflow",
            "nodes": [
                {"node_key": "dev", "name": "开发实现", "prompt": "请实现需求：{{prompt}}", "required_capabilities": ["code"], "writes": ["src/"]},
                {"node_key": "docs", "name": "编写文档", "prompt": "请为需求写使用文档：{{prompt}}", "required_capabilities": ["writing"], "writes": ["docs/"]},
                {"node_key": "review", "name": "代码审查", "prompt": "请审查以下开发结果：\n{{nodes.dev.result}}\n参考文档：\n{{nodes.docs.result}}", "required_capabilities": ["review"], "depends_on": ["dev", "docs"]}
            ]
        }))
        .await;
    let done = srv
        .wait_task(&task_id, &["completed", "failed"], Duration::from_secs(25))
        .await;
    assert_eq!(done["status"], "completed", "{done}");

    // dev and docs have disjoint writes and no dependency -> must overlap in time.
    let dev_node = node(&done, "dev");
    let docs_node = node(&done, "docs");
    let rev_node = node(&done, "review");
    let ts =
        |v: &Value, k: &str| chrono::DateTime::parse_from_rfc3339(v[k].as_str().unwrap()).unwrap();
    let dev_s = ts(dev_node, "started_at");
    let dev_e = ts(dev_node, "finished_at");
    let docs_s = ts(docs_node, "started_at");
    let docs_e = ts(docs_node, "finished_at");
    assert!(
        dev_s < docs_e && docs_s < dev_e,
        "nodes did not run in parallel: dev {dev_s:?}..{dev_e:?} docs {docs_s:?}..{docs_e:?}"
    );

    // review ran after both dependencies and received their rendered outputs
    let rev_s = ts(rev_node, "started_at");
    assert!(
        rev_s >= dev_e && rev_s >= docs_e,
        "review started before dependencies finished"
    );
    let rev_result = rev_node["result"].as_str().unwrap();
    assert!(rev_result.contains("[dev]"), "{rev_result}");
    assert!(rev_result.contains("LGTM"), "{rev_result}");
    // The docs node produced its own result (the review demo agent truncates its prompt preview).
    assert!(
        docs_node["result"].as_str().unwrap().contains("[docs]"),
        "{docs_node}"
    );

    // Aggregated workflow result contains every node section in order.
    let final_result = done["result"].as_str().unwrap();
    let p_dev = final_result.find("### 开发实现").expect("dev section");
    let p_docs = final_result.find("### 编写文档").expect("docs section");
    let p_rev = final_result.find("### 代码审查").expect("review section");
    assert!(p_dev < p_docs && p_docs < p_rev, "{final_result}");
    assert!(final_result.contains("[docs]"), "{final_result}");

    // Artifact produced by the dev node is attached to the task detail.
    let artifacts = done["artifacts"].as_array().unwrap();
    assert!(
        artifacts
            .iter()
            .any(|a| a.as_str().unwrap().starts_with("demo_output_")),
        "{artifacts:?}"
    );
    assert_eq!(done["runs"].as_array().unwrap().len(), 3);
    let ev = srv.events(&task_id).await;
    assert!(
        ev.iter().filter(|e| e["kind"] == "node.completed").count() >= 3,
        "node.completed events missing"
    );
}

#[tokio::test]
async fn workflow_nodes_wait_for_busy_shared_agent_slot() {
    let srv = start("workflow-busy-wait").await;
    let demo = srv.demo_agent();
    let worker = srv
        .create_agent(json!({
            "name": "BusyWorker",
            "vendor": "test",
            "adapter_type": "generic_cli",
            "config": {
                "command": demo,
                "args": ["--mode", "sleep", "--sleep-ms", "1500", "--tag", "worker", "{{prompt}}"],
                "prompt_via": "arg"
            },
            "capabilities": ["code"],
            "concurrency_limit": 1,
            "priority": 5
        }))
        .await;

    let occupier = srv
        .create_task(json!({
            "title": "hold the only slot",
            "prompt": "hold",
            "mode": "manual",
            "agent_id": worker
        }))
        .await;
    let running = srv
        .wait_task(&occupier, &["running"], Duration::from_secs(5))
        .await;
    assert_eq!(running["status"], "running", "{running}");

    let workflow_id = srv
        .create_task(json!({
            "title": "busy shared agent workflow",
            "prompt": "并行完成两个模块",
            "mode": "workflow",
            "nodes": [
                {"node_key": "a", "name": "模块 A", "prompt": "{{prompt}} A", "required_capabilities": ["code"]},
                {"node_key": "b", "name": "模块 B", "prompt": "{{prompt}} B", "required_capabilities": ["code"]}
            ]
        }))
        .await;
    let done = srv
        .wait_task(
            &workflow_id,
            &["completed", "failed", "cancelled"],
            Duration::from_secs(30),
        )
        .await;
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(node(&done, "a")["status"], "completed", "{done}");
    assert_eq!(node(&done, "b")["status"], "completed", "{done}");
}

#[tokio::test]
async fn workflow_dev_review_pipeline_handoff() {
    let srv = start("dev-review").await;
    let demo = srv.demo_agent();
    srv.create_agent(demo_cli_agent(
        &demo,
        "Dev",
        &["code"],
        10,
        &["--mode", "dev", "--tag", "dev"],
    ))
    .await;
    srv.create_agent(demo_cli_agent(
        &demo,
        "Review",
        &["review"],
        10,
        &["--mode", "review", "--tag", "review"],
    ))
    .await;

    let task_id = srv
        .create_task(json!({
            "prompt": "给配置模块加上环境变量校验",
            "mode": "workflow",
            "nodes": [
                {"node_key": "dev", "name": "开发", "prompt": "{{prompt}}", "required_capabilities": ["code"]},
                {"node_key": "review", "name": "审查", "prompt": "请审查开发结果：\n{{nodes.dev.result}}", "required_capabilities": ["review"], "depends_on": ["dev"]}
            ]
        }))
        .await;
    let done = srv
        .wait_task(&task_id, &["completed", "failed"], Duration::from_secs(20))
        .await;
    assert_eq!(done["status"], "completed", "{done}");
    let dev = node(&done, "dev");
    let review = node(&done, "review");
    assert_eq!(dev["agent_name"], "Dev");
    assert_eq!(review["agent_name"], "Review");
    let review_result = review["result"].as_str().unwrap();
    assert!(
        review_result.contains("代码审查结论：通过"),
        "{review_result}"
    );
    assert!(
        review_result.contains("[dev]"),
        "review prompt should include dev output: {review_result}"
    );
    assert!(done["result"].as_str().unwrap().contains("### 审查"));
}

#[tokio::test]
async fn failure_retry_then_success() {
    let srv = start("retry").await;
    let demo = srv.demo_agent();
    let marker = srv.root.join("fail_once_marker");
    let flaky = srv
        .create_agent(demo_cli_agent(
            &demo,
            "Flaky",
            &["code"],
            10,
            &[
                "--mode",
                "fail-once",
                "--fail-once-file",
                marker.to_str().unwrap(),
                "--tag",
                "flaky",
            ],
        ))
        .await;
    let _ = flaky;

    let task_id = srv
        .create_task(
            json!({"prompt": "实现一个带重试的下载函数", "mode": "auto", "max_retries": 2}),
        )
        .await;
    let done = srv
        .wait_task(&task_id, &["completed", "failed"], Duration::from_secs(20))
        .await;
    assert_eq!(done["status"], "completed", "{done}");
    assert!(done["result"]
        .as_str()
        .unwrap()
        .contains("recovered on retry"));
    assert!(
        done["attempt"].as_i64().unwrap() >= 2,
        "attempt counter: {done}"
    );
    let runs = done["runs"].as_array().unwrap();
    assert_eq!(
        runs.len(),
        2,
        "expected one failed + one successful run: {runs:?}"
    );
    assert_eq!(runs[0]["status"], "failed");
    assert_eq!(runs[0]["exit_code"], 3);
    assert_eq!(runs[1]["status"], "completed");
    let ev = srv.events(&task_id).await;
    assert!(
        has_event(&ev, "task.retrying"),
        "missing task.retrying event"
    );
    assert!(has_event(&ev, "task.completed"));
}

#[tokio::test]
async fn failure_handoff_fallback_to_another_agent() {
    let srv = start("fallback").await;
    let demo = srv.demo_agent();
    let bad = srv
        .create_agent(demo_cli_agent(
            &demo,
            "Bad",
            &["code", "general"],
            20,
            &["--mode", "fail", "--tag", "bad"],
        ))
        .await;
    let good = srv
        .create_agent(demo_cli_agent(
            &demo,
            "Good",
            &["code", "general"],
            10,
            &["--mode", "echo", "--tag", "good"],
        ))
        .await;

    let task_id = srv
        .create_task(
            json!({"prompt": "实现一个 hello world 命令", "mode": "auto", "max_retries": 0}),
        )
        .await;
    let done = srv
        .wait_task(&task_id, &["completed", "failed"], Duration::from_secs(20))
        .await;
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(done["agent_id"], good, "should fall back to Good: {done}");
    assert!(done["result"].as_str().unwrap().contains("[good]"));
    let tried = done["tried_agents"].as_array().cloned().unwrap_or_default();
    assert!(
        tried.iter().any(|t| t == &Value::String(bad.clone())),
        "tried_agents: {tried:?}"
    );
    let ev = srv.events(&task_id).await;
    assert!(
        has_event(&ev, "task.fallback"),
        "missing task.fallback event"
    );
    let runs = done["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert_eq!(runs[0]["status"], "failed");
    assert_eq!(runs[1]["status"], "completed");
}

#[tokio::test]
async fn approvals_pause_resume_and_cancel() {
    let srv = start("controls").await;
    let demo = srv.demo_agent();
    let fast = srv
        .create_agent(demo_cli_agent(
            &demo,
            "Fast",
            &["general"],
            5,
            &["--mode", "echo", "--tag", "fast"],
        ))
        .await;
    let slow = srv
        .create_agent(json!({
            "name": "Slow",
            "adapter_type": "generic_cli",
            "config": {"command": demo, "args": ["--mode", "sleep", "--sleep-ms", "1200", "--tag", "slow", "{{prompt}}"]},
            "capabilities": ["general"],
            "concurrency_limit": 1,
            "priority": 5
        }))
        .await;
    let sleeper = srv
        .create_agent(json!({
            "name": "Sleeper",
            "adapter_type": "generic_cli",
            "config": {"command": demo, "args": ["--mode", "sleep", "--sleep-ms", "6000", "--tag", "sleeper", "{{prompt}}"]},
            "capabilities": ["general"],
            "concurrency_limit": 1,
            "priority": 4
        }))
        .await;
    let _ = (fast.clone(), slow.clone(), sleeper.clone());

    // ---- approval: approve ----
    let t_appr = srv
        .create_task(json!({
            "prompt": "需要审批的任务",
            "mode": "manual",
            "agent_id": fast,
            "requires_approval": true
        }))
        .await;
    let waiting = srv
        .wait_task(&t_appr, &["waiting_approval"], Duration::from_secs(5))
        .await;
    let approvals = waiting["approvals"].as_array().unwrap();
    assert_eq!(approvals.len(), 1, "{waiting}");
    assert_eq!(approvals[0]["status"], "pending");
    let (st, list) = srv.get("/api/approvals").await;
    assert_eq!(st, 200);
    assert!(list["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["task_id"] == t_appr));
    let (st, decided) = srv
        .post(
            &format!("/api/tasks/{t_appr}/approve"),
            json!({"note": "looks good"}),
        )
        .await;
    assert_eq!(st, 200, "{decided}");
    let done = srv
        .wait_task(&t_appr, &["completed", "failed"], Duration::from_secs(20))
        .await;
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(done["approvals"][0]["status"], "approved");
    assert_eq!(done["approvals"][0]["decided_by"], "api");

    // ---- approval: reject ----
    let t_rej = srv
        .create_task(json!({"prompt": "将被拒绝的任务", "mode": "manual", "agent_id": fast, "requires_approval": true}))
        .await;
    let _ = srv
        .wait_task(&t_rej, &["waiting_approval"], Duration::from_secs(5))
        .await;
    let (st, _) = srv
        .post(
            &format!("/api/tasks/{t_rej}/reject"),
            json!({"note": "nope"}),
        )
        .await;
    assert_eq!(st, 200);
    let rej = srv
        .wait_task(&t_rej, &["cancelled"], Duration::from_secs(5))
        .await;
    assert_eq!(rej["status"], "cancelled", "{rej}");
    let ev = srv.events(&t_rej).await;
    assert!(has_event(&ev, "task.rejected"), "{ev:?}");

    // ---- pause queued task, resume, single-concurrency agent executes sequentially ----
    let t_a = srv
        .create_task(json!({"prompt": "占用 Slow 的槽位", "mode": "manual", "agent_id": slow}))
        .await;
    let _ = srv
        .wait_task(&t_a, &["running"], Duration::from_secs(10))
        .await;
    let t_b = srv
        .create_task(json!({"prompt": "排队中的任务 B", "mode": "manual", "agent_id": slow}))
        .await;
    let b_pending = srv
        .wait_task(&t_b, &["pending"], Duration::from_secs(5))
        .await;
    assert_eq!(b_pending["status"], "pending");
    let (st, _) = srv
        .post(&format!("/api/tasks/{t_b}/pause"), json!({}))
        .await;
    assert_eq!(st, 200);
    assert_eq!(srv.task(&t_b).await["status"], "paused");
    let (st, _) = srv
        .post(&format!("/api/tasks/{t_b}/resume"), json!({}))
        .await;
    assert_eq!(st, 200);
    let done_b = srv
        .wait_task(&t_b, &["completed", "failed"], Duration::from_secs(25))
        .await;
    assert_eq!(done_b["status"], "completed", "{done_b}");
    let a_done = srv
        .wait_task(&t_a, &["completed", "failed"], Duration::from_secs(10))
        .await;
    assert_eq!(a_done["status"], "completed", "{a_done}");
    assert!(srv.task(&t_b).await["started_at"].as_str() >= a_done["finished_at"].as_str());

    // ---- cancel a running task ----
    let t_c = srv
        .create_task(json!({"prompt": "运行后取消", "mode": "manual", "agent_id": sleeper}))
        .await;
    let _ = srv
        .wait_task(&t_c, &["running"], Duration::from_secs(10))
        .await;
    let (st, _) = srv
        .post(&format!("/api/tasks/{t_c}/cancel"), json!({}))
        .await;
    assert_eq!(st, 200);
    let cancelled = srv
        .wait_task(&t_c, &["cancelled"], Duration::from_secs(5))
        .await;
    assert_eq!(cancelled["status"], "cancelled");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        srv.task(&t_c).await["status"],
        "cancelled",
        "cancel must stick even if the process exits later"
    );
    let ev = srv.events(&t_c).await;
    assert!(has_event(&ev, "task.cancelled"), "{ev:?}");
}

#[tokio::test]
async fn restart_recovery_marks_interrupted_then_reassign_completes() {
    let srv = start("restart").await;
    let demo = srv.demo_agent();
    let slow = srv
        .create_agent(json!({
            "name": "Slow",
            "adapter_type": "generic_cli",
            "config": {"command": demo, "args": ["--mode", "sleep", "--sleep-ms", "8000", "--tag", "slow", "{{prompt}}"]},
            "capabilities": ["general"],
            "priority": 10
        }))
        .await;
    let fast = srv
        .create_agent(demo_cli_agent(
            &demo,
            "Fast",
            &["general"],
            5,
            &["--mode", "echo", "--tag", "fast"],
        ))
        .await;

    let task_id = srv
        .create_task(json!({"prompt": "重启前正在运行的任务", "mode": "manual", "agent_id": slow}))
        .await;
    let running = srv
        .wait_task(&task_id, &["running"], Duration::from_secs(10))
        .await;
    assert_eq!(running["status"], "running");

    // Simulate a server restart: a brand-new orchestrator boots against the same DB
    // and its recovery pass must fail the orphaned run instead of leaving it stuck.
    let _new_orch = respawn_orchestrator(&srv);
    let failed = srv
        .wait_task(&task_id, &["failed"], Duration::from_secs(10))
        .await;
    assert_eq!(failed["status"], "failed", "{failed}");
    let err = failed["error"].as_str().unwrap_or("");
    assert!(
        err.contains("interrupted by server restart"),
        "error: {err}"
    );

    // Operator reassigns the interrupted task to a healthy agent -> executes again.
    let (st, body) = srv
        .post(
            &format!("/api/tasks/{task_id}/reassign"),
            json!({"agent_id": fast}),
        )
        .await;
    assert_eq!(st, 200, "{body}");
    let done = srv
        .wait_task(&task_id, &["completed", "failed"], Duration::from_secs(15))
        .await;
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(done["agent_id"], fast);
    assert!(done["result"].as_str().unwrap().contains("[fast]"));
    let ev = srv.events(&task_id).await;
    assert!(has_event(&ev, "task.reassigned"), "{ev:?}");
}

#[tokio::test]
async fn realtime_event_bus_publishes_websocket_payloads() {
    let srv = start("events").await;
    let demo = srv.demo_agent();
    let fast = srv
        .create_agent(demo_cli_agent(
            &demo,
            "Fast",
            &["general"],
            5,
            &["--mode", "echo", "--tag", "fast"],
        ))
        .await;
    let mut rx = srv.state.bus.subscribe();
    let task_id = srv
        .create_task(json!({"prompt": "实时事件测试", "mode": "manual", "agent_id": fast}))
        .await;

    let mut kinds = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(msg)) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
            let v: Value = serde_json::from_str(&msg).unwrap_or(Value::Null);
            assert_eq!(v["type"], "event", "unexpected WS payload: {v}");
            let kind = v["event"]["kind"].as_str().unwrap_or("").to_string();
            kinds.push(kind.clone());
            if kind == "task.completed" {
                assert_eq!(v["event"]["task_id"], task_id);
                break;
            }
        }
    }
    assert!(
        kinds.iter().any(|k| k == "task.completed"),
        "kinds seen: {kinds:?}"
    );
    assert!(
        kinds.iter().any(|k| k == "task.created"),
        "kinds seen: {kinds:?}"
    );
    let _ = srv
        .wait_task(&task_id, &["completed"], Duration::from_secs(10))
        .await;
}

#[tokio::test]
async fn plugin_sidecar_adapter_needs_no_core_changes() {
    let plugin_bin = env!("CARGO_BIN_EXE_example_plugin").to_string();
    let cfg = TestConfig {
        plugins: vec![json!({
            "type": "example_sidecar",
            "name": "Example Sidecar",
            "description": "Test sidecar plugin",
            "command": [plugin_bin],
            "capabilities": ["submit", "stream_logs", "health_check"]
        })],
        ..Default::default()
    };
    let srv = start_with("plugin", cfg).await;

    let (st, adapters) = srv.get("/api/adapters").await;
    assert_eq!(st, 200);
    let list = adapters["adapters"].as_array().unwrap();
    assert!(
        list.iter().any(|a| a["type"] == "example_sidecar"),
        "plugin adapter not registered: {adapters}"
    );

    let agent_id = srv
        .create_agent(json!({
            "name": "Sidecar",
            "adapter_type": "example_sidecar",
            "config": {"prefix": "[sidecar]"},
            "capabilities": ["general"],
            "priority": 1
        }))
        .await;
    let (st, health) = srv
        .post(
            &format!("/api/agents/{agent_id}/test-connection"),
            json!({}),
        )
        .await;
    assert_eq!(st, 200, "{health}");
    assert_eq!(health["health"], "healthy", "{health}");

    let (st, disc) = srv
        .post(&format!("/api/agents/{agent_id}/discover"), json!({}))
        .await;
    assert_eq!(st, 200, "{disc}");
    let discovered: Vec<String> = disc["discovered"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
    assert!(
        discovered.iter().any(|c| c.contains("plugin:echo")),
        "{disc}"
    );

    let task_id = srv
        .create_task(
            json!({"prompt": "插件适配器端到端测试", "mode": "manual", "agent_id": agent_id}),
        )
        .await;
    let done = srv
        .wait_task(&task_id, &["completed", "failed"], Duration::from_secs(20))
        .await;
    assert_eq!(done["status"], "completed", "{done}");
    let result = done["result"].as_str().unwrap();
    assert!(result.contains("[sidecar] processed:"), "{result}");
    assert!(result.contains("example_plugin"), "{result}");
    let ev = srv.events(&task_id).await;
    assert!(
        ev.iter().any(|e| e["kind"] == "log"
            && e["message"]
                .as_str()
                .unwrap_or("")
                .contains("sidecar started")),
        "{ev:?}"
    );
}

#[tokio::test]
async fn delete_completed_task_removes_child_rows_atomically() {
    let srv = start("delete-task").await;
    let demo = srv.demo_agent();
    let agent = srv
        .create_agent(demo_cli_agent(
            &demo,
            "EchoDelete",
            &["general"],
            5,
            &["--mode", "echo", "--tag", "del"],
        ))
        .await;
    let task_id = srv
        .create_task(json!({
            "title": "to delete",
            "prompt": "delete me",
            "mode": "manual",
            "agent_id": agent
        }))
        .await;
    let done = srv
        .wait_task(&task_id, &["completed", "failed"], Duration::from_secs(20))
        .await;
    assert_eq!(done["status"], "completed", "{done}");
    let events_before: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM task_events WHERE task_id = ?")
            .bind(&task_id)
            .fetch_one(&srv.state.pool)
            .await
            .unwrap();
    assert!(events_before > 0);

    let (st, body) = srv.delete(&format!("/api/tasks/{task_id}")).await;
    assert_eq!(st, 200, "{body}");
    assert_eq!(body["deleted"], task_id);
    let (st, _) = srv.get(&format!("/api/tasks/{task_id}")).await;
    assert_eq!(st, 404);
    for table in [
        "task_events",
        "task_runs",
        "task_nodes",
        "approvals",
        "tasks",
    ] {
        let column = if table == "tasks" { "id" } else { "task_id" };
        let count: i64 =
            sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table} WHERE {column} = ?"))
                .bind(&task_id)
                .fetch_one(&srv.state.pool)
                .await
                .unwrap();
        assert_eq!(count, 0, "{table} still has rows for deleted task");
    }
}

#[tokio::test]
async fn task_list_filters_counts_and_paginates_in_sql() {
    let srv = start("task-list-sql").await;
    let mut tx = srv.state.pool.begin().await.unwrap();
    for i in 0..1005i64 {
        let created = format!("2026-12-29T00:{:02}:{:02}.000Z", (i / 60) % 60, i % 60);
        sqlx::query(
            "INSERT INTO tasks(id, title, prompt, mode, status, priority, created_at) VALUES(?, ?, ?, 'auto', 'completed', 0, ?)",
        )
        .bind(format!("bulk-{i:04}"))
        .bind(format!("bulk {i}"))
        .bind("prompt")
        .bind(created)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO tasks(id, title, prompt, mode, status, priority, created_at) VALUES('old-failed', 'old failed', 'prompt', 'auto', 'failed', 0, '2026-12-28T00:00:00.000Z')",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    // This row is older than the newest 1000 rows, so the old LIMIT 1000
    // pre-filter query returned no match at all.
    let (st, failed) = srv.get("/api/tasks?status=failed&limit=10&offset=0").await;
    assert_eq!(st, 200, "{failed}");
    assert_eq!(failed["total"], 1, "{failed}");
    assert_eq!(failed["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(failed["tasks"][0]["id"], "old-failed");

    let (st, page) = srv
        .get("/api/tasks?status=completed&limit=2&offset=2")
        .await;
    assert_eq!(st, 200, "{page}");
    assert_eq!(page["total"], 1005, "{page}");
    assert_eq!(page["limit"], 2);
    assert_eq!(page["offset"], 2);
    assert_eq!(page["tasks"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn approval_status_filter_is_applied_before_limit() {
    let srv = start("approval-filter").await;
    let mut tx = srv.state.pool.begin().await.unwrap();
    for i in 0..204i64 {
        sqlx::query(
            "INSERT INTO approvals(id, task_id, kind, title, description, payload, status, created_at) VALUES(?, 'task-bulk', 'task', ?, '', '{}', 'approved', ?)",
        )
        .bind(format!("appr-new-{i:03}"))
        .bind(format!("new approval {i}"))
        .bind(format!("2026-12-29T01:{:02}:{:02}.000Z", (i / 60) % 60, i % 60))
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO approvals(id, task_id, kind, title, description, payload, status, created_at) VALUES('appr-old-pending', 'task-old', 'task', 'old pending', '', '{}', 'pending', '2025-01-01T00:00:00.000Z')",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    // The old pending row sits beyond the newest 200 approvals; filtering must
    // happen in SQL so it is still returned.
    let (st, pending) = srv.get("/api/approvals?status=pending").await;
    assert_eq!(st, 200, "{pending}");
    let list = pending["approvals"].as_array().unwrap();
    assert_eq!(list.len(), 1, "{pending}");
    assert_eq!(list[0]["id"], "appr-old-pending");

    let (st, approved) = srv.get("/api/approvals?status=approved").await;
    assert_eq!(st, 200, "{approved}");
    assert_eq!(approved["approvals"].as_array().unwrap().len(), 200);

    let (st, all) = srv.get("/api/approvals").await;
    assert_eq!(st, 200, "{all}");
    assert_eq!(all["approvals"].as_array().unwrap().len(), 200);
}

#[tokio::test]
async fn workflow_rejects_disabled_pinned_agent_at_creation() {
    let srv = start("workflow-disabled-pinned").await;
    let demo = srv.demo_agent();
    let disabled = srv
        .create_agent(json!({
            "name": "Disabled",
            "adapter_type": "generic_cli",
            "config": {"command": demo, "args": ["--mode", "echo", "{{prompt}}"]},
            "capabilities": ["code"],
            "enabled": false
        }))
        .await;
    let (st, body) = srv
        .post(
            "/api/tasks",
            json!({
                "prompt": "pinned disabled",
                "mode": "workflow",
                "nodes": [{
                    "node_key": "a",
                    "name": "A",
                    "prompt": "{{prompt}}",
                    "agent_id": disabled
                }]
            }),
        )
        .await;
    assert_eq!(st, 400, "{body}");
    assert!(
        body["detail"]
            .as_str()
            .unwrap_or("")
            .contains("disabled agent"),
        "{body}"
    );
}

#[tokio::test]
async fn workflow_fails_pinned_node_if_agent_disabled_before_run() {
    let srv = start("workflow-disabled-runtime").await;
    let demo = srv.demo_agent();
    let gate = srv
        .create_agent(demo_cli_agent(
            &demo,
            "Gate",
            &["code"],
            5,
            &["--mode", "sleep", "--sleep-ms", "1200", "--tag", "gate"],
        ))
        .await;
    let target = srv
        .create_agent(demo_cli_agent(
            &demo,
            "Target",
            &["code"],
            5,
            &["--mode", "echo", "--tag", "target"],
        ))
        .await;
    let task_id = srv
        .create_task(json!({
            "title": "disable before node runs",
            "prompt": "two staged nodes",
            "mode": "workflow",
            "nodes": [
                {"node_key": "a", "name": "Gate", "prompt": "{{prompt}}", "agent_id": gate},
                {"node_key": "b", "name": "Target", "prompt": "{{prompt}}", "agent_id": target, "depends_on": ["a"]}
            ]
        }))
        .await;
    let (st, body) = srv
        .patch(&format!("/api/agents/{target}"), json!({"enabled": false}))
        .await;
    assert_eq!(st, 200, "{body}");
    let done = srv
        .wait_task(&task_id, &["completed", "failed"], Duration::from_secs(20))
        .await;
    assert_eq!(done["status"], "failed", "{done}");
    let b = node(&done, "b");
    assert_eq!(b["status"], "failed", "{b}");
    assert!(
        b["error"].as_str().unwrap_or("").contains("disabled"),
        "{b}"
    );
    let runs = done["runs"].as_array().unwrap();
    assert_eq!(
        runs.len(),
        1,
        "disabled node must not launch a run: {runs:?}"
    );
    assert_eq!(runs[0]["agent_id"], gate);
}

#[tokio::test]
async fn agent_names_are_trimmed_and_blank_updates_are_rejected() {
    let srv = start("agent-name").await;
    let demo = srv.demo_agent();
    let mut body = demo_cli_agent(&demo, "  Worker  ", &["general"], 5, &["--mode", "echo"]);
    let id = srv.create_agent(body.take()).await;
    let (_, created) = srv.get(&format!("/api/agents/{id}")).await;
    assert_eq!(created["agent"]["name"], "Worker", "{created}");

    let (st, err) = srv
        .patch(&format!("/api/agents/{id}"), json!({"name": "   "}))
        .await;
    assert_eq!(st, 400, "blank rename must be rejected: {err}");
    let (_, after) = srv.get(&format!("/api/agents/{id}")).await;
    assert_eq!(after["agent"]["name"], "Worker");
}

#[tokio::test]
async fn task_search_and_audit_filter_features() {
    let srv = start("task-search-audit").await;
    let mut tx = srv.state.pool.begin().await.unwrap();
    for (id, title, prompt, agent) in [
        ("t-search-1", "Quarterly Report", "summarize sales", Some("agent-a")),
        ("t-search-2", "Deploy notes", "contains NEEDLE token", Some("agent-b")),
        ("t-search-3", "Unrelated", "plain text", Some("agent-a")),
    ] {
        sqlx::query(
            "INSERT INTO tasks(id, title, prompt, mode, status, priority, agent_id, created_at) VALUES(?, ?, ?, 'auto', 'completed', 0, ?, '2027-01-02T00:00:00.000Z')",
        )
        .bind(id)
        .bind(title)
        .bind(prompt)
        .bind(agent)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO audit_logs(ts, actor, action, resource_type, resource_id, detail) VALUES('2027-01-02T00:00:00.000Z','test','custom.one','task','t1','{}'),('2027-01-02T00:00:01.000Z','test','custom.two','task','t2','{}'),('2027-01-02T00:00:02.000Z','test','custom.one','task','t3','{}')",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let (st, body) = srv.get("/api/tasks?q=needle").await;
    assert_eq!(st, 200, "{body}");
    assert_eq!(body["total"], 1, "{body}");
    assert_eq!(body["tasks"][0]["id"], "t-search-2");

    let (st, body) = srv.get("/api/tasks?agent_id=agent-a&limit=1").await;
    assert_eq!(st, 200, "{body}");
    assert_eq!(body["total"], 2, "{body}");
    assert_eq!(body["tasks"].as_array().unwrap().len(), 1);

    let (st, body) = srv.get("/api/tasks?q=NEEDLE&agent_id=agent-a").await;
    assert_eq!(st, 200, "{body}");
    assert_eq!(body["total"], 0, "{body}");

    let (st, body) = srv.get("/api/audit?action=custom.one&limit=1").await;
    assert_eq!(st, 200, "{body}");
    let logs = body["logs"].as_array().unwrap();
    assert_eq!(logs.len(), 1, "{body}");
    assert_eq!(logs[0]["action"], "custom.one");
    assert_eq!(logs[0]["resource_id"], "t3");
}

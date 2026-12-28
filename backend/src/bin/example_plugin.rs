//! example_plugin — reference sidecar plugin for OrbiCrew's plugin adapter protocol.
//!
//! OrbiCrew runs this binary once per call and writes a single JSON line to stdin:
//!   {"action":"submit","request":{...}} | {"action":"check_auth",...} | {"action":"discover",...}
//! The plugin answers with newline-delimited JSON events / result objects on stdout.

use serde_json::{json, Value};
use std::io::{BufRead, Write};

fn main() {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();

    let mut line = String::new();
    if stdin.lock().read_line(&mut line).is_err() || line.trim().is_empty() {
        return;
    }
    let Ok(req) = serde_json::from_str::<Value>(line.trim()) else {
        let _ = writeln!(
            out,
            "{}",
            json!({"event": "result", "success": false, "error": "invalid JSON request"})
        );
        return;
    };
    let action = req
        .get("action")
        .and_then(|a| a.as_str())
        .unwrap_or("submit");

    match action {
        "check_auth" => {
            let _ = writeln!(
                out,
                "{}",
                json!({"installed": true, "authenticated": true, "detail": "example_plugin sidecar is ready (no credentials required)"})
            );
        }
        "discover" => {
            let _ = writeln!(
                out,
                "{}",
                json!({"capabilities": ["plugin:echo", "plugin:summary"]})
            );
        }
        _ => {
            let request = req.get("request").cloned().unwrap_or(json!({}));
            let prompt = request.get("prompt").and_then(|v| v.as_str()).unwrap_or("");
            let task_id = request
                .get("task_id")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let session_in = request
                .get("session_id")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let prefix = request
                .pointer("/config/prefix")
                .and_then(|v| v.as_str())
                .unwrap_or("[example_plugin]")
                .to_string();

            let _ = writeln!(
                out,
                "{}",
                json!({"event": "log", "message": format!("{prefix} sidecar started for task {task_id}")})
            );
            let _ = writeln!(
                out,
                "{}",
                json!({"event": "status", "message": "processing prompt"})
            );
            std::thread::sleep(std::time::Duration::from_millis(120));
            let _ = writeln!(
                out,
                "{}",
                json!({"event": "log", "message": format!("{prefix} prompt has {} chars", prompt.chars().count())})
            );

            let out_text = format!(
                "{prefix} processed: {}\n(handled by example_plugin — a sidecar plugin loaded without touching core scheduler code)",
                prompt.trim().chars().take(400).collect::<String>()
            );
            let _ = writeln!(
                out,
                "{}",
                json!({
                    "event": "result",
                    "success": true,
                    "output": out_text,
                    "session_id": session_in.unwrap_or_else(|| format!("plugin-{task_id}")),
                    "cost_usd": 0.0,
                    "tokens": 0
                })
            );
        }
    }
    let _ = out.flush();
}

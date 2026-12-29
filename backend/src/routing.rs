//! Capability normalization, prompt-based capability inference and the
//! deterministic capability router used by "auto" scheduling.

use crate::models::{parse_json_or, AgentRow};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub fn normalize_cap(input: &str) -> String {
    let t = input.trim().to_lowercase();
    let mapped = match t.as_str() {
        "coding" | "develop" | "development" | "programming" | "code_generation" | "编程"
        | "开发" | "写代码" | "代码" | "编码" => "code",
        "review" | "code_review" | "审查" | "代码审查" | "评审" | "检查代码" => {
            "review"
        }
        "research" | "investigate" | "search" | "调研" | "研究" | "资料" | "资料研究" | "检索" => {
            "research"
        }
        "writing" | "write" | "report" | "docs" | "doc" | "写作" | "报告" | "整理" | "文档"
        | "总结" => "writing",
        "analysis" | "analyze" | "analyse" | "分析" | "评估" | "对比" => "analysis",
        "test" | "testing" | "qa" | "测试" | "测试用例" => "test",
        "security" | "sec" | "安全" | "安全审计" => "security",
        "planning" | "plan" | "规划" | "计划" => "planning",
        "general" | "chat" | "通用" | "通用问答" => "general",
        _ => return t,
    };
    mapped.to_string()
}

pub fn normalize_caps(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in list {
        let n = normalize_cap(c);
        if !n.is_empty() && !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

pub fn parse_caps(json: &str) -> Vec<String> {
    let v = parse_json_or(json, Value::Array(vec![]));
    let list: Vec<String> = v
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    normalize_caps(&list)
}

pub fn agent_caps(agent: &AgentRow) -> Vec<String> {
    parse_caps(&agent.capabilities)
}

/// Heuristic capability inference from a natural-language prompt.
pub fn infer_capabilities(prompt: &str) -> Vec<String> {
    let p = prompt.to_lowercase();
    let mut caps: Vec<String> = Vec::new();
    let mut add = |c: &str| {
        let n = normalize_cap(c);
        if !caps.contains(&n) {
            caps.push(n);
        }
    };

    if ["审查", "review", "评审", "安全检查", "安全审计"]
        .iter()
        .any(|k| p.contains(k))
    {
        add("review");
    }
    if ["安全"].iter().any(|k| p.contains(k)) {
        add("security");
    }
    if [
        "开发",
        "写代码",
        "实现",
        "编程",
        "重构",
        "修复",
        "bug",
        "fix",
        "code",
        "编码",
    ]
    .iter()
    .any(|k| p.contains(k))
    {
        add("code");
    }
    if ["调研", "研究", "资料", "检索", "搜索", "查一下", "市场资料"]
        .iter()
        .any(|k| p.contains(k))
    {
        add("research");
    }
    if ["整理", "报告", "总结", "写一份", "文档", "方案书", "汇总"]
        .iter()
        .any(|k| p.contains(k))
    {
        add("writing");
    }
    if ["分析", "评估", "对比", "比较"]
        .iter()
        .any(|k| p.contains(k))
    {
        add("analysis");
    }
    if ["测试", "test", "验证"].iter().any(|k| p.contains(k)) {
        add("test");
    }
    if ["计划", "规划", "排期"].iter().any(|k| p.contains(k)) {
        add("planning");
    }
    caps
}

/// Deterministic capability router.
///
/// Skips disabled / unhealthy / excluded / saturated agents. When
/// `required` is non-empty an agent must match at least one capability.
pub fn select_agent(
    agents: &[AgentRow],
    required: &[String],
    running: &HashMap<String, i64>,
    exclude: &HashSet<String>,
) -> Option<(AgentRow, String)> {
    let req = normalize_caps(required);
    let mut best: Option<(AgentRow, String, f64)> = None;

    for agent in agents {
        if agent.enabled == 0 || agent.health == "unhealthy" || exclude.contains(&agent.id) {
            continue;
        }
        let load = *running.get(&agent.id).unwrap_or(&0);
        let limit = agent.concurrency_limit.max(1);
        if load >= limit {
            continue;
        }
        let caps = agent_caps(agent);
        let matched: Vec<&String> = req.iter().filter(|r| caps.contains(r)).collect();
        if !req.is_empty() && matched.is_empty() {
            continue;
        }
        let ratio = if req.is_empty() {
            0.5
        } else {
            matched.len() as f64 / req.len() as f64
        };
        let success_rate = if agent.total_tasks > 0 {
            agent.success_tasks as f64 / agent.total_tasks as f64
        } else {
            0.5
        };
        let load_ratio = load as f64 / limit as f64;
        let health_bonus = if agent.health == "healthy" { 2.0 } else { 0.0 };
        let score = ratio * 100.0 + agent.priority as f64 * 2.0 + success_rate * 10.0
            - load_ratio * 5.0
            + health_bonus;

        let reason = if req.is_empty() {
            format!(
                "no capability requirement; priority={} success_rate={:.0}% load={}/{} score={:.1}",
                agent.priority,
                success_rate * 100.0,
                load,
                limit,
                score
            )
        } else {
            format!(
                "matched [{}] of required [{}]; priority={} load={}/{} score={:.1}",
                matched
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                req.join(", "),
                agent.priority,
                load,
                limit,
                score
            )
        };

        match &best {
            Some((_, _, best_score)) if *best_score >= score => {}
            _ => best = Some((agent.clone(), reason, score)),
        }
    }

    best.map(|(a, r, _)| (a, r))
}

/// True if at least one enabled, non-unhealthy agent could ever run a task
/// with these capability requirements, ignoring current load and exclusions.
pub fn has_capable_agent(agents: &[AgentRow], required: &[String]) -> bool {
    has_eligible_agent(agents, required, &HashSet::new())
}

/// Like [`has_capable_agent`], but also skips excluded agents. Used by the
/// scheduler to distinguish "all capable agents are busy" (wait) from "no
/// agent can ever run this node" (fail fast).
pub fn has_eligible_agent(
    agents: &[AgentRow],
    required: &[String],
    exclude: &HashSet<String>,
) -> bool {
    let req = normalize_caps(required);
    agents.iter().any(|a| {
        a.enabled == 1
            && a.health != "unhealthy"
            && !exclude.contains(&a.id)
            && (req.is_empty() || agent_caps(a).iter().any(|c| req.contains(c)))
    })
}

fn normalize_write_path(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        // Blank entries carry no write scope and must not be mistaken for
        // the workspace root (`*`), which would block all parallel nodes.
        return String::new();
    }
    if matches!(trimmed, "*" | "/" | "." | "./") {
        return "*".to_string();
    }
    let unified = trimmed.replace('\\', "/");
    let absolute = unified.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in unified.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|p| *p != "..") {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        // "/", "/.", "a/.." and similar spellings all denote the workspace root.
        return "*".to_string();
    }
    parts.join("/").to_lowercase()
}

/// Coarse-grained write-set conflict detection for parallel workflow nodes.
/// Empty sets never conflict; `*` (and root paths such as `/` or `.`) conflicts
/// with everything.
pub fn writes_conflict(a: &[String], b: &[String]) -> bool {
    let norm = |paths: &[String]| -> Vec<String> {
        paths
            .iter()
            .map(|p| normalize_write_path(p))
            .filter(|p| !p.is_empty())
            .collect()
    };
    let na = norm(a);
    let nb = norm(b);
    if na.is_empty() || nb.is_empty() {
        return false;
    }
    for nx in &na {
        for ny in &nb {
            if nx == "*" || ny == "*" {
                return true;
            }
            let nx_under_ny = nx.strip_prefix(ny.as_str()).is_some_and(|r| r.starts_with('/'));
            let ny_under_nx = ny.strip_prefix(nx.as_str()).is_some_and(|r| r.starts_with('/'));
            if nx == ny || nx_under_ny || ny_under_nx {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(id: &str, caps: &[&str], priority: i64, limit: i64, health: &str) -> AgentRow {
        AgentRow {
            id: id.into(),
            name: id.into(),
            vendor: "test".into(),
            kind: "cli".into(),
            adapter_type: "generic_cli".into(),
            description: String::new(),
            config: "{}".into(),
            secrets_enc: None,
            secret_keys: "[]".into(),
            capabilities: serde_json::to_string(caps).unwrap(),
            concurrency_limit: limit,
            priority,
            enabled: 1,
            health: health.into(),
            health_detail: None,
            last_health_at: None,
            total_tasks: 0,
            success_tasks: 0,
            failed_tasks: 0,
            total_runtime_ms: 0,
            total_cost_usd: 0.0,
            total_tokens: 0,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn picks_capability_match_over_priority() {
        let agents = vec![
            agent("coder", &["code"], 5, 1, "healthy"),
            agent("writer", &["writing"], 9, 1, "healthy"),
        ];
        let (picked, reason) = select_agent(
            &agents,
            &["coding".into()],
            &HashMap::new(),
            &HashSet::new(),
        )
        .unwrap();
        assert_eq!(picked.id, "coder");
        assert!(reason.contains("matched"));
    }

    #[test]
    fn respects_concurrency_and_exclusions() {
        let agents = vec![
            agent("a", &["code"], 5, 1, "healthy"),
            agent("b", &["code"], 4, 1, "healthy"),
        ];
        let mut running = HashMap::new();
        running.insert("a".to_string(), 1);
        let (picked, _) =
            select_agent(&agents, &["code".into()], &running, &HashSet::new()).unwrap();
        assert_eq!(picked.id, "b");

        let mut exclude = HashSet::new();
        exclude.insert("b".to_string());
        assert!(select_agent(&agents, &["code".into()], &running, &exclude).is_none());
    }

    #[test]
    fn infers_capabilities() {
        let caps = infer_capabilities("请让某个Agent开发接口，并做代码审查");
        assert!(caps.contains(&"code".to_string()));
        assert!(caps.contains(&"review".to_string()));
    }

    #[test]
    fn writes_conflict_works() {
        assert!(writes_conflict(&["src/".into()], &["src/main.rs".into()]));
        assert!(!writes_conflict(&["src/a".into()], &["src/b".into()]));
        assert!(writes_conflict(&["*".into()], &["docs/".into()]));
        assert!(writes_conflict(&["/".into()], &["src/main.rs".into()]));
        assert!(writes_conflict(&[".".into()], &["docs/report.md".into()]));
        assert!(writes_conflict(&["a/..".into()], &["src/main.rs".into()]));
        assert!(writes_conflict(&["/".into()], &["src/main.rs".into()]));
        assert!(!writes_conflict(&[], &["*".into()]));
        // Lexically equivalent spellings must share the same write scope.
        for (left, right) in [
            ("./src", "src/main.rs"),
            ("src//main.rs", "src/"),
            ("src/./lib.rs", "src/lib.rs"),
            ("src/../src/a.rs", "src/a.rs"),
            ("SRC\\main.rs", "src/main.rs"),
            ("/src/", "src"),
            ("./", "docs/report.md"),
        ] {
            assert!(
                writes_conflict(&[left.into()], &[right.into()]),
                "{left:?} must conflict with {right:?}"
            );
        }
        assert!(!writes_conflict(&["src/a.rs".into()], &["src/b.rs".into()]));
        assert!(!writes_conflict(&["../shared/a".into()], &["../shared/b".into()]));
        assert!(writes_conflict(&["../shared/a".into()], &["../shared/a/b".into()]));
        // Blank entries are not workspace-root writes.
        assert!(!writes_conflict(&["".into(), "   ".into()], &["*".into()]));
        assert!(!writes_conflict(&["src/a.rs".into()], &["".into()]));
    }

    #[test]
    fn eligible_agent_ignores_load_but_honors_exclusions() {
        let agents = vec![agent("a", &["code"], 5, 1, "healthy")];
        assert!(has_eligible_agent(
            &agents,
            &["code".into()],
            &HashSet::new()
        ));
        let mut exclude = HashSet::new();
        exclude.insert("a".to_string());
        assert!(!has_eligible_agent(&agents, &["code".into()], &exclude));
    }
}

//! Task planner: decomposes a natural-language task into a DAG of subtasks.
//!
//! Two strategies:
//!   1. Optional LLM planner (any OpenAI-compatible endpoint configured via
//!      ORBICREW_PLANNER_BASE_URL / _API_KEY / _MODEL).
//!   2. Deterministic heuristic planner (works with zero credentials).

use crate::config::Settings;
use crate::models::AgentRow;
use crate::routing::infer_capabilities;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanNode {
    pub node_key: String,
    pub name: String,
    pub prompt: String,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub required_capabilities: Vec<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub writes: Vec<String>,
    #[serde(default)]
    pub max_retries: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub source: String,
    pub explanation: String,
    pub nodes: Vec<PlanNode>,
}

fn role_keywords(cap: &str) -> &'static [&'static str] {
    match cap {
        "code" => &[
            "开发",
            "写代码",
            "编写",
            "实现",
            "编程",
            "编码",
            "重构",
            "修复",
            "develop",
            "implement",
            "code",
        ],
        "review" => &["审查", "review", "评审", "检查代码", "代码审查"],
        "research" => &["调研", "研究", "资料", "查阅", "检索", "搜索", "research"],
        "writing" => &[
            "整理", "报告", "总结", "撰写", "文档", "写作", "汇总", "write",
        ],
        "analysis" => &["分析", "评估", "对比", "比较", "analyze"],
        "test" => &["测试", "test", "验证"],
        "security" => &["安全", "security"],
        _ => &[],
    }
}

pub fn agent_mention_tokens(a: &AgentRow) -> Vec<String> {
    let mut t = vec![a.name.to_lowercase(), a.vendor.to_lowercase()];
    match a.adapter_type.to_lowercase().as_str() {
        "codex" => t.push("codex".into()),
        "claude_code" => t.push("claude".into()),
        "qwen_code" => {
            t.push("qwen".into());
            t.push("千问".into());
            t.push("通义".into());
        }
        "workbuddy" => {
            t.push("workbuddy".into());
            t.push("codebuddy".into());
        }
        "opencode" => t.push("opencode".into()),
        _ => {}
    }
    let v = a.vendor.to_lowercase();
    if v.contains("openai") {
        t.push("codex".into());
    }
    if v.contains("anthropic") {
        t.push("claude".into());
    }
    if v.contains("alibaba") || v.contains("qwen") || v.contains("aliyun") || v.contains("阿里") {
        t.push("qwen".into());
        t.push("千问".into());
        t.push("通义".into());
    }
    if v.contains("bytedance") || v.contains("doubao") || v.contains("volc") || v.contains("字节")
    {
        t.push("豆包".into());
        t.push("doubao".into());
    }
    if v.contains("tencent") || v.contains("workbuddy") || v.contains("腾讯") {
        t.push("workbuddy".into());
    }
    t.retain(|s| {
        let n = s.chars().count();
        !s.is_empty() && s != "custom" && n >= 2 && (n >= 3 || !s.is_ascii())
    });
    t.sort();
    t.dedup();
    t
}

fn find_agent_mention(segment_lower: &str, agents: &[AgentRow]) -> Option<String> {
    for a in agents.iter().filter(|a| a.enabled == 1) {
        for tok in agent_mention_tokens(a) {
            if segment_lower.contains(&tok) {
                return Some(a.id.clone());
            }
        }
    }
    None
}

/// Assign an agent explicitly mentioned in the prompt to the subtask role.
pub fn assign_agent_by_role(
    prompt: &str,
    agents: &[AgentRow],
    caps: &[String],
    node_key: &str,
) -> Option<String> {
    let segments: Vec<&str> = prompt
        .split(['，', ',', '；', ';', '。', '\n', '！', '!'])
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    // The node's primary capability decides which role keyword counts, e.g. a
    // review node (["review","code"]) must match "审查" mentions, not "开发" ones.
    let primary = caps.first().map(|c| c.as_str()).unwrap_or("");
    let mut role_kws: Vec<&str> = role_keywords(primary).to_vec();
    if role_kws.is_empty() {
        role_kws = caps
            .iter()
            .flat_map(|c| role_keywords(c))
            .copied()
            .collect();
    }

    // 1) segment contains both a role keyword and an agent mention
    for seg in &segments {
        let sl = seg.to_lowercase();
        if role_kws.iter().any(|k| sl.contains(k)) {
            if let Some(id) = find_agent_mention(&sl, agents) {
                return Some(id);
            }
        }
    }
    // 2) node_key fallback: segment mentions the node key (e.g. "汇总")
    let key_hint = match node_key {
        "summary" | "final" => "汇总",
        "review" => "审查",
        "dev" => "开发",
        "research" => "调研",
        _ => "",
    };
    if !key_hint.is_empty() {
        for seg in &segments {
            let sl = seg.to_lowercase();
            if sl.contains(key_hint) {
                if let Some(id) = find_agent_mention(&sl, agents) {
                    return Some(id);
                }
            }
        }
    }
    None
}

fn has_any(lower: &str, keys: &[&str]) -> bool {
    keys.iter().any(|k| lower.contains(k))
}

/// Deterministic heuristic planner — always available, no credentials needed.
pub fn heuristic_plan(prompt: &str, agents: &[AgentRow]) -> Plan {
    let lower = prompt.to_lowercase();
    let has_review = has_any(&lower, &["审查", "review", "评审", "代码审查"]);
    let has_code = has_any(
        &lower,
        &[
            "开发",
            "写代码",
            "编写代码",
            "实现",
            "编程",
            "重构",
            "修复",
            "develop",
            "implement",
        ],
    );
    let has_research = has_any(
        &lower,
        &["调研", "研究", "资料", "检索", "搜索", "research"],
    );
    let has_writing = has_any(
        &lower,
        &["整理", "报告", "总结", "撰写", "文档", "写作", "汇总"],
    );
    let parallel_hint = has_any(
        &lower,
        &[
            "三个",
            "3 个",
            "3个",
            "多种方案",
            "并行",
            "同时启动",
            "同时分析",
            "不同技术方案",
            "多个方案",
        ],
    );

    let mut nodes: Vec<PlanNode> = Vec::new();
    let explanation: String;

    if parallel_hint && has_any(&lower, &["方案", "策略", "角度", "技术路线"]) {
        explanation = "检测到并行多方案分析意图：拆为 3 个并行分析节点 + 1 个汇总节点".into();
        for i in 1..=3 {
            nodes.push(PlanNode {
                node_key: format!("strategy_{i}"),
                name: format!("方案分析 {i}"),
                prompt: format!(
                    "{{{{prompt}}}}\n\n你是并行分析小组的第 {i} 位成员。请独立从「第 {i} 号视角」给出方案分析，避免与其他成员重复，输出结构化的结论、优缺点与建议。"
                ),
                agent_id: None,
                required_capabilities: vec!["analysis".into(), "research".into()],
                depends_on: vec![],
                writes: vec![],
                max_retries: None,
            });
        }
        nodes.push(PlanNode {
            node_key: "summary".into(),
            name: "汇总结果".into(),
            prompt: "请综合以下三份独立分析结果，输出统一的最终报告（包含共识、分歧和推荐结论）。\n\n=== 分析 1 ===\n{{nodes.strategy_1.result}}\n\n=== 分析 2 ===\n{{nodes.strategy_2.result}}\n\n=== 分析 3 ===\n{{nodes.strategy_3.result}}".into(),
            agent_id: None,
            required_capabilities: vec!["writing".into(), "analysis".into()],
            depends_on: vec!["strategy_1".into(), "strategy_2".into(), "strategy_3".into()],
            writes: vec![],
            max_retries: None,
        });
    } else if has_review && has_code {
        explanation = "检测到「开发 + 审查」协作意图：dev → review 串行工作流".into();
        nodes.push(PlanNode {
            node_key: "dev".into(),
            name: "开发实现".into(),
            prompt: "{{prompt}}".into(),
            agent_id: None,
            required_capabilities: vec!["code".into()],
            depends_on: vec![],
            writes: vec!["*".into()],
            max_retries: None,
        });
        nodes.push(PlanNode {
            node_key: "review".into(),
            name: "代码审查".into(),
            prompt: "请对以下开发成果进行代码审查：指出缺陷、风险与具体修改建议；如无问题请明确说明通过。你也可以检查工作区内的实际文件改动。\n\n原始任务：\n{{prompt}}\n\n开发结果：\n{{nodes.dev.result}}".into(),
            agent_id: None,
            required_capabilities: vec!["review".into(), "code".into()],
            depends_on: vec!["dev".into()],
            writes: vec![],
            max_retries: None,
        });
    } else if has_research && has_writing {
        explanation = "检测到「调研 + 整理」协作意图：research → writing 串行工作流".into();
        nodes.push(PlanNode {
            node_key: "research".into(),
            name: "资料研究".into(),
            prompt: "{{prompt}}".into(),
            agent_id: None,
            required_capabilities: vec!["research".into()],
            depends_on: vec![],
            writes: vec![],
            max_retries: None,
        });
        nodes.push(PlanNode {
            node_key: "writing".into(),
            name: "整理报告".into(),
            prompt: "请基于以下研究结果，按要求整理成最终交付文本。\n\n原始任务：\n{{prompt}}\n\n研究结果：\n{{nodes.research.result}}".into(),
            agent_id: None,
            required_capabilities: vec!["writing".into()],
            depends_on: vec!["research".into()],
            writes: vec![],
            max_retries: None,
        });
    } else {
        explanation = "单节点任务：按任务内容推断能力并自动路由".into();
        nodes.push(PlanNode {
            node_key: "main".into(),
            name: "任务执行".into(),
            prompt: "{{prompt}}".into(),
            agent_id: None,
            required_capabilities: infer_capabilities(prompt),
            depends_on: vec![],
            writes: vec![],
            max_retries: None,
        });
    }

    for n in &mut nodes {
        if n.agent_id.is_none() {
            n.agent_id =
                assign_agent_by_role(prompt, agents, &n.required_capabilities, &n.node_key);
        }
    }

    Plan {
        source: "heuristic".into(),
        explanation,
        nodes,
    }
}

fn strip_code_fence(s: &str) -> String {
    let t = s.trim();
    if let Some(rest) = t.strip_prefix("```") {
        let rest = rest.trim_start_matches(|c: char| c.is_ascii_alphabetic());
        let rest = rest.trim_start_matches('\n');
        if let Some(end) = rest.rfind("```") {
            return rest[..end].trim().to_string();
        }
    }
    t.to_string()
}

pub fn validate_plan_nodes(nodes: Vec<PlanNode>) -> Result<Vec<PlanNode>, String> {
    if nodes.is_empty() {
        return Err("plan has no nodes".into());
    }
    let mut seen = HashSet::new();
    let mut nodes = nodes;
    for n in &mut nodes {
        let key = n.node_key.trim().to_string();
        if key.is_empty() {
            return Err("node_key must not be empty".into());
        }
        if !seen.insert(key.clone()) {
            return Err(format!("duplicate node_key: {key}"));
        }
        n.node_key = key;
    }
    let mut out = nodes;
    for n in &mut out {
        // Drop unknown/self references and deduplicate repeated dependencies:
        // the Kahn pass below counts `depends_on.len()`, so a duplicate would
        // leave a permanent in-degree and report a false dependency cycle.
        // Keys are trimmed consistently so `" dev "` in depends_on still
        // resolves to node_key `"dev"` instead of being silently discarded.
        let mut unique = HashSet::new();
        let deps: Vec<String> = n
            .depends_on
            .iter()
            .filter_map(|d| {
                let d = d.trim();
                if seen.contains(d) && d != n.node_key && unique.insert(d.to_string()) {
                    Some(d.to_string())
                } else {
                    None
                }
            })
            .collect();
        n.depends_on = deps;
        if n.prompt.trim().is_empty() {
            n.prompt = "{{prompt}}".into();
        }
        let name = n.name.trim();
        n.name = if name.is_empty() {
            n.node_key.clone()
        } else {
            name.to_string()
        };
    }
    // cycle check (Kahn)
    let mut indeg: std::collections::HashMap<String, usize> = out
        .iter()
        .map(|n| (n.node_key.clone(), n.depends_on.len()))
        .collect();
    let mut queue: Vec<String> = out
        .iter()
        .filter(|n| n.depends_on.is_empty())
        .map(|n| n.node_key.clone())
        .collect();
    let mut visited = 0usize;
    while let Some(k) = queue.pop() {
        visited += 1;
        for n in &out {
            if n.depends_on.contains(&k) {
                if let Some(d) = indeg.get_mut(&n.node_key) {
                    *d -= 1;
                    if *d == 0 {
                        queue.push(n.node_key.clone());
                    }
                }
            }
        }
    }
    if visited != out.len() {
        return Err("plan contains a dependency cycle".into());
    }
    Ok(out)
}

/// Optional LLM planner using an OpenAI-compatible chat completions endpoint.
pub async fn llm_plan(
    http: &reqwest::Client,
    settings: &Settings,
    prompt: &str,
    agents: &[AgentRow],
) -> Option<Plan> {
    let base = settings.planner_base_url.as_deref()?;
    let model = settings.planner_model.as_deref()?;
    let url = if base.ends_with("/chat/completions") {
        base.to_string()
    } else {
        format!("{}/chat/completions", base.trim_end_matches('/'))
    };
    let agent_list: Vec<Value> = agents
        .iter()
        .filter(|a| a.enabled == 1)
        .map(|a| json!({"id": a.id, "name": a.name, "vendor": a.vendor, "capabilities": crate::routing::parse_caps(&a.capabilities)}))
        .collect();
    let system = format!(
        "You are the task planner of OrbiCrew, a multi-agent orchestration workbench. \
Decompose the user's task into a DAG of subtasks that can be executed by external agents. \
Available agents (match required_capabilities to their capabilities, or set agent_id to pin one): {}. \
Return ONLY a JSON object: {{\"explanation\":\"...\",\"nodes\":[{{\"node_key\":\"snake_case\",\"name\":\"...\",\"prompt\":\"...\",\"agent_id\":null,\"required_capabilities\":[\"code\"],\"depends_on\":[],\"writes\":[]}}]}}. \
In prompts you may reference the original request with {{{{prompt}}}} and upstream results with {{{{nodes.<node_key>.result}}}}. Keep it minimal (1-5 nodes).",
        serde_json::to_string(&agent_list).unwrap_or_default()
    );
    let body = json!({
        "model": model,
        "temperature": 0.2,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": prompt}
        ]
    });
    let mut req = http.post(&url).timeout(Duration::from_secs(60)).json(&body);
    if let Some(k) = &settings.planner_api_key {
        req = req.bearer_auth(k);
    }
    let resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let v: Value = resp.json().await.ok()?;
    let content = v.pointer("/choices/0/message/content")?.as_str()?;
    let cleaned = strip_code_fence(content);
    let parsed: Value = serde_json::from_str(&cleaned).ok()?;
    let nodes_val = parsed.get("nodes")?.clone();
    let nodes: Vec<PlanNode> = serde_json::from_value(nodes_val).ok()?;
    let nodes = validate_plan_nodes(nodes).ok()?;
    Some(Plan {
        source: "llm".into(),
        explanation: parsed
            .get("explanation")
            .and_then(|e| e.as_str())
            .unwrap_or("LLM planner")
            .to_string(),
        nodes,
    })
}

pub async fn plan_task(
    http: &reqwest::Client,
    settings: &Settings,
    prompt: &str,
    agents: &[AgentRow],
) -> Plan {
    if settings.planner_configured() {
        if let Some(plan) = llm_plan(http, settings, prompt, agents).await {
            return plan;
        }
    }
    heuristic_plan(prompt, agents)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::AgentRow;

    fn agent(id: &str, name: &str, adapter: &str, caps: &[&str]) -> AgentRow {
        AgentRow {
            id: id.into(),
            name: name.into(),
            vendor: "test".into(),
            kind: "cli".into(),
            adapter_type: adapter.into(),
            description: String::new(),
            config: "{}".into(),
            secrets_enc: None,
            secret_keys: "[]".into(),
            capabilities: serde_json::to_string(caps).unwrap(),
            concurrency_limit: 1,
            priority: 5,
            enabled: 1,
            health: "healthy".into(),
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
    fn dev_review_plan_assigns_mentions() {
        let agents = vec![
            agent("a_codex", "Codex Dev", "codex", &["code"]),
            agent(
                "a_claude",
                "Claude Code",
                "claude_code",
                &["review", "code"],
            ),
        ];
        let plan = heuristic_plan("让 Codex 开发代码，让 Claude Code 审查代码", &agents);
        assert_eq!(plan.nodes.len(), 2);
        assert_eq!(plan.nodes[0].node_key, "dev");
        assert_eq!(plan.nodes[0].agent_id.as_deref(), Some("a_codex"));
        assert_eq!(plan.nodes[1].node_key, "review");
        assert!(plan.nodes[1].depends_on.contains(&"dev".to_string()));
        assert_eq!(plan.nodes[1].agent_id.as_deref(), Some("a_claude"));
    }

    #[test]
    fn parallel_plan_has_three_and_summary() {
        let plan = heuristic_plan("请同时启动三个 Agent 分析不同的技术方案，最后汇总结果", &[]);
        assert_eq!(plan.nodes.len(), 4);
        assert_eq!(plan.nodes[3].depends_on.len(), 3);
        assert!(validate_plan_nodes(plan.nodes).is_ok());
    }

    #[test]
    fn repeated_dependencies_are_deduplicated_without_false_cycle() {
        let nodes = vec![
            PlanNode {
                node_key: "a".into(),
                name: "a".into(),
                prompt: "p".into(),
                agent_id: None,
                required_capabilities: vec![],
                depends_on: vec![],
                writes: vec![],
                max_retries: None,
            },
            PlanNode {
                node_key: "b".into(),
                name: "b".into(),
                prompt: "p".into(),
                agent_id: None,
                required_capabilities: vec![],
                depends_on: vec!["a".into(), "a".into(), "missing".into(), "b".into()],
                writes: vec![],
                max_retries: None,
            },
        ];
        let normalized = validate_plan_nodes(nodes).expect("acyclic plan must validate");
        assert_eq!(normalized[1].depends_on, vec!["a".to_string()]);
    }

    #[test]
    fn whitespace_keys_and_dependencies_are_normalized_or_rejected() {
        let node = |key: &str, deps: &[&str]| PlanNode {
            node_key: key.into(),
            name: "  ".into(),
            prompt: "  ".into(),
            agent_id: None,
            required_capabilities: vec![],
            depends_on: deps.iter().map(|s| s.to_string()).collect(),
            writes: vec![],
            max_retries: None,
        };
        let normalized = validate_plan_nodes(vec![
            node(" dev ", &[]),
            node(" review ", &[" dev ", " dev", "missing"]),
        ])
        .expect("trimmed plan must validate");
        assert_eq!(normalized[0].node_key, "dev");
        assert_eq!(normalized[0].name, "dev");
        assert_eq!(normalized[0].prompt, "{{prompt}}");
        assert_eq!(normalized[1].node_key, "review");
        assert_eq!(normalized[1].depends_on, vec!["dev".to_string()]);
        assert!(validate_plan_nodes(vec![node("dev", &[]), node(" dev ", &[])]).is_err());
    }

    #[test]
    fn rejects_cycle() {
        let nodes = vec![
            PlanNode {
                node_key: "a".into(),
                name: "a".into(),
                prompt: "p".into(),
                agent_id: None,
                required_capabilities: vec![],
                depends_on: vec!["b".into()],
                writes: vec![],
                max_retries: None,
            },
            PlanNode {
                node_key: "b".into(),
                name: "b".into(),
                prompt: "p".into(),
                agent_id: None,
                required_capabilities: vec![],
                depends_on: vec!["a".into()],
                writes: vec![],
                max_retries: None,
            },
        ];
        assert!(validate_plan_nodes(nodes).is_err());
    }
}

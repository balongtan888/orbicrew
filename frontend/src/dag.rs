//! Hand-written SVG DAG renderer for workflow tasks (pure Rust, no JS libraries).

use crate::dom::esc;
use crate::pages::str_list;
use serde_json::Value;
use std::collections::HashMap;

const NODE_W: f64 = 216.0;
const NODE_H: f64 = 64.0;
const HGAP: f64 = 64.0;
const VGAP: f64 = 28.0;
const PAD: f64 = 18.0;

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let t: String = s.chars().take(n).collect();
        format!("{t}…")
    }
}

pub fn render_dag(nodes: &[Value]) -> String {
    let n = nodes.len();
    if n == 0 {
        return String::new();
    }
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut keys: Vec<String> = Vec::new();
    for (i, node) in nodes.iter().enumerate() {
        let k = node
            .get("node_key")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        index.insert(k.clone(), i);
        keys.push(k);
    }
    let deps: Vec<Vec<usize>> = (0..n)
        .map(|i| {
            str_list(nodes[i].get("depends_on"))
                .iter()
                .filter_map(|d| index.get(d).copied())
                .filter(|&j| j != i)
                .collect()
        })
        .collect();

    // Longest-path layering (bounded relaxation).
    let mut level = vec![0usize; n];
    for _ in 0..n {
        for i in 0..n {
            let mut l = level[i];
            for &d in &deps[i] {
                l = l.max(level[d].saturating_add(1));
            }
            level[i] = l.min(n.saturating_sub(1));
        }
    }
    let max_level = level.iter().copied().max().unwrap_or(0);
    let mut columns: Vec<Vec<usize>> = vec![Vec::new(); max_level + 1];
    for i in 0..n {
        columns[level[i]].push(i);
    }
    let col_height = |c: &Vec<usize>| -> f64 {
        if c.is_empty() {
            0.0
        } else {
            c.len() as f64 * NODE_H + (c.len() as f64 - 1.0) * VGAP
        }
    };
    let max_col_h = columns.iter().map(&col_height).fold(NODE_H, f64::max);
    let total_w = PAD * 2.0 + (max_level as f64 + 1.0) * NODE_W + max_level as f64 * HGAP;
    let total_h = PAD * 2.0 + max_col_h;

    let mut pos: Vec<(f64, f64)> = vec![(0.0, 0.0); n];
    for (l, col) in columns.iter().enumerate() {
        if col.is_empty() {
            continue;
        }
        let ch = col_height(col);
        let y0 = PAD + (max_col_h - ch) / 2.0;
        let x = PAD + l as f64 * (NODE_W + HGAP);
        for (k, &i) in col.iter().enumerate() {
            pos[i] = (x, y0 + k as f64 * (NODE_H + VGAP));
        }
    }

    let mut edges = String::new();
    for i in 0..n {
        let (tx, ty) = pos[i];
        for &d in &deps[i] {
            let (sx, sy) = pos[d];
            let x1 = sx + NODE_W;
            let y1 = sy + NODE_H / 2.0;
            let x2 = tx;
            let y2 = ty + NODE_H / 2.0;
            let c = ((x2 - x1).max(24.0)) * 0.5;
            edges.push_str(&format!(
                r#"<path d="M {x1:.1} {y1:.1} C {cx1:.1} {y1:.1}, {cx2:.1} {y2:.1}, {x2:.1} {y2:.1}" class="dag-edge" marker-end="url(#dag-arrow)"/>"#,
                cx1 = x1 + c,
                cx2 = x2 - c
            ));
        }
    }

    let mut body = String::new();
    for (i, node) in nodes.iter().enumerate() {
        let (x, y) = pos[i];
        let status = node
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("pending");
        let name = node
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or(keys[i].as_str());
        let agent = node
            .get("agent_name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("自动路由");
        let attempt = node.get("attempt").and_then(|v| v.as_i64()).unwrap_or(0);
        let sub = if attempt > 1 {
            format!(
                "{agent} · {} · 第{attempt}次",
                crate::pages::status_label(status)
            )
        } else {
            format!("{agent} · {}", crate::pages::status_label(status))
        };
        body.push_str(&format!(
            r#"<g class="dag-node dag-st-{status}"><rect x="{x:.1}" y="{y:.1}" width="{NODE_W}" height="{NODE_H}" rx="12" class="dag-rect"/><circle cx="{cx:.1}" cy="{cy:.1}" r="5" class="dag-dot"/><text x="{tx:.1}" y="{ty:.1}" class="dag-title">{title}</text><text x="{sx:.1}" y="{sy:.1}" class="dag-sub">{sub}</text></g>"#,
            cx = x + 18.0,
            cy = y + 22.0,
            tx = x + 30.0,
            ty = y + 26.0,
            title = esc(&truncate(name, 15)),
            sx = x + 14.0,
            sy = y + 48.0,
            sub = esc(&truncate(&sub, 24)),
            status = esc(status),
        ));
    }

    format!(
        r##"<svg class="dag-svg" viewBox="0 0 {total_w:.0} {total_h:.0}" xmlns="http://www.w3.org/2000/svg" role="img" aria-label="workflow DAG"><defs><marker id="dag-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M 0 0 L 10 5 L 0 10 z" fill="#475569"/></marker></defs>{edges}{body}</svg>"##
    )
}

//! Minimal DOM helpers for the hand-written Rust/WASM UI.

use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlInputElement, HtmlSelectElement, HtmlTextAreaElement};

pub fn window() -> web_sys::Window {
    web_sys::window().expect("no window")
}

pub fn document() -> web_sys::Document {
    window().document().expect("no document")
}

pub fn by_id(id: &str) -> Option<Element> {
    document().get_element_by_id(id)
}

pub fn set_html(id: &str, html: &str) {
    if let Some(el) = by_id(id) {
        el.set_inner_html(html);
    }
}

pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub fn attr(el: &Element, name: &str) -> String {
    el.get_attribute(name).unwrap_or_default()
}

pub fn input_val(id: &str) -> String {
    by_id(id)
        .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
        .map(|e| e.value())
        .unwrap_or_default()
}

pub fn textarea_val(id: &str) -> String {
    by_id(id)
        .and_then(|e| e.dyn_into::<HtmlTextAreaElement>().ok())
        .map(|e| e.value())
        .unwrap_or_default()
}

pub fn select_val(id: &str) -> String {
    by_id(id)
        .and_then(|e| e.dyn_into::<HtmlSelectElement>().ok())
        .map(|e| e.value())
        .unwrap_or_default()
}

pub fn checkbox_checked(id: &str) -> bool {
    by_id(id)
        .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
        .map(|e| e.checked())
        .unwrap_or(false)
}

pub fn set_value(id: &str, value: &str) {
    if let Some(el) = by_id(id) {
        if let Ok(input) = el.clone().dyn_into::<HtmlInputElement>() {
            input.set_value(value);
        } else if let Ok(ta) = el.clone().dyn_into::<HtmlTextAreaElement>() {
            ta.set_value(value);
        } else if let Ok(sel) = el.dyn_into::<HtmlSelectElement>() {
            sel.set_value(value);
        }
    }
}

pub fn scroll_bottom(id: &str) {
    if let Some(el) = by_id(id) {
        el.set_scroll_top(el.scroll_height());
    }
}

/// Format an RFC3339 timestamp in the browser's local timezone: "12-27 22:41:01".
pub fn fmt_ts(iso: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(iso) {
        Ok(dt) => dt
            .with_timezone(&chrono::Local)
            .format("%m-%d %H:%M:%S")
            .to_string(),
        Err(_) => iso.chars().take(19).collect(),
    }
}

/// Short time only: "22:41:01".
pub fn fmt_hms(iso: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(iso) {
        Ok(dt) => dt
            .with_timezone(&chrono::Local)
            .format("%H:%M:%S")
            .to_string(),
        Err(_) => iso.chars().skip(11).take(8).collect(),
    }
}

/// Relative "x 分钟前" for recent timestamps, otherwise short date-time.
pub fn fmt_rel(iso: &str) -> String {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(iso) {
        let secs = (chrono::Utc::now() - dt.with_timezone(&chrono::Utc)).num_seconds();
        if secs < 0 {
            return fmt_ts(iso);
        }
        if secs < 60 {
            return format!("{secs} 秒前");
        }
        if secs < 3600 {
            return format!("{} 分钟前", secs / 60);
        }
        if secs < 86400 {
            return format!("{} 小时前", secs / 3600);
        }
        return dt
            .with_timezone(&chrono::Local)
            .format("%m-%d %H:%M")
            .to_string();
    }
    iso.chars().take(16).collect()
}

pub fn fmt_ms(ms: i64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        format!("{}m{}s", ms / 60000, (ms % 60000) / 1000)
    }
}

pub fn fmt_money(v: f64) -> String {
    if v == 0.0 {
        "—".into()
    } else if v < 0.01 {
        format!("${v:.4}")
    } else {
        format!("${v:.2}")
    }
}

/// Escape for safe inclusion in an HTML attribute holding JSON.
#[allow(dead_code)]
pub fn attr_json(s: &str) -> String {
    esc(s)
}

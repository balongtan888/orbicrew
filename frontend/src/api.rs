//! Thin fetch wrapper over the OrbiCrew REST API.

use js_sys::{Promise, Reflect};
use serde_json::{json, Value};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::{Headers, Request, RequestInit, Response};

fn err_text(e: wasm_bindgen::JsValue) -> String {
    e.as_string()
        .or_else(|| {
            Reflect::get(&e, &wasm_bindgen::JsValue::from_str("message"))
                .ok()
                .and_then(|m| m.as_string())
        })
        .unwrap_or_else(|| "network error".to_string())
}

pub async fn request(method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
    let token = crate::state::token();
    let headers = Headers::new().map_err(|_| "failed to create headers".to_string())?;
    headers.set("Content-Type", "application/json").ok();
    if !token.is_empty() {
        headers
            .set("Authorization", &format!("Bearer {token}"))
            .ok();
    }
    let opts = RequestInit::new();
    opts.set_method(method);
    opts.set_headers(&headers);
    if let Some(b) = body {
        opts.set_body(&wasm_bindgen::JsValue::from_str(&b.to_string()));
    }
    let win = crate::dom::window();
    let req =
        Request::new_with_str_and_init(path, &opts).map_err(|e| format!("request error: {e:?}"))?;
    let resp_val = JsFuture::from(win.fetch_with_request(&req))
        .await
        .map_err(|e| err_text(e))?;
    let resp: Response = resp_val
        .dyn_into()
        .map_err(|_| "invalid response".to_string())?;
    let status = resp.status();
    let text_promise: Promise = resp.text().map_err(|e| format!("{e:?}"))?;
    let text_val = JsFuture::from(text_promise)
        .await
        .map_err(|e| err_text(e))?;
    let text = text_val.as_string().unwrap_or_default();
    let parsed: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({"detail": text}));
    if status == 401 {
        crate::state::clear_token();
        return Err("UNAUTHORIZED".to_string());
    }
    if status >= 400 {
        let detail = parsed
            .get("detail")
            .and_then(|d| d.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("HTTP {status}"));
        return Err(detail);
    }
    Ok(parsed)
}

pub async fn get(path: &str) -> Result<Value, String> {
    request("GET", path, None).await
}

pub async fn post(path: &str, body: Value) -> Result<Value, String> {
    request("POST", path, Some(body)).await
}

pub async fn put(path: &str, body: Value) -> Result<Value, String> {
    request("PUT", path, Some(body)).await
}

pub async fn patch(path: &str, body: Value) -> Result<Value, String> {
    request("PATCH", path, Some(body)).await
}

pub async fn delete(path: &str) -> Result<Value, String> {
    request("DELETE", path, None).await
}

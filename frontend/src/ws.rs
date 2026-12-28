//! Realtime WebSocket connection to `/api/ws` (broadcast events from the server).

use std::cell::RefCell;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{MessageEvent, WebSocket};

type KeepAliveMessageClosures = RefCell<Vec<Closure<dyn FnMut(MessageEvent)>>>;

thread_local! {
    static SOCKET: RefCell<Option<WebSocket>> = const { RefCell::new(None) };
    static KEEP_ALIVE: RefCell<Vec<Closure<dyn FnMut()>>> = RefCell::new(Vec::new());
    static KEEP_ALIVE_MSG: KeepAliveMessageClosures = RefCell::new(Vec::new());
}

pub fn connect() {
    if let Some(existing) = SOCKET.with(|s| s.borrow().clone()) {
        let st = existing.ready_state();
        if st == WebSocket::CONNECTING || st == WebSocket::OPEN {
            return;
        }
    }
    let loc = crate::dom::window().location();
    let proto = if loc.protocol().unwrap_or_default() == "https:" {
        "wss"
    } else {
        "ws"
    };
    let host = loc.host().unwrap_or_else(|_| "127.0.0.1:8000".into());
    let token = crate::state::token();
    let url = if token.is_empty() {
        format!("{proto}://{host}/api/ws")
    } else {
        format!("{proto}://{host}/api/ws?token={token}")
    };
    let Ok(ws) = WebSocket::new(&url) else {
        schedule_reconnect();
        return;
    };

    let onopen = Closure::<dyn FnMut()>::new(move || {
        crate::state::with(|s| s.connected = true);
        crate::router::render_sidebar();
    });
    ws.set_onopen(Some(onopen.as_ref().unchecked_ref()));

    let onmessage = Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
        if let Some(txt) = e.data().as_string() {
            handle_message(&txt);
        }
    });
    ws.set_onmessage(Some(onmessage.as_ref().unchecked_ref()));

    let onclose = Closure::<dyn FnMut()>::new(move || {
        crate::state::with(|s| s.connected = false);
        crate::router::render_sidebar();
        schedule_reconnect();
    });
    ws.set_onclose(Some(onclose.as_ref().unchecked_ref()));

    SOCKET.with(|s| *s.borrow_mut() = Some(ws));
    KEEP_ALIVE.with(|h| {
        let mut h = h.borrow_mut();
        h.clear();
        h.push(onopen);
        h.push(onclose);
    });
    KEEP_ALIVE_MSG.with(|h| {
        let mut h = h.borrow_mut();
        h.clear();
        h.push(onmessage);
    });
}

fn schedule_reconnect() {
    let cb = Closure::once_into_js(|| {
        crate::ws::connect();
    });
    let _ = crate::dom::window()
        .set_timeout_with_callback_and_timeout_and_arguments_0(cb.unchecked_ref(), 3000);
}

fn handle_message(txt: &str) {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(txt) else {
        return;
    };
    if let Some("event") = v.get("type").and_then(|t| t.as_str()) {
        if let Some(ev) = v.get("event") {
            crate::router::on_live_event(ev);
        }
    }
}

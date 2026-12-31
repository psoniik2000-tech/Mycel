//! The same Rust views and event handlers run in the desktop and Android WebView.
use maud::{Html as Markup, html};
use serde_json::{Value, json};
use std::cell::RefCell;
use wasm_bindgen::prelude::*;

mod auth;
mod call;
mod chat;
mod events;
mod inbox;
mod media;
mod model;
mod settings;
use events::{enter_main, open_chat, paint, refresh};
use model::*;
type Result<T = ()> = std::result::Result<T, String>;

#[wasm_bindgen(js_namespace = mycel)]
extern "C" {
    #[wasm_bindgen(catch)]
    async fn request(command: &str, payload: &str) -> std::result::Result<JsValue, JsValue>;
    fn patch(part: &str, markup: &str);
    fn storage(key: &str) -> Option<String>;
    fn save(key: &str, value: Option<&str>);
    fn effect(name: &str, data: &str) -> String;
    fn later(event: &str, data: &str, ms: u32);
    fn now() -> f64;
}

async fn invoke(cmd: &str, args: Value) -> Result<Value> {
    let v = request(cmd, &args.to_string()).await.map_err(|e| {
        e.as_string()
            .unwrap_or_else(|| format!("Не удалось выполнить {cmd}"))
    })?;
    serde_json::from_str(&v.as_string().unwrap_or_default()).map_err(|e| e.to_string())
}

fn emit(name: &str, data: Value) -> String {
    effect(name, &data.to_string())
}

fn queue(name: &str, data: Value, ms: u32) {
    later(name, &data.to_string(), ms)
}

fn time() -> u64 {
    now() as u64
}

trait Fields {
    fn s(&self, key: &str) -> &str;
    fn b(&self, key: &str) -> bool;
    fn n(&self, key: &str) -> u64;
    fn list(&self) -> &[Value];
}
impl Fields for Value {
    fn s(&self, key: &str) -> &str {
        self[key].as_str().unwrap_or_default()
    }
    fn b(&self, key: &str) -> bool {
        self[key].as_bool().unwrap_or_default()
    }
    fn n(&self, key: &str) -> u64 {
        self[key].as_u64().unwrap_or_default()
    }
    fn list(&self) -> &[Value] {
        self.as_array().map(Vec::as_slice).unwrap_or_default()
    }
}

fn icon(name: &str, size: u16) -> Markup {
    html! {
        svg class=(format!("lucide lucide-{name}")) width=(size) height=(size) viewBox="0 0 24 24"
            stroke="currentColor" fill="none" stroke-width="2" stroke-linecap="round"
            stroke-linejoin="round" aria-hidden="true" {
            use href=(format!("#i-{name}")) {}
        }
    }
}

fn button(action: &str, id: &str, glyph: &str, label: &str) -> Markup {
    html! {
        button type="button" class="icon" data-act=(action) data-id=(id)
           title=(label) aria-label=(label) { (icon(glyph, 20)) }
    }
}

fn clock(ms: u64) -> String {
    format!("{}:{:02}", ms / 60_000, ms / 1000 % 60)
}

fn size(bytes: u64) -> String {
    let mut unit = 0;
    let mut amount = bytes as f64;
    let units = ["Б", "КиБ", "МиБ", "ГиБ", "ТиБ"];
    while amount >= 1024.0 && unit + 1 < units.len() {
        unit += 1;
        amount /= 1024.0;
    }
    if unit == 0 {
        format!("{bytes} Б")
    } else {
        format!("{amount:.1} {}", units[unit])
    }
}

#[wasm_bindgen(start)]
pub fn init() {
    console_error_panic_hook::set_once();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn units_and_untrusted_values() {
        assert_eq!(size(200 * 1024 * 1024 * 1024), "200.0 ГиБ");
        assert_eq!(clock(125_000), "2:05");
        assert!(
            !button("open", "\"><script>", "phone", "«<»")
                .into_string()
                .contains("<script>")
        );
    }
}

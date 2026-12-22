/// Milliseconds since 1970 (browser clock).
pub fn now_ms() -> i64 {
    js_sys::Date::now() as i64
}

/// "just now", "12 min ago", "2 h ago".
pub fn ago_text(ms: i64) -> String {
    match ago(ms) {
        s if s == "just now" => s,
        s => format!("{s} ago"),
    }
}

/// "just now", "12 min", "2 h", "3 d".
pub fn ago(ms: i64) -> String {
    let m = (now_ms() - ms).max(0) / 60_000;
    match m {
        0 => "just now".into(),
        1..=59 => format!("{m} min"),
        60..=1439 => format!("{} h", m / 60),
        _ => format!("{} d", m / 1440),
    }
}

/// "10:42" in India time.
pub fn clock(ms: i64) -> String {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms as f64));
    let mins = (d.get_utc_hours() * 60 + d.get_utc_minutes() + 330) % 1440;
    format!("{:02}:{:02}", mins / 60, mins % 60)
}

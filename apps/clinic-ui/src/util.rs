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

/// "Tuesday 22 December", for the top bar.
pub fn today_text() -> String {
    let opts = js_sys::Object::new();
    for (k, v) in [("weekday", "long"), ("day", "numeric"), ("month", "long")] {
        let _ = js_sys::Reflect::set(&opts, &k.into(), &v.into());
    }
    js_sys::Date::new_0().to_locale_date_string("en-IN", &opts).into()
}

/// Wait without blocking the page.
pub async fn sleep_ms(ms: i32) {
    let p = js_sys::Promise::new(&mut |resolve, _| {
        if let Some(w) = web_sys::window() {
            let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
        }
    });
    let _ = wasm_bindgen_futures::JsFuture::from(p).await;
}

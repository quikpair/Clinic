//! Shared look and small building blocks for every ClinicFlow screen.
//! Layout follows the container width: desktop ≥ 1100, tablet 700–1099, phone < 700 (see `style.css`).

use clinicflow_domain::Paise;
use leptos::prelude::*;

mod filters;
pub use filters::{Filter, FilterBar, Pick, Tabs};

/// The whole stylesheet; the app puts it in a `<style>` once.
pub const CSS: &str = include_str!("../style.css");

/// "₹1,234.00" with Indian grouping.
pub fn rs(paise: i64) -> String {
    Paise(paise).to_string()
}

/// Rupees typed by staff ("150", "150.5") to paise.
pub fn parse_rupees(s: &str) -> Option<i64> {
    let s = s.trim().replace([',', '₹', ' '], "");
    if s.is_empty() {
        return None;
    }
    let (whole, frac) = s.split_once('.').unwrap_or((&s, ""));
    let whole: i64 = whole.parse().ok()?;
    let frac = match frac.len() {
        0 => 0,
        1 => frac.parse::<i64>().ok()? * 10,
        2 => frac.parse::<i64>().ok()?,
        _ => return None,
    };
    (whole >= 0).then_some(whole * 100 + frac)
}

/// "Fathima Beevi" → "FB", "Dr. Anu Thomas" → "AT"; for the round avatar.
pub fn initials(name: &str) -> String {
    name.split_whitespace()
        .filter(|w| !w.trim_end_matches('.').eq_ignore_ascii_case("dr"))
        .filter_map(|w| w.chars().find(|c| c.is_alphanumeric()))
        .take(2)
        .flat_map(char::to_uppercase)
        .collect()
}

/// A line icon (24 px grid, drawn with the text colour). Always decorative: the button carries the name.
/// The ClinicFlow logo, the same artwork as today's ClinicFlow app (Quikpair's Q with a medical plus).
pub const LOGO_SVG: &str = include_str!("../assets/clinicflow-mark.svg");

/// The logo on its white tile. Decorative: the product name is always written next to it or in the page title.
#[component]
pub fn Logo() -> impl IntoView {
    view! { <span class="mark" aria-hidden="true" inner_html=LOGO_SVG></span> }
}

#[component]
pub fn Icon(name: &'static str) -> impl IntoView {
    let d = match name {
        "today" => "M9 6h11M9 12h11M9 18h11M4.5 6h.01M4.5 12h.01M4.5 18h.01",
        "more" => "M5 12h.01M12 12h.01M19 12h.01",
        "queue" => "M3 5h18v6H3zM7 15h10M9 19h6",
        "cash" => "M3 6h18v12H3zM12 9.5a2.5 2.5 0 1 0 0 5 2.5 2.5 0 0 0 0-5M6 9v6M18 9v6",
        "chart" => "M4 20h16M7 20v-7M12 20V5M17 20v-10",
        "payout" => "M12 3v12M7 10l5 5 5-5M4 19h16",
        "receipt" => "M6 3h12v18l-3-2-3 2-3-2-3 2zM9 8h6M9 12h6M9 16h3",
        "billing" => "M7 4h10M7 8.5h10M7 4h3.5a4.5 4.5 0 0 1 0 9H7l7.5 7",
        "pharmacy" => "m10.5 20.5 10-10a4.95 4.95 0 1 0-7-7l-10 10a4.95 4.95 0 1 0 7 7ZM8.5 8.5l7 7",
        "whatsapp" => "M21 11.5a8.5 8.5 0 0 1-12.6 7.4L3 20.5l1.6-5.1A8.5 8.5 0 1 1 21 11.5Z",
        "patients" => {
            "M16 20v-1.5a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4V20M9 10.5a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7ZM22 20v-1.5a4 4 0 0 0-3-3.9M16 3.6a3.5 3.5 0 0 1 0 6.8"
        }
        "calendar" => "M5 5h14a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1ZM16 3v4M8 3v4M4 10h16",
        "bell" => "M6 8.5a6 6 0 0 1 12 0c0 6.5 2.5 7.5 2.5 7.5h-17S6 15 6 8.5ZM10 19.5a2 2 0 0 0 4 0",
        "logout" => "M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4M16 17l5-5-5-5M21 12H9",
        "close" => "M18 6 6 18M6 6l12 12",
        "user" => "M12 12a4 4 0 1 0 0-8 4 4 0 0 0 0 8ZM4.5 20a7.5 7.5 0 0 1 15 0",
        "back" => "m15 18-6-6 6-6",
        "plus" => "M12 5v14M5 12h14",
        "filter" => "M4 6h16M7 12h10M10 18h4",
        "minus" => "M5 12h14",
        "check" => "M20 6 9 17l-5-5",
        "send" => "M22 2 11 13M22 2l-7 20-4-9-9-4Z",
        "overview" => "M4 4h7v7H4zM13 4h7v4h-7zM13 10h7v10h-7zM4 13h7v7H4z",
        "companies" => "M4 21V5a1 1 0 0 1 1-1h9a1 1 0 0 1 1 1v16M15 9h4a1 1 0 0 1 1 1v11M3 21h18M8 8h3M8 12h3M8 16h3",
        "pulse" => "M3 12h4l3 8 4-16 3 8h4",
        "activity" => "M12 7v5l3 2M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0Z",
        "stock" => "M3 8 12 3l9 5v8l-9 5-9-5zM3 8l9 5 9-5M12 13v8",
        "scan" => "M4 7V5a1 1 0 0 1 1-1h2M17 4h2a1 1 0 0 1 1 1v2M20 17v2a1 1 0 0 1-1 1h-2M7 20H5a1 1 0 0 1-1-1v-2M9 9h6v6H9z",
        "tasks" => "M9 4h6v3H9zM9 5.5H6a1 1 0 0 0-1 1V20a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V6.5a1 1 0 0 0-1-1h-3M8.5 14l2.5 2.5 4.5-5",
        "deploy" => "M12 15V4M7.5 8.5 12 4l4.5 4.5M4 15v5h16v-5",
        "server" => "M4 4h16v6H4zM4 14h16v6H4zM8 7h.01M8 17h.01",
        "log" => "M6 3h9l4 4v14H6zM9 11h7M9 15h7M9 7h3",
        "lab" => "M9 3h6M10 3v6.5L4.6 18.2A1.8 1.8 0 0 0 6.1 21h11.8a1.8 1.8 0 0 0 1.5-2.8L14 9.5V3M7.5 15h9",
        "database" => "M4 6c0-1.7 3.6-3 8-3s8 1.3 8 3-3.6 3-8 3-8-1.3-8-3ZM4 6v12c0 1.7 3.6 3 8 3s8-1.3 8-3V6M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3",
        "settings" => {
            "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1Z"
        }
        _ => "",
    };
    view! { <svg class="ico" viewBox="0 0 24 24" aria-hidden="true"><path d=d/></svg> }
}

/// Quantity with − and + (big enough to tap) and a box to type in.
#[component]
pub fn Stepper(value: i64, #[prop(default = 0)] min: i64, #[prop(into)] label: String, on_change: Callback<i64>) -> impl IntoView {
    view! {
        <div class="stepper">
            <button type="button" aria-label="One less" disabled=value <= min on:click=move |_| on_change.run((value - 1).max(min))>
                <Icon name="minus"/>
            </button>
            <input
                inputmode="numeric"
                aria-label=label
                prop:value=value.to_string()
                on:change=move |ev| on_change.run(event_target_value(&ev).trim().parse().unwrap_or(value).max(min))
            />
            <button type="button" aria-label="One more" on:click=move |_| on_change.run(value + 1)>
                <Icon name="plus"/>
            </button>
        </div>
    }
}

#[component]
pub fn Badge(#[prop(into)] tone: String, children: Children) -> impl IntoView {
    view! { <span class=format!("badge {tone}")>{children()}</span> }
}

/// An empty list is an invitation to act: say what goes here.
#[component]
pub fn Empty(#[prop(into)] title: String, #[prop(into, optional)] hint: String) -> impl IntoView {
    view! {
        <div class="empty">
            <p class="empty-title">{title}</p>
            {(!hint.is_empty()).then(|| view! { <p class="muted">{hint}</p> })}
        </div>
    }
}

/// An error line that explains what went wrong.
#[component]
pub fn ErrorNote(error: RwSignal<Option<String>>) -> impl IntoView {
    move || error.get().map(|e| view! { <p class="note bad" role="alert">{e}</p> })
}

/// A row of choice chips (one selected).
#[component]
pub fn Chips(options: Vec<(String, String)>, selected: RwSignal<String>, #[prop(into, optional)] label: String) -> impl IntoView {
    view! {
        <div class="chips" role="radiogroup" aria-label=label>
            {options
                .into_iter()
                .map(|(value, text)| {
                    let v = value.clone();
                    let v2 = value.clone();
                    view! {
                        <button
                            type="button"
                            role="radio"
                            class="chip"
                            class:on=move || selected.get() == v
                            aria-checked=move || (selected.get() == v2).to_string()
                            on:click=move |_| selected.set(value.clone())
                        >
                            {text}
                        </button>
                    }
                })
                .collect_view()}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rupees() {
        assert_eq!(parse_rupees("150"), Some(15_000));
        assert_eq!(parse_rupees("1,500.5"), Some(150_050));
        assert_eq!(parse_rupees("₹ 20.05"), Some(2_005));
        assert_eq!(parse_rupees("abc"), None);
        assert_eq!(parse_rupees("1.234"), None);
        assert_eq!(rs(123_456_700), "₹12,34,567.00");
    }
    #[test]
    fn avatar_initials() {
        assert_eq!(initials("Fathima Beevi"), "FB");
        assert_eq!(initials("Dr. Anu Thomas"), "AT");
        assert_eq!(initials("hari"), "H");
    }
}

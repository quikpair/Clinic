//! Shared look and small building blocks for every ClinicFlow screen.
//! Layout follows the container width: desktop ≥ 1100, tablet 700–1099, phone < 700 (see `style.css`).

use clinicflow_domain::Paise;
use leptos::prelude::*;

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
}

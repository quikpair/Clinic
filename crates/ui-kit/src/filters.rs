//! One line for search and filters on every list. When the page is wide enough the filters sit on that line;
//! when it is not, a Filters button opens them in a sheet (from the side, or from the bottom on a phone).

use crate::{Chips, Icon};
use leptos::prelude::*;

type Options = Vec<(String, String)>;

/// One filter. The page owns the value; the bar and the sheet both change it, and the list follows at once.
#[derive(Clone)]
pub struct Filter {
    label: &'static str,
    value: RwSignal<String>,
    /// The value that means "not filtered".
    usual: String,
    /// None: a day.
    options: Option<Signal<Options>>,
    shown: Signal<bool>,
}

impl Filter {
    pub fn choice(label: &'static str, value: RwSignal<String>, options: Signal<Options>) -> Self {
        Self { label, value, usual: String::new(), options: Some(options), shown: Signal::derive(|| true) }
    }
    pub fn day(label: &'static str, value: RwSignal<String>) -> Self {
        Self { label, value, usual: value.get_untracked(), options: None, shown: Signal::derive(|| true) }
    }
    pub fn usual(mut self, usual: &str) -> Self {
        self.usual = usual.to_owned();
        self
    }
    pub fn when(mut self, shown: Signal<bool>) -> Self {
        self.shown = shown;
        self
    }
    /// Some lists have no "all": then one is always chosen, and that is not a filter to count or clear.
    fn can_clear(&self) -> bool {
        self.options.is_none_or(|o| has(&o.get(), &self.usual))
    }
    fn on(&self) -> bool {
        self.shown.get() && self.value.get() != self.usual && self.can_clear()
    }
    fn clear(&self) {
        if self.value.get_untracked() != self.usual && untrack(|| self.can_clear()) {
            self.value.set(self.usual.clone());
        }
    }
    /// What the chosen value says: "Dr. Anu Thomas", "From 3 Dec 2026".
    fn text(&self) -> String {
        let v = self.value.get();
        match self.options {
            Some(o) => o.with(|o| o.iter().find(|(k, _)| *k == v).map(|(_, t)| t.clone())).unwrap_or(v),
            None => format!("{} {}", self.label, day(&v)),
        }
    }
}

fn has(options: &Options, value: &str) -> bool {
    options.iter().any(|(v, _)| v == value)
}

/// "2026-12-03" → "3 Dec 2026".
fn day(iso: &str) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let mut p = iso.split('-');
    match (p.next(), p.next().and_then(|m| m.parse::<usize>().ok()), p.next()) {
        (Some(y), Some(m @ 1..=12), Some(d)) => format!("{} {} {y}", d.trim_start_matches('0'), MONTHS[m - 1]),
        _ => iso.to_owned(),
    }
}

/// A dropdown that keeps its choice when the options change.
#[component]
pub fn Pick(
    #[prop(into)] options: Signal<Vec<(String, String)>>,
    selected: RwSignal<String>,
    #[prop(into)] label: String,
    /// The value that means "not filtered"; any other shows as active.
    #[prop(into, optional)]
    usual: String,
) -> impl IntoView {
    view! {
        <select class="input pick" class:on=move || selected.get() != usual && options.with(|o| has(o, &usual)) aria-label=label on:change=move |ev| selected.set(event_target_value(&ev))>
            {move || options.get().into_iter().map(|(v, t)| {
                let own = v.clone();
                view! { <option value=v prop:selected=move || selected.get() == own>{t}</option> }
            }).collect_view()}
        </select>
    }
}

/// Underlined tabs for the sections of a page.
#[component]
pub fn Tabs(options: Vec<(String, String)>, selected: RwSignal<String>, #[prop(into)] label: String) -> impl IntoView {
    view! {
        <div class="tabs" role="radiogroup" aria-label=label>
            {options.into_iter().map(|(v, t)| {
                let (a, b) = (v.clone(), v.clone());
                view! {
                    <button type="button" class="tab" role="radio" class:on=move || selected.get() == a aria-checked=move || (selected.get() == b).to_string()
                        on:click=move |_| selected.set(v.clone())>{t}</button>
                }
            }).collect_view()}
        </div>
    }
}

/// The line itself. `children`: what always stays on it (the search box, or the day).
#[component]
pub fn FilterBar(filters: Vec<Filter>, children: Children) -> impl IntoView {
    let open = RwSignal::new(false);
    let all = StoredValue::new(filters.clone());
    // How many could show now; the style decides from it when they fit on the line.
    let shown = Memo::new(move |_| all.with_value(|f| f.iter().filter(|f| f.shown.get()).count()));
    let count = move || all.with_value(|f| f.iter().filter(|f| f.on()).count());
    view! {
        <div class=move || format!("fbar no-print n{}", shown.get())>
            <div class="frow">
                {children()}
                <div class="fin">
                    {filters.into_iter().map(|f| {
                        let shown = f.shown;
                        view! { <Show when=move || shown.get()>{inline(f.clone())}</Show> }
                    }).collect_view()}
                </div>
                <button type="button" class="btn fbtn" class:on=move || count() != 0 aria-haspopup="dialog" aria-label=move || match count() { 0 => "Filters".to_owned(), n => format!("Filters, {n} on") }
                    on:click=move |_| open.set(true)>
                    <Icon name="filter"/><span class="fword">"Filters"</span>
                    {move || Some(count()).filter(|n| *n > 0).map(|n| view! { <span class="count">{n}</span> })}
                </button>
            </div>
            {move || (count() != 0).then(|| view! {
                <div class="fchosen">
                    {all.get_value().into_iter().filter(Filter::on).map(|f| {
                        let text = f.text();
                        view! { <button type="button" class="chip on" aria-label=format!("Remove filter: {text}") on:click=move |_| f.clear()>{text.clone()}<Icon name="close"/></button> }
                    }).collect_view()}
                </div>
            })}
            <Show when=move || open.get()><FilterSheet filters=all.get_value() open=open/></Show>
        </div>
    }
}

fn inline(f: Filter) -> AnyView {
    match f.options {
        Some(options) => view! { <Pick options=options selected=f.value label=f.label usual=f.usual/> }.into_any(),
        None => day_box(&f),
    }
}

fn day_box(f: &Filter) -> AnyView {
    let v = f.value;
    view! { <label class="inline-field">{f.label}<input class="input" type="date" prop:value=move || v.get() on:change=move |ev| v.set(event_target_value(&ev))/></label> }.into_any()
}

#[component]
fn FilterSheet(filters: Vec<Filter>, open: RwSignal<bool>) -> impl IntoView {
    let node = NodeRef::<leptos::html::Dialog>::new();
    Effect::new(move |_| {
        if let Some(d) = node.get() {
            let _ = d.show_modal();
        }
    });
    let all = StoredValue::new(filters.clone());
    view! {
        <dialog class="sheet filters" node_ref=node aria-label="Filters" on:close=move |_| open.set(false)
            on:click=move |ev| if ev.target() == ev.current_target() { open.set(false) }>
            <div class="sheet-head"><h2>"Filters"</h2><button type="button" class="btn icon ghost" aria-label="Close" on:click=move |_| open.set(false)><Icon name="close"/></button></div>
            <div class="sheet-body">
                {filters.into_iter().map(|f| {
                    let shown = f.shown;
                    view! { <Show when=move || shown.get()>{
                        let f = f.clone();
                        match f.options {
                            Some(o) => view! { <div><span class="label">{f.label}</span>{move || view! { <Chips options=o.get() selected=f.value label=f.label/> }}</div> }.into_any(),
                            None => day_box(&f),
                        }
                    }</Show> }
                }).collect_view()}
            </div>
            <div class="sheet-foot">
                <button type="button" class="btn" on:click=move |_| all.with_value(|f| f.iter().for_each(Filter::clear))>"Clear"</button>
                <button type="button" class="btn primary" on:click=move |_| open.set(false)>"Done"</button>
            </div>
        </dialog>
    }
}

#[cfg(test)]
mod tests {
    use super::day;
    #[test]
    fn days() {
        assert_eq!(day("2026-12-03"), "3 Dec 2026");
        assert_eq!(day(""), "");
        assert_eq!(day("2026-13-03"), "2026-13-03");
    }
}

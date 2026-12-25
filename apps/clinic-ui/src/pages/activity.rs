//! Settings › Activity (mock-up docs/mockups/prices-fees-activity.html, port step 1c): who changed what.

use super::settings::loading;
use super::stock::get;
use crate::util::{clock, day_label};
use clinicflow_ui_kit::{Empty, ErrorNote};
use leptos::prelude::*;
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Entry {
    at: i64,
    key: i64,
    who: Option<String>,
    what: String,
    detail: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Kind {
    key: String,
    label: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Log {
    entries: Vec<Entry>,
    kinds: Vec<Kind>,
    page: usize,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Person {
    id: String,
    name: String,
}

#[component]
pub fn ActivityPart() -> impl IntoView {
    let got = RwSignal::new(None::<Log>);
    let shown = RwSignal::new(None::<Vec<Entry>>);
    let people = RwSignal::new(None::<Vec<Person>>);
    let error = RwSignal::new(None::<String>);
    let (day, user, kind) = (RwSignal::new(String::new()), RwSignal::new(String::new()), RwSignal::new(String::new()));
    let path = move |before: Option<i64>| {
        let b = before.map(|b| format!("&before={b}")).unwrap_or_default();
        format!("/admin/activity?day={}&user_id={}&kind={}{b}", day.get(), user.get(), kind.get())
    };
    get("/admin/staff".into(), people, error);
    Effect::new(move |_| {
        shown.set(None);
        get(path(None), got, error);
    });
    Effect::new(move |_| {
        if let Some(l) = got.get() {
            shown.update(|s| match s {
                // A page after the ones shown.
                Some(v) if v.last().zip(l.entries.first()).is_some_and(|(a, b)| b.key < a.key) => v.extend(l.entries),
                _ => *s = Some(l.entries),
            });
        }
    });
    let more = move |_| {
        if let Some(b) = shown.with_untracked(|s| s.as_ref().and_then(|v| v.last().map(|e| e.key))) {
            get(untrack(|| path(Some(b))), got, error);
        }
    };
    view! {
        <div class="panel">
            <div class="section">
                <span class="section-title">"Who changed what"</span>
                <div class="form-3">
                    <input class="input" type="date" aria-label="Day" prop:value=move || day.get() on:change=move |ev| day.set(event_target_value(&ev))/>
                    <select class="input" aria-label="Staff" on:change=move |ev| user.set(event_target_value(&ev))>
                        <option value="">"Everyone"</option>
                        {move || people.get().unwrap_or_default().into_iter().map(|p| view! { <option value=p.id>{p.name}</option> }).collect_view()}
                    </select>
                    <select class="input" aria-label="What" on:change=move |ev| kind.set(event_target_value(&ev))>
                        <option value="">"Everything"</option>
                        {move || got.with(|g| g.as_ref().map(|l| l.kinds.clone())).unwrap_or_default().into_iter().map(|k| {
                            let key = k.key.clone();
                            view! { <option value=k.key selected=move || kind.get() == key>{k.label}</option> }
                        }).collect_view()}
                    </select>
                </div>
                <ErrorNote error=error/>
            </div>
            {move || match shown.get() {
                None => loading(),
                Some(v) if v.is_empty() => view! { <Empty title="Nothing here" hint="Try another day or everyone."/> }.into_any(),
                Some(v) => {
                    let mut last = String::new();
                    v.into_iter().map(|e| {
                        let d = day_label(e.at);
                        let head = (d != last).then(|| view! { <div class="list-head">{d.clone()}</div> });
                        last = d;
                        view! {
                            {head}
                            <div class="li trow" style="--cols:minmax(120px,.7fr) minmax(180px,1fr) minmax(240px,2.6fr) 60px">
                                <span class="grow"><strong>{e.who.unwrap_or_else(|| "ClinicFlow".into())}</strong><div class="side">{e.what.clone()}</div><div class="sub side">{e.detail.clone()}</div></span>
                                <span class="x">{crate::util::cap(&e.what)}</span>
                                <span class="x small">{e.detail}</span>
                                <span class="muted small end num">{clock(e.at)}</span></div>
                        }
                    }).collect_view().into_any()
                }
            }}
            {move || got.with(|g| g.as_ref().is_some_and(|l| l.entries.len() == l.page)).then(|| view! { <div class="section"><button class="btn" on:click=more>"Show older"</button></div> })}
        </div>
        <p class="muted small">"Changes made on a clinic PC are listed on that PC. Opening a patient's record is listed on the record, under Who opened."</p>
    }
}

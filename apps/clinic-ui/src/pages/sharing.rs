//! Settings › Data sharing (mock-up docs/mockups/data-sharing.html, port step 9c): keys for other systems that read
//! this company's records as FHIR. A key is shown once.

use super::settings::save;
use super::stock::get;
use crate::util::ago_text;
use clinicflow_ui_kit::{Empty, ErrorNote};
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::json;

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Key {
    id: String,
    name: String,
    created_by_name: Option<String>,
    created_at: i64,
    last_used_at: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Sharing {
    address: String,
    keys: Vec<Key>,
}

#[component]
pub fn SharingPart() -> impl IntoView {
    let data = RwSignal::new(None::<Sharing>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let name = RwSignal::new(String::new());
    let made = RwSignal::new(None::<String>);
    let stopping = RwSignal::new(None::<String>);
    let load = move || get("/fhir-keys".into(), data, error);
    load();
    let make = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        save("/fhir-keys".into(), json!({"name": name.get_untracked()}), busy, error, move |v| {
            made.set(v["key"].as_str().map(String::from));
            name.set(String::new());
            load();
        });
    };
    let stop = move |id: String| {
        save(format!("/fhir-keys/{id}/remove"), json!({}), busy, error, move |_| {
            stopping.set(None);
            load();
        });
    };
    view! {
        <ErrorNote error=error/>
        <div class="panel import">
            <div class="section">
                <span class="section-title">"Data sharing"</span>
                <p class="muted">"Another system, such as a hospital or a health app, can read your records in FHIR R4, the standard format. It reads every clinic's patients, one by one or all at once, and changes nothing. Each record it reads is listed in that patient's Who opened."</p>
                {move || data.get().map(|d| view! { <p>"Address to give them: "<span class="mono">{d.address}</span></p> })}
            </div>
            <form class="section" on:submit=make>
                <div class="field"><label for="fk-name">"Which system is it for?"</label>
                    <input id="fk-name" class="input" autocomplete="off" maxlength="60" prop:value=move || name.get() on:input=move |ev| name.set(event_target_value(&ev))/></div>
                <div><button type="submit" class="btn primary" disabled=move || busy.get() || name.with(|n| n.trim().is_empty())>"Make key"</button></div>
            </form>
            {move || made.get().map(|k| view! {
                <div class="section"><div class="note-warn"><b>"Copy this key now. It is shown only once."</b><p class="mono key-text">{k}</p>
                    <button class="btn small" on:click=move |_| made.set(None)>"I have copied it"</button></div></div>
            })}
        </div>
        <div class="panel">
            {move || data.get().map(|d| if d.keys.is_empty() {
                view! { <Empty title="No system reads your records" hint="Make a key when another system needs them."/> }.into_any()
            } else {
                view! { <div class="list" role="list">{d.keys.into_iter().map(|k| {
                    let (id, id2, id3) = (k.id.clone(), k.id.clone(), k.id.clone());
                    let used = k.last_used_at.map(|t| format!("Last used {}.", ago_text(t))).unwrap_or_else(|| "Not used yet.".into());
                    view! {
                        <div class="li" role="listitem">
                            <span class="grow"><strong>{k.name.clone()}</strong>
                                <div class="sub">{format!("Made by {}, {}. {used}", k.created_by_name.clone().unwrap_or_default(), ago_text(k.created_at))}</div></span>
                            {move || if stopping.get().as_ref() == Some(&id) {
                                let id = id2.clone();
                                view! { <span class="row"><button class="btn small" on:click=move |_| stopping.set(None)>"Keep"</button>
                                    <button class="btn small danger" disabled=move || busy.get() on:click=move |_| stop(id.clone())>"Stop it for good"</button></span> }.into_any()
                            } else {
                                let id = id3.clone();
                                view! { <button class="btn small" on:click=move |_| stopping.set(Some(id.clone()))>"Stop…"</button> }.into_any()
                            }}
                        </div>
                    }
                }).collect_view()}</div> }.into_any()
            })}
        </div>
    }
}

//! Settings › Patient messages (mock-up docs/mockups/patient-messages.html, port step 8a): which events are sent
//! to patients by WhatsApp, and what was sent lately.

use super::settings::save;
use super::stock::get;
use crate::util::ago;
use clinicflow_ui_kit::{Badge, Empty, ErrorNote};
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::json;

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Switch {
    event: String,
    label: String,
    group: String,
    on: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Switches {
    switches: Vec<Switch>,
    whatsapp_connected: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Sent {
    id: String,
    event: String,
    #[serde(default)]
    patient_name: Option<String>,
    #[serde(default)]
    mrn: Option<String>,
    #[serde(default)]
    to_phone: Option<String>,
    detail: String,
    status: String,
    #[serde(default)]
    error: Option<String>,
    created_at: i64,
}

fn status_badge(m: &Sent) -> impl IntoView + use<> {
    let (tone, text) = match m.status.as_str() {
        "sent" => ("ok", "Sent".to_string()),
        "queued" => ("info", "Waiting to send".to_string()),
        "failed" => ("bad", "Not sent".to_string()),
        _ => ("warn", m.error.clone().unwrap_or_else(|| "Skipped".into())),
    };
    view! { <Badge tone=tone>{text}</Badge> }
}

/// "+91 95444 46002" from `919544446002`.
fn phone(p: &str) -> String {
    match p.strip_prefix("91").filter(|r| r.len() == 10) {
        Some(r) => format!("+91 {} {}", &r[..5], &r[5..]),
        None => format!("+{p}"),
    }
}

#[component]
pub fn MessagesPart() -> impl IntoView {
    let data = RwSignal::new(None::<Switches>);
    let log = RwSignal::new(None::<Vec<Sent>>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let load = move || {
        get("/patient-messages/switches".into(), data, error);
        get("/patient-messages?limit=100".into(), log, error);
    };
    load();
    let flip = move |event: String, on: bool| save("/patient-messages/switches".into(), json!({"event": event, "on": on}), busy, error, move |_| load());
    let label_of = move |event: &str| {
        data.with(|d| d.as_ref().and_then(|d| d.switches.iter().find(|s| s.event == event).map(|s| s.label.clone()))).unwrap_or_else(|| event.to_owned())
    };
    view! {
        <ErrorNote error=error/>
        {move || data.get().filter(|d| !d.whatsapp_connected).map(|_| view! {
            <p class="note-warn">"WhatsApp is not connected. Messages are listed below but not sent until you connect it on the WhatsApp page."</p>
        })}
        <div class="panel">
            <div class="section">
                <span class="section-title">"Patient messages"</span>
                <p class="muted">"Sent by WhatsApp with your approved templates. They never name tests or results."</p>
                {expect_context::<crate::app::Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.has("patient_portal"))).then(|| view! {
                    <p class="muted small">"Patient portal link: " <span class="mono">{crate::api::portal_link()}</span></p>
                })}
            </div>
            {move || data.get().map(|d| {
                let mut groups: Vec<String> = vec![];
                for s in &d.switches {
                    if !groups.contains(&s.group) {
                        groups.push(s.group.clone());
                    }
                }
                groups.into_iter().map(|g| {
                    let items: Vec<Switch> = d.switches.iter().filter(|s| s.group == g).cloned().collect();
                    view! {
                        <div class="section">
                            <h3>{g}</h3>
                            <div class="switch-list">
                                {items.into_iter().map(|s| {
                                    let ev = s.event.clone();
                                    view! {
                                        <label class="check">
                                            <input type="checkbox" prop:checked=s.on disabled=move || busy.get() on:change=move |e| flip(ev.clone(), event_target_checked(&e))/>
                                            {s.label.clone()}
                                        </label>
                                    }
                                }).collect_view()}
                            </div>
                        </div>
                    }
                }).collect_view()
            })}
        </div>
        <div class="panel">
            <div class="section"><h3>"Sent lately"</h3></div>
            {move || match log.get() {
                None => view! { <p class="section muted">"Loading…"</p> }.into_any(),
                Some(v) if v.is_empty() => view! { <Empty title="No messages yet" hint="Book a patient or give a token, and the message shows here."/> }.into_any(),
                Some(v) => view! {
                    <div class="list" role="list">
                        {v.into_iter().map(|m| view! {
                            <div class="li" role="listitem" data-id=m.id.clone()>
                                <span class="grow">
                                    <strong>{m.patient_name.clone().unwrap_or_default()}</strong>" · "{label_of(&m.event)}
                                    <div class="sub">{
                                        let mut bits = vec![m.detail.clone()];
                                        if let Some(p) = &m.to_phone { bits.push(phone(p)); }
                                        if let Some(r) = &m.mrn { bits.push(r.clone()); }
                                        bits.push(ago(m.created_at));
                                        bits.join(" · ")
                                    }</div>
                                    {(m.status == "failed").then(|| m.error.clone().map(|e| view! { <div class="sub note-bad">{e}</div> }))}
                                </span>
                                {status_badge(&m)}
                            </div>
                        }).collect_view()}
                    </div>
                }.into_any(),
            }}
        </div>
    }
}

//! Settings › Patient messages (mock-up docs/mockups/patient-messages.html, port step 8a): which events are sent
//! to patients by WhatsApp, and what was sent lately.

use super::settings::{save, text_with};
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
struct Way {
    way: String,
    label: String,
    /// The server has an account for it.
    ready: bool,
    on: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Switches {
    switches: Vec<Switch>,
    whatsapp_connected: bool,
    ways: Vec<Way>,
    review_url: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Sent {
    id: String,
    event: String,
    #[serde(default)]
    patient_name: Option<String>,
    #[serde(default)]
    mrn: Option<String>,
    channel: String,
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
        "sent" if m.channel == "push" => ("ok", "Shown on their phone".to_string()),
        "sent" if m.channel == "sms" => ("ok", "Sent by SMS".to_string()),
        "sent" if m.channel == "email" => ("ok", "Sent by email".to_string()),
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
    let form = RwSignal::new(json!({"url": ""}));
    let saved = RwSignal::new(false);
    Effect::new(move |_| {
        if let Some(url) = data.with(|d| d.as_ref().map(|d| d.review_url.clone())) {
            form.set(json!({"url": url.unwrap_or_default()}));
        }
    });
    let keep_link = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        saved.set(false);
        save("/patient-messages/review-link".into(), form.get_untracked(), busy, error, move |_| {
            saved.set(true);
            load();
        });
    };
    let flip = move |event: String, on: bool| save("/patient-messages/switches".into(), json!({"event": event, "on": on}), busy, error, move |_| load());
    let label_of = move |event: &str| {
        data.with(|d| d.as_ref().and_then(|d| d.switches.iter().find(|s| s.event == event).map(|s| s.label.clone()))).unwrap_or_else(|| event.to_owned())
    };
    view! {
        <ErrorNote error=error/>
        {move || data.get().filter(|d| !d.whatsapp_connected).map(|_| view! {
            <p class="note-warn">"WhatsApp is not connected. Until you connect it on the WhatsApp page, most messages reach only patients who turned on notifications in the portal."</p>
        })}
        <div class="panel">
            <div class="section">
                <span class="section-title">"Patient messages"</span>
                <p class="muted">"Sent to the patient's phone when they turned on notifications in the portal, else by WhatsApp with your approved templates. They never name tests or results."</p>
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
        {move || data.get().map(|d| view! {
            <div class="panel section">
                <h3>"When WhatsApp does not reach them"</h3>
                <p class="muted">"SMS for bookings, the queue, reports and unpaid bills. Email for reports and receipts, when the patient gave an address."</p>
                <div class="switch-list">
                    {d.ways.into_iter().map(|w| {
                        let way = w.way.clone();
                        view! {
                            <label class="check">
                                <input type="checkbox" prop:checked=w.ready && w.on disabled=move || busy.get() || !w.ready
                                    on:change=move |e| save("/patient-messages/ways".into(), json!({"way": way, "on": event_target_checked(&e)}), busy, error, move |_| load())/>
                                {if w.ready { w.label } else { format!("{} (ask ClinicFlow to set it up)", w.label) }}
                            </label>
                        }
                    }).collect_view()}
                </div>
            </div>
        })}
        <form class="panel section" on:submit=keep_link>
            <h3>"Google review link"</h3>
            {text_with("Your clinic's review link", form, "url", "url", "Shown to everyone after they rate a visit. Google does not allow asking only happy patients. Ratings are in Reports › Feedback.", Signal::derive(|| false))}
            <div class="row-end">
                <Show when=move || saved.get()><span class="muted">"Saved"</span></Show>
                <button type="submit" class="btn primary" disabled=move || busy.get()>"Save link"</button>
            </div>
        </form>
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

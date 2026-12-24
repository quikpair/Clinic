//! ABDM (mock-up docs/mockups/abdm.html, port step 9f): Settings › ABHA (ABDM), and the ABHA card on a patient's record.

use super::settings::{Sheet, get_str, loading, opts, save, select, text, text_with};
use super::stock::get;
use crate::util::ago_text;
use clinicflow_ui_kit::{Badge, Empty, ErrorNote};
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Connection {
    environment: String,
    client_id: String,
    hip_id: Option<String>,
    status: String,
    last_error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Clinic {
    id: String,
    name: String,
    facility: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Summary {
    linked: i64,
    waiting: i64,
    failed: i64,
    patients: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct State {
    practice: bool,
    address: String,
    connection: Option<Connection>,
    clinics: Vec<Clinic>,
    summary: Summary,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Visit {
    id: String,
    display: String,
    status: String,
    last_error: Option<String>,
    #[serde(default)]
    patient: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Consent {
    id: String,
    patient: Option<String>,
    purpose: Option<String>,
    requester: Option<String>,
    status: String,
    erase_at: Option<i64>,
    visits: i64,
    live: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Exchange {
    id: String,
    direction: String,
    operation: String,
    ok: i64,
    detail: Option<String>,
    created_at: i64,
}

fn visit_row(v: Visit) -> impl IntoView {
    let (tone, word) = match v.status.as_str() {
        "linked" => ("ok", "Linked"),
        "sent" => ("info", "Waiting for ABDM"),
        "failed" => ("warn", "Not linked"),
        _ => ("info", "Waiting"),
    };
    let (title, mut sub) = match v.patient {
        Some(p) => (p, v.display),
        None => (v.display, String::new()),
    };
    if let Some(e) = v.last_error {
        sub = if sub.is_empty() { e } else { format!("{sub}. {e}") };
    }
    view! {
        <div class="li" role="listitem" data-id=v.id>
            <span class="grow"><strong>{title}</strong>{(!sub.is_empty()).then(|| view! { <div class="sub">{sub}</div> })}</span>
            <Badge tone=tone>{word}</Badge>
        </div>
    }
}

fn date(ms: i64) -> String {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms as f64));
    const M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{} {} {}", d.get_date(), M[d.get_month() as usize % 12], d.get_full_year())
}

#[component]
pub fn AbdmPart() -> impl IntoView {
    let state = RwSignal::new(None::<State>);
    let visits = RwSignal::new(None::<Vec<Visit>>);
    let consents = RwSignal::new(None::<Vec<Consent>>);
    let activity = RwSignal::new(None::<Vec<Exchange>>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let done = RwSignal::new(None::<String>);
    let form = RwSignal::new(json!({"environment": "sandbox"}));
    let lists = move || {
        get("/abdm/visits".into(), visits, error);
        get("/abdm/consents".into(), consents, error);
        get("/abdm/activity".into(), activity, error);
    };
    let load = move || {
        get("/abdm".into(), state, error);
        lists();
    };
    load();
    Effect::new(move |_| {
        if let Some(s) = state.get() {
            let mut f = json!({"environment": "sandbox", "client_id": "", "client_secret": "", "hip_id": ""});
            if let Some(c) = s.connection {
                f["environment"] = json!(c.environment);
                f["client_id"] = json!(c.client_id);
                f["hip_id"] = json!(c.hip_id.unwrap_or_default());
            }
            for c in s.clinics {
                f[c.id.as_str()] = json!(c.facility.unwrap_or_default());
            }
            form.set(f);
        }
    });
    let keep = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let f = form.get_untracked();
        let own: serde_json::Map<String, Value> = state
            .with_untracked(|s| s.iter().flat_map(|s| &s.clinics).map(|c| (c.id.clone(), f[c.id.as_str()].clone())).filter(|(_, v)| v.is_string()).collect());
        let body = json!({"environment": f["environment"], "client_id": f["client_id"], "client_secret": f["client_secret"], "hip_id": f["hip_id"], "facilities": own});
        save("/abdm".into(), body, busy, error, move |_| load());
    };
    let offer = move |_| {
        done.set(None);
        save("/abdm/offer".into(), json!({}), busy, error, move |v| {
            done.set(Some(match v["sent"].as_i64().unwrap_or(0) {
                0 => "Nothing new to send.".into(),
                1 => "1 visit sent to ABDM.".into(),
                n => format!("{n} visits sent to ABDM."),
            }));
            load();
        });
    };
    let connected = move || state.with(|s| s.as_ref().and_then(|s| s.connection.as_ref()).is_some_and(|c| c.status == "verified"));
    view! {
        <ErrorNote error=error/>
        {move || match state.get() {
            None => loading().into_any(),
            Some(s) => view! {
                <div class="panel">
                    <form class="section" on:submit=keep>
                        <div class="spread"><span class="section-title">"Connection"</span>
                            {s.connection.as_ref().map(|c| match c.status.as_str() {
                                "verified" => view! { <Badge tone="ok">"Connected"</Badge> }.into_any(),
                                "failed" => view! { <Badge tone="bad">"Not connected"</Badge> }.into_any(),
                                _ => view! { <Badge tone="warn">"Not checked yet"</Badge> }.into_any(),
                            })}
                        </div>
                        <p class="muted">"With ABDM, a patient can see this company's visits in their health app and share them. The details below come from your registration with ABDM."</p>
                        {s.practice.then(|| view! { <p class="note warn">"Practice mode: this server answers in place of ABDM and nothing reaches it."</p> })}
                        {s.connection.as_ref().and_then(|c| c.last_error.clone()).map(|e| view! { <p class="note bad">{e}</p> })}
                        <div class="form2">
                            {select("Use", form, "environment", opts(&[("sandbox", "Testing (ABDM sandbox)"), ("production", "Real patients (ABDM live)")]))}
                            {text("Client id", form, "client_id")}
                            {text_with("Client secret", form, "client_secret", "password", if s.connection.is_some() { "Saved. Leave empty to keep it." } else { "" }, Signal::derive(|| false))}
                            {text_with("Health facility id", form, "hip_id", "text", "For every clinic without its own id.", Signal::derive(|| false))}
                        </div>
                        {(s.clinics.len() > 1).then(|| view! {
                            <details><summary>"A clinic has its own facility id"</summary>
                                <div class="form2">{s.clinics.iter().map(|c| {
                                    let (id, id2, label) = (c.id.clone(), c.id.clone(), format!("af-{}", c.id));
                                    view! { <div class="field"><label for=label.clone()>{c.name.clone()}</label>
                                        <input id=label class="input" autocomplete="off" prop:value=move || get_str(form, &id)
                                            on:input=move |ev| form.update(|f| f[id2.as_str()] = json!(event_target_value(&ev)))/></div> }
                                }).collect_view()}</div>
                            </details>
                        })}
                        <div><button type="submit" class="btn primary" disabled=move || busy.get()>"Save and check"</button></div>
                    </form>
                    <div class="section"><p>"Callback address to register with ABDM: "<span class="mono key-text">{s.address.clone()}</span></p></div>
                </div>
            }.into_any(),
        }}
        {move || connected().then(|| view! {
            <div class="panel">
                <div class="section">
                    <div class="spread"><span class="section-title">"Visits offered to patients' ABHA"</span>
                        <button class="btn small" disabled=move || busy.get() on:click=offer>"Link now"</button></div>
                    {move || state.get().map(|s| view! { <p class="muted">{format!("{} with an ABHA. {} linked, {} waiting, {} not linked. Finished visits go every 10 minutes.",
                        if s.summary.patients == 1 { "1 patient".into() } else { format!("{} patients", s.summary.patients) }, s.summary.linked, s.summary.waiting, s.summary.failed)}</p> })}
                    {move || done.get().map(|d| view! { <p class="note ok" role="status">{d}</p> })}
                </div>
                {move || visits.get().map(|v| if v.is_empty() {
                    view! { <Empty title="No visits offered yet" hint="Add a patient's ABHA on their record. Their finished visits appear here."/> }.into_any()
                } else {
                    view! { <div class="list" role="list">{v.into_iter().map(visit_row).collect_view()}</div> }.into_any()
                })}
            </div>
            <div class="panel">
                <div class="section"><span class="section-title">"Patients' consents"</span></div>
                {move || consents.get().map(|v| if v.is_empty() {
                    view! { <Empty title="No consents yet" hint="A patient gives consent in their health app. Records go only then."/> }.into_any()
                } else {
                    view! { <div class="list" role="list">{v.into_iter().map(|c| {
                        let (tone, word) = match c.status.as_str() {
                            _ if c.live => ("ok", "Allowed"),
                            "REVOKED" => ("warn", "Withdrawn"),
                            "DENIED" => ("warn", "Refused"),
                            "EXPIRED" => ("warn", "Ended"),
                            _ => ("warn", "Not covered"),
                        };
                        let about: Vec<String> = [c.requester, c.purpose].into_iter().flatten().collect();
                        let n = if c.visits == 1 { "1 visit".into() } else { format!("{} visits", c.visits) };
                        let until = c.erase_at.map(|t| format!(", until {}", date(t))).unwrap_or_default();
                        view! { <div class="li" role="listitem" data-id=c.id>
                            <span class="grow"><strong>{c.patient.unwrap_or_else(|| "Patient not found".into())}</strong>
                                <div class="sub">{format!("{}. {n}{until}", about.join(", "))}</div></span>
                            <Badge tone=tone>{word}</Badge></div> }
                    }).collect_view()}</div> }.into_any()
                })}
            </div>
        })}
        {move || activity.get().filter(|a| !a.is_empty()).map(|a| view! {
            <div class="panel"><details class="section"><summary>"Messages with ABDM"</summary>
                <div class="list" role="list">{a.into_iter().map(|x| {
                    let way = if x.direction == "in" { "From ABDM" } else { "To ABDM" };
                    let detail = x.detail.filter(|d| !d.is_empty()).map(|d| format!(". {d}")).unwrap_or_default();
                    view! { <div class="li" role="listitem" data-id=x.id><span class="grow">{x.operation}<div class="sub">{format!("{way}, {}{detail}", ago_text(x.created_at))}</div></span>
                        {(x.ok == 0).then(|| view! { <Badge tone="bad">"Failed"</Badge> })}</div> }
                }).collect_view()}</div>
            </details></div>
        })}
    }
}

// ---------------------------------------------------------------- on a patient's record

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
struct Abha {
    number: Option<String>,
    address: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Card {
    abha: Abha,
    ready: bool,
    visits: Vec<Visit>,
}

/// "Asha Kumar, female, born 1991".
fn describe(p: &Value) -> String {
    let gender = p["gender"].as_str().map(|g| match g.chars().next().map(|c| c.to_ascii_uppercase()) {
        Some('M') => "male".to_owned(),
        Some('F') => "female".to_owned(),
        _ => "other gender".to_owned(),
    });
    let year = p["year_of_birth"].as_i64().map(|y| format!("born {y}"));
    [p["name"].as_str().filter(|n| !n.is_empty()).map(String::from), gender, year].into_iter().flatten().collect::<Vec<_>>().join(", ")
}

#[component]
pub fn AbhaCard(patient_id: String, can_edit: bool, reload: Callback<()>) -> impl IntoView {
    let pid = StoredValue::new(patient_id);
    let card = RwSignal::new(None::<Card>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let abha = RwSignal::new(String::new());
    let differs = RwSignal::new(None::<Value>);
    let removing = RwSignal::new(false);
    let load = move || get(format!("/patients/{}/abha", pid.get_value()), card, error);
    load();
    let link = move |confirm: bool| {
        save(format!("/patients/{}/abha", pid.get_value()), json!({"abha": abha.get_untracked(), "confirm": confirm}), busy, error, move |v| {
            if v["linked"] == json!(true) {
                differs.set(None);
                reload.run(());
            } else {
                differs.set(Some(v));
            }
        });
    };
    let remove = move |_| save(format!("/patients/{}/abha/remove", pid.get_value()), json!({}), busy, error, move |_| reload.run(()));
    view! {
        <div class="panel">
            <div class="section"><span class="section-title">"ABHA"</span>
            <ErrorNote error=error/>
            {move || card.get().map(|c| match c.abha.address.clone().or(c.abha.number.clone()) {
                Some(main) => view! {
                    <div class="spread">
                        <span class="mono">{main}{c.abha.address.is_some().then(|| c.abha.number.clone().map(|n| view! { <div class="sub">{n}</div> }))}</span>
                        {can_edit.then(|| view! { <button class="btn small ghost" on:click=move |_| removing.set(true)>"Remove…"</button> })}
                    </div>
                }.into_any(),
                None if !c.ready => view! { <p class="muted">"ABDM is not connected yet. A company admin connects it in Settings, ABHA (ABDM)."</p> }.into_any(),
                None if !can_edit => view! { <p class="muted">"No ABHA on this record."</p> }.into_any(),
                None => view! {
                    <form class="row" on:submit=move |ev| { ev.prevent_default(); link(false) }>
                        <div class="field grow"><label for="abha-in">"ABHA number or address"</label>
                            <input id="abha-in" class="input" autocomplete="off" maxlength="80" placeholder="name@abdm" prop:value=move || abha.get() on:input=move |ev| abha.set(event_target_value(&ev))/></div>
                        <button type="submit" class="btn primary" disabled=move || busy.get() || abha.with(|a| a.trim().is_empty())>"Link"</button>
                    </form>
                }.into_any(),
            })}
            </div>
            {move || card.get().filter(|c| !c.visits.is_empty()).map(|c| view! { <div class="list" role="list">{c.visits.into_iter().map(visit_row).collect_view()}</div> })}
        </div>
        {move || differs.get().map(|v| {
            let names: Vec<String> = v["differs"].as_array().into_iter().flatten().filter_map(|d| d.as_str()).map(|d| d.replace('_', " ")).collect();
            view! {
                <Sheet title="Is this the same person?" on_close=Callback::new(move |_| differs.set(None))>
                    <div class="sheet-body">
                        <p>"ABDM has: "<strong>{describe(&v["profile"])}</strong></p>
                        <p>{format!("Different from this record: {}.", names.join(", "))}</p>
                        <p class="muted">"Check the patient's ABHA card. Linking the wrong person shows them somebody else's visits."</p>
                    </div>
                    <div class="sheet-foot">
                        <button class="btn" on:click=move |_| differs.set(None)>"Do not link"</button>
                        <button class="btn primary" disabled=move || busy.get() on:click=move |_| link(true)>"Same person, link it"</button>
                    </div>
                </Sheet>
            }
        })}
        {move || removing.get().then(|| view! {
            <Sheet title="Remove the ABHA?" on_close=Callback::new(move |_| removing.set(false))>
                <div class="sheet-body"><p>"No more of this patient's visits are sent through ABDM. What was already sent stays with whoever received it."</p></div>
                <div class="sheet-foot">
                    <button class="btn" on:click=move |_| removing.set(false)>"Keep it"</button>
                    <button class="btn danger" disabled=move || busy.get() on:click=remove>"Remove"</button>
                </div>
            </Sheet>
        })}
    }
}

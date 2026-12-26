//! Vitals for nurses (mock-up docs/mockups/vitals-consultation.html, screen 1): today's waiting patients, those
//! without vitals first; tap one to take vitals. Numbers outside the usual range show in red.

use super::settings::Sheet;
use crate::api::{self, Data};
use crate::app::Ctx;
use crate::util::clock;
use clinicflow_ui_kit::{Badge, Empty, ErrorNote};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Obs {
    pub code: String,
    pub label: String,
    pub value: String,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub interpretation: Option<String>,
    pub effective_at: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Row {
    id: String,
    #[serde(default)]
    token: Option<String>,
    status: String,
    patient_name: String,
    #[serde(default)]
    age: Option<i64>,
    #[serde(default)]
    gender: Option<String>,
    #[serde(default)]
    practitioner_name: Option<String>,
    vitals: Vec<Obs>,
}

/// Units as people write them.
pub fn unit_text(u: &str) -> &str {
    match u {
        "mm[Hg]" => "mmHg",
        "[degF]" => "°F",
        "kg/m2" => "",
        "/min" => "/min",
        other => other,
    }
}

/// "BP 150/95, Temp 101.2 °F, SpO2 98 %", with the codes for flags.
pub fn vitals_line(v: &[Obs]) -> String {
    let get = |c: &str| v.iter().find(|o| o.code == c);
    let mut parts = Vec::new();
    if let (Some(s), Some(d)) = (get("bp_systolic"), get("bp_diastolic")) {
        parts.push(format!("BP {}/{}", s.value, d.value));
    }
    for (code, short) in [("pulse", "Pulse"), ("temperature", "Temp"), ("spo2", "SpO2"), ("weight", "Wt"), ("bmi", "BMI"), ("glucose", "Sugar")] {
        if let Some(o) = get(code) {
            parts.push(format!(
                "{short} {}{}",
                o.value,
                o.unit.as_deref().map(unit_text).map(|u| if u.is_empty() { String::new() } else { format!(" {u}") }).unwrap_or_default()
            ));
        }
    }
    parts.join(", ")
}

pub fn any_flag(v: &[Obs]) -> bool {
    v.iter().any(|o| matches!(o.interpretation.as_deref(), Some("H" | "L")))
}

#[component]
pub fn Vitals() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let rows = RwSignal::new(None::<Vec<Row>>);
    let error = RwSignal::new(None::<String>);
    let open = RwSignal::new(None::<Row>);
    let load = move || {
        spawn_local(async move {
            match api::get::<Data<Vec<Row>>>("/vitals/today").await {
                Ok(r) => rows.set(Some(r.data)),
                Err(e) => {
                    ctx.check(&e);
                    error.set(Some(e));
                }
            }
        })
    };
    load();
    crate::live::refresh(&["queue_tokens", "queues", "encounters", "practitioners", "observations"], 60, load);
    view! {
        <div class="page">
            <p class="muted small">"Waiting patients. Tap one to take vitals."</p>
            <ErrorNote error=error/>
            <div class="panel" style="--cols:86px minmax(180px,1.4fr) minmax(130px,1fr) minmax(240px,2.4fr) 120px;--cols-m:86px minmax(170px,1.2fr) minmax(200px,1.8fr) 110px">
                {move || match rows.get() {
                    None => view! { <p class="section muted">"Loading…"</p> }.into_any(),
                    Some(list) if list.is_empty() => view! { <Empty title="Nobody is waiting" hint="Patients appear here when they check in."/> }.into_any(),
                    Some(list) => view! {
                        <div class="thead" aria-hidden="true"><span>"Token"</span><span>"Patient"</span><span class="lg">"Doctor"</span><span>"Readings"</span><span>"Vitals"</span></div>
                        <div class="list" role="list">
                            {list.into_iter().map(|r| {
                                let r2 = r.clone();
                                let who = format!("{}{}{}", r.patient_name, r.age.map(|a| format!(", {a} y")).unwrap_or_default(),
                                    r.gender.as_deref().and_then(|g| g.chars().next()).map(|g| format!(", {}", g.to_ascii_uppercase())).unwrap_or_default());
                                let flagged = any_flag(&r.vitals);
                                let state = if r.vitals.is_empty() {
                                    view! { <Badge tone="warn">"No vitals"</Badge> }.into_any()
                                } else if flagged {
                                    view! { <Badge tone="bad">"Check"</Badge> }.into_any()
                                } else {
                                    view! { <Badge tone="ok">"Done"</Badge> }.into_any()
                                };
                                let readings = (!r.vitals.is_empty()).then(|| {
                                    let at = r.vitals.iter().map(|o| o.effective_at).max().map(clock).unwrap_or_default();
                                    format!("{} at {at}", vitals_line(&r.vitals))
                                });
                                view! {
                                    <button class="li trow" role="listitem" on:click=move |_| open.set(Some(r2.clone()))>
                                        <span class="token">{r.token.clone().unwrap_or_else(|| "—".into())}</span>
                                        <span class="grow">
                                            <strong>{who}</strong>
                                            {(r.status == "planned").then(|| view! { <div class="sub">"Paying first"</div> })}
                                            <div class="sub side">{r.practitioner_name.clone()}</div>
                                            {readings.clone().map(|t| view! { <div class="sub side" class:hi=flagged>{t}</div> })}
                                        </span>
                                        <span class="x lg">{r.practitioner_name.clone()}</span>
                                        <span class="x" class:hi=flagged>{readings}</span>
                                        {state}
                                    </button>
                                }
                            }).collect_view()}
                        </div>
                    }.into_any(),
                }}
            </div>
            {move || open.get().map(|r| view! {
                <VitalsSheet encounter_id=r.id.clone() title=format!("Vitals — {}{}", r.patient_name, r.token.map(|t| format!(", {t}")).unwrap_or_default())
                    on_close=Callback::new(move |saved: bool| { open.set(None); if saved { load(); } })/>
            })}
        </div>
    }
}

/// The vitals form; also opened from the doctor's consultation.
#[component]
pub fn VitalsSheet(encounter_id: String, #[prop(into)] title: String, on_close: Callback<bool>) -> impl IntoView {
    let form = RwSignal::new(json!({}));
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let id = StoredValue::new(encounter_id);
    let field = move |label: &'static str, key: &'static str, unit: &'static str, mode: &'static str| {
        let input_id = super::settings::next_id();
        view! {
            <div class="field vfield">
                <label for=input_id.clone()>{label}</label>
                <div class="with-unit">
                    <input id=input_id class="input" inputmode=mode autocomplete="off"
                        prop:value=move || form.with(|f| f[key].as_str().unwrap_or("").to_owned())
                        on:input=move |ev| form.update(|f| f[key] = json!(event_target_value(&ev)))/>
                    <span class="muted small">{unit}</span>
                </div>
            </div>
        }
    };
    let save = move |_| {
        busy.set(true);
        error.set(None);
        let f = form.get_untracked();
        let mut values = serde_json::Map::new();
        for k in ["bp_systolic", "bp_diastolic", "pulse", "temperature", "spo2", "resp_rate", "weight", "height", "glucose"] {
            if let Some(v) = f[k].as_str().filter(|v| !v.trim().is_empty()) {
                values.insert(k.into(), json!(v.trim()));
            }
        }
        let body = json!({"values": values, "complaint": f["complaint"]});
        spawn_local(async move {
            match api::post::<Value>(&format!("/encounters/{}/vitals", id.get_value()), body).await {
                Ok(_) => on_close.run(true),
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };
    view! {
        <Sheet title=title on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body">
                <ErrorNote error=error/>
                <div class="vgrid">
                    <div class="field vfield bp">
                        <label for="bp-top">"BP"</label>
                        <div class="with-unit">
                            <input id="bp-top" class="input" inputmode="numeric" aria-label="BP top number" autocomplete="off"
                                prop:value=move || form.with(|f| f["bp_systolic"].as_str().unwrap_or("").to_owned())
                                on:input=move |ev| form.update(|f| f["bp_systolic"] = json!(event_target_value(&ev)))/>
                            <span>"/"</span>
                            <input class="input" inputmode="numeric" aria-label="BP bottom number" autocomplete="off"
                                prop:value=move || form.with(|f| f["bp_diastolic"].as_str().unwrap_or("").to_owned())
                                on:input=move |ev| form.update(|f| f["bp_diastolic"] = json!(event_target_value(&ev)))/>
                            <span class="muted small">"mmHg"</span>
                        </div>
                    </div>
                    {field("Pulse", "pulse", "/min", "numeric")}
                    {field("Temperature", "temperature", "°F", "decimal")}
                    {field("SpO₂", "spo2", "%", "numeric")}
                    {field("Weight", "weight", "kg", "decimal")}
                    {field("Height", "height", "cm", "decimal")}
                    {field("Breathing rate", "resp_rate", "/min", "numeric")}
                    {field("Blood sugar", "glucose", "mg/dL", "numeric")}
                </div>
                <div class="field">
                    <label for="v-complaint">"Main complaint"</label>
                    <input id="v-complaint" class="input" placeholder="e.g. Fever for 3 days"
                        prop:value=move || form.with(|f| f["complaint"].as_str().unwrap_or("").to_owned())
                        on:input=move |ev| form.update(|f| f["complaint"] = json!(event_target_value(&ev)))/>
                </div>
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(false)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=save>"Save vitals"</button>
            </div>
        </Sheet>
    }
}

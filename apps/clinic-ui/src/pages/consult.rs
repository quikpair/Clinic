//! The doctor's consultation (mock-up docs/mockups/vitals-consultation.html, screen 2): the patient's vitals,
//! allergies, problems, current medicines and past visits beside one form; the draft saves by itself; Complete & next
//! makes the note final, sends medicines to the pharmacy and the visit to billing, notes the follow-up and calls the
//! next patient. A finished visit shows its note with Amend.

use super::doctor_tools::{ExtraForm, FavMed, Favourites, Filled, Item, OrderSets, Tools, filled_rows};
use super::letters::{Letter, LetterList, Letters, Patient, PrintedLetter, WriteCertificate, WriteReferral, Writing};
use super::vitals::{Obs, VitalsSheet, unit_text};
use crate::api::{self, Data};
use crate::app::{Ctx, Nav};
use crate::util::clock;
use clinicflow_domain::diagnosis::{self, Diagnosis};
use clinicflow_domain::prescription::dose_words;
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, Icon};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Enc {
    id: String,
    #[serde(default)]
    token: Option<String>,
    status: String,
    patient_id: String,
    patient_name: String,
    mrn: String,
    #[serde(default)]
    gender: Option<String>,
    #[serde(default)]
    age: Option<i64>,
    visit_date: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
struct Note {
    id: String,
    #[serde(default)]
    chief_complaint: Option<String>,
    #[serde(default)]
    history: Option<String>,
    #[serde(default)]
    examination: Option<String>,
    #[serde(default)]
    assessment: Option<String>,
    #[serde(default)]
    plan: Option<String>,
    #[serde(default)]
    advice: Option<String>,
    status: String,
    note_version: i64,
    #[serde(default)]
    amendment_reason: Option<String>,
    #[serde(default)]
    form: Option<String>,
    updated_at: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Cond {
    id: String,
    text: String,
    #[serde(default)]
    code: Option<String>,
}

/// A procedure done for the patient, in this visit or an earlier one.
#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Done {
    id: String,
    #[serde(default)]
    encounter_id: Option<String>,
    text: String,
    #[serde(default)]
    note: Option<String>,
    performed_at: i64,
}

impl Done {
    fn line(&self) -> String {
        [Some(self.text.clone()), self.note.clone()].into_iter().flatten().collect::<Vec<_>>().join(", ")
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Allergy {
    id: String,
    allergen: String,
    #[serde(default)]
    reaction: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Rx {
    #[serde(default)]
    medicine_id: Option<String>,
    medicine_name: String,
    #[serde(default)]
    frequency: Option<String>,
    #[serde(default)]
    duration_days: Option<i64>,
    #[serde(default)]
    instructions: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Past {
    encounter_id: String,
    visit_date: String,
    #[serde(default)]
    doctor_name: Option<String>,
    diagnoses: Vec<String>,
    #[serde(default)]
    complaint: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct FollowUp {
    due_date: String,
}

/// The top of a printed prescription.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(super) struct Letterhead {
    clinic: String,
    address: String,
    phone: Option<String>,
    pub(super) doctor: Option<String>,
    qualification: Option<String>,
    speciality: Option<String>,
    registration: Option<String>,
}

/// A medicine from the pharmacy's list.
#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Listed {
    id: String,
    name: String,
    generic_name: Option<String>,
    in_stock: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Consultation {
    letterhead: Letterhead,
    encounter: Enc,
    #[serde(default)]
    phone: Option<String>,
    #[serde(default)]
    note: Option<Note>,
    vitals: Vec<Obs>,
    diagnoses: Vec<Cond>,
    problems: Vec<Cond>,
    #[serde(default)]
    procedures: Vec<Done>,
    allergies: Vec<Allergy>,
    no_known_allergies: bool,
    medicines: Vec<Rx>,
    current_medicines: Vec<Rx>,
    past: Vec<Past>,
    #[serde(default)]
    answers: Vec<clinicflow_domain::booking_steps::Answer>,
    #[serde(default)]
    follow_up: Option<FollowUp>,
    #[serde(default)]
    lab: Vec<LabSeen>,
    #[serde(default)]
    scans: Vec<ScanSeen>,
    #[serde(default)]
    letters: Letters,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct ScanSeen {
    day: String,
    scan: String,
    status: String,
    #[serde(default)]
    starts_at: Option<i64>,
    #[serde(default)]
    impression: Option<String>,
    urgent: bool,
    #[serde(default)]
    images: Vec<ImageSeen>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct ImageSeen {
    id: String,
    title: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct LabSeen {
    day: String,
    status: String,
    tests: String,
    #[serde(default)]
    abnormal: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct TodayRow {
    id: String,
    #[serde(default)]
    token: Option<String>,
    status: String,
    patient_name: String,
    #[serde(default)]
    age: Option<i64>,
}

/// One medicine line as the doctor types it.
#[derive(Clone, Debug, PartialEq)]
struct Med {
    key: u32,
    /// Picked from the pharmacy's list; None when typed freely.
    id: RwSignal<Option<String>>,
    name: RwSignal<String>,
    morning: RwSignal<String>,
    noon: RwSignal<String>,
    night: RwSignal<String>,
    days: RwSignal<String>,
    instructions: RwSignal<String>,
}

impl Med {
    fn new(key: u32) -> Self {
        Med {
            key,
            id: RwSignal::new(None),
            name: RwSignal::new(String::new()),
            morning: RwSignal::new("1".into()),
            noon: RwSignal::new("0".into()),
            night: RwSignal::new("1".into()),
            days: RwSignal::new("3".into()),
            instructions: RwSignal::new("After food".into()),
        }
    }
    /// The same medicine again, as last written.
    fn again(key: u32, r: &Rx) -> Self {
        let m = Med::new(key);
        m.id.set(r.medicine_id.clone());
        m.name.set(r.medicine_name.clone());
        let f = r.frequency.clone().unwrap_or_default();
        let dose: Vec<&str> = f.split('-').map(str::trim).collect();
        if let [a, b, c] = dose[..] {
            m.morning.set(a.into());
            m.noon.set(b.into());
            m.night.set(c.into());
        }
        m.days.set(r.duration_days.unwrap_or(0).to_string());
        m.instructions.set(r.instructions.clone().unwrap_or_default());
        m
    }
    /// From a favourite.
    fn from(key: u32, f: &FavMed) -> Self {
        let m = Med::new(key);
        m.id.set(f.medicine_id.clone());
        m.name.set(f.medicine_name.clone());
        m.morning.set(f.morning.to_string());
        m.noon.set(f.noon.to_string());
        m.night.set(f.night.to_string());
        m.days.set(f.duration_days.to_string());
        m.instructions.set(f.instructions.clone());
        m
    }
    fn json(&self) -> Value {
        let n = |s: RwSignal<String>| s.get_untracked().trim().parse::<i64>().unwrap_or(0);
        json!({"medicine_id": self.id.get_untracked(), "medicine_name": self.name.get_untracked().trim(), "morning": n(self.morning), "noon": n(self.noon), "night": n(self.night),
               "days": n(self.days), "instructions": self.instructions.get_untracked().trim()})
    }
}

fn status_text(s: &str) -> (&'static str, &'static str) {
    super::today::status_badge(s)
}

#[component]
pub fn Consult() -> impl IntoView {
    let nav = expect_context::<Nav>();
    view! {
        {move || match nav.consult.get() {
            Some(id) => view! { <Visit id=id/> }.into_any(),
            None => view! { <MyPatients/> }.into_any(),
        }}
    }
}

#[component]
fn MyPatients() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let nav = expect_context::<Nav>();
    let rows = RwSignal::new(None::<Vec<TodayRow>>);
    let error = RwSignal::new(None::<String>);
    spawn_local(async move {
        match api::get::<Data<Vec<TodayRow>>>("/consultations/mine").await {
            Ok(r) => rows.set(Some(r.data)),
            Err(e) => {
                ctx.check(&e);
                error.set(Some(e));
            }
        }
    });
    view! {
        <div class="page">
            <p class="muted small">"Your patients today. Open one to see their record and write the note. Use Queue to call the next patient."</p>
            <ErrorNote error=error/>
            <div class="panel">
                {move || match rows.get() {
                    None => view! { <p class="section muted">"Loading…"</p> }.into_any(),
                    Some(list) if list.is_empty() => view! { <Empty title="No patients yet today" hint="Patients appear here when they check in."/> }.into_any(),
                    Some(list) => view! {
                        <div class="list" role="list">
                            {list.into_iter().map(|r| {
                                let id = r.id.clone();
                                let (tone, text) = status_text(&r.status);
                                view! {
                                    <button class="li" role="listitem" on:click=move |_| nav.consult.set(Some(id.clone()))>
                                        <span class="token">{r.token.clone().unwrap_or_else(|| "—".into())}</span>
                                        <span class="grow"><strong>{r.patient_name.clone()}</strong>{r.age.map(|a| format!(", {a} y"))}</span>
                                        <Badge tone=tone>{text}</Badge>
                                    </button>
                                }
                            }).collect_view()}
                        </div>
                    }.into_any(),
                }}
            </div>
        </div>
    }
}

#[component]
fn Visit(id: String) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let nav = expect_context::<Nav>();
    let id = StoredValue::new(id);
    let data = RwSignal::new(None::<Consultation>);
    let error = RwSignal::new(None::<String>);
    let load = move || {
        spawn_local(async move {
            match api::get::<Data<Consultation>>(&format!("/consultations/{}", id.get_value())).await {
                Ok(c) => data.set(Some(c.data)),
                Err(e) => {
                    ctx.check(&e);
                    error.set(Some(e));
                }
            }
        })
    };
    load();
    let print_it = RwSignal::new(false);
    let printing = RwSignal::new(None::<Letter>);
    let writing = RwSignal::new(None::<Writing>);
    let whose = move || data.with_untracked(|d| d.as_ref().map(patient));
    let close = Callback::new(move |_| writing.set(None));
    let written = Callback::new(move |_| {
        writing.set(None);
        load();
    });
    let tasking = RwSignal::new(false);
    // The form is built once per visit (typing is kept when the side panel reloads); a finished or amended note rebuilds it.
    let shape = Memo::new(move |_| {
        data.with(|d| d.as_ref().map(|c| (c.encounter.id.clone(), c.encounter.status == "finished", c.note.as_ref().map(|n| n.note_version).unwrap_or(0))))
    });
    view! {
        <div class="page">
            <div class="toolbar">
                <button class="btn ghost" on:click=move |_| nav.consult.set(None)><Icon name="back"/>"My patients"</button>
                <button class="btn" on:click=move |_| tasking.set(true)><Icon name="plus"/>"Add a task"</button>
            </div>
            <ErrorNote error=error/>
            {move || shape.get().map(|(_, finished, _)| {
                let c = data.get_untracked().unwrap_or_else(|| unreachable!());
                let e = c.encounter.clone();
                let head = format!("{}{}, {}{}", e.token.clone().map(|t| format!("{t}, ")).unwrap_or_default(), e.patient_name,
                    e.age.map(|a| format!("{a} y")).unwrap_or_default(),
                    e.gender.as_deref().and_then(|g| g.chars().next()).map(|g| format!(", {}", g.to_ascii_uppercase())).unwrap_or_default());
                let sub = format!("{}{}", e.mrn, c.phone.clone().map(|p| format!(", {p}")).unwrap_or_default());
                let reload = Callback::new(move |_| load());
                view! {
                    <header class="consult-head">
                        <div><h2>{head}</h2><p class="muted small">{sub}</p></div>
                        {if e.status == "planned" {
                            view! { <Badge tone="warn">"Paying first"</Badge> }.into_any()
                        } else {
                            view! {
                                <span class="row">
                                    <button class="btn small" on:click=move |_| writing.set(Some(Writing::Certificate))>"Certificate"</button>
                                    <button class="btn small" on:click=move |_| writing.set(Some(Writing::Referral))>"Refer"</button>
                                </span>
                            }.into_any()
                        }}
                    </header>
                    <div class="consult">
                        {move || data.get().map(|c| view! { <Side c=c reload=reload printing=printing/> })}
                        {if finished {
                            view! { <Finished c=c.clone() reload=reload print_it=print_it printing=printing/> }.into_any()
                        } else {
                            view! { <Form c=c.clone() data=data reload=reload print_it=print_it/> }.into_any()
                        }}
                    </div>
                }
            })}
            {move || writing.get().zip(whose()).map(|(w, p)| match w {
                Writing::Certificate => view! { <WriteCertificate p=p printing=printing on_close=close on_saved=written/> }.into_any(),
                Writing::Referral => view! { <WriteReferral p=p printing=printing on_close=close on_saved=written/> }.into_any(),
            })}
            {move || printing.get().zip(whose()).map(|(l, p)| view! { <PrintedLetter l=l p=p/> })}
            {move || tasking.get().then(|| data.get_untracked()).flatten().map(|c| view! {
                <super::settings::Sheet title="New task" on_close=Callback::new(move |()| tasking.set(false))>
                    <div class="sheet-body"><super::tasks::TaskForm patient=Some((c.encounter.patient_id.clone(), c.encounter.patient_name.clone())) added=Callback::new(|()| ())/></div>
                </super::settings::Sheet>
            })}
        </div>
    }
}

fn patient(c: &Consultation) -> Patient {
    let list = |v: Vec<String>| v.join(", ");
    Patient {
        visit: c.encounter.id.clone(),
        visit_date: c.encounter.visit_date.clone(),
        name: c.encounter.patient_name.clone(),
        about: about(&c.encounter),
        mrn: c.encounter.mrn.clone(),
        allergies: list(c.allergies.iter().map(|a| a.allergen.clone()).collect()),
        diagnosis: list(c.diagnoses.iter().map(|d| d.text.clone()).collect()),
    }
}

/// "36 years, female"
fn about(e: &Enc) -> String {
    [e.age.map(|a| format!("{a} years")), e.gender.clone()].into_iter().flatten().collect::<Vec<_>>().join(", ")
}

/// Vitals, allergies, problems, current medicines, past visits.
#[component]
fn Side(c: Consultation, reload: Callback<()>, printing: RwSignal<Option<Letter>>) -> impl IntoView {
    let taking = RwSignal::new(false);
    let adding = RwSignal::new(false);
    let allergen = RwSignal::new(String::new());
    let reaction = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let pid = StoredValue::new(c.encounter.patient_id.clone());
    let eid = StoredValue::new(c.encounter.id.clone());
    let add_allergy = move |_| {
        let body = json!({"allergen": allergen.get_untracked(), "reaction": reaction.get_untracked(), "encounter_id": eid.get_value()});
        spawn_local(async move {
            match api::post::<Value>(&format!("/patients/{}/allergies", pid.get_value()), body).await {
                Ok(_) => {
                    adding.set(false);
                    allergen.set(String::new());
                    reaction.set(String::new());
                    reload.run(());
                }
                Err(e) => error.set(Some(e)),
            }
        })
    };
    let post = move |path: String, body: Value| {
        spawn_local(async move {
            match api::post::<Value>(&path, body).await {
                Ok(_) => reload.run(()),
                Err(e) => error.set(Some(e)),
            }
        })
    };
    let vitals = c.vitals.clone();
    let get = move |code: &str| vitals.iter().find(|o| o.code == code).cloned();
    let bp = match (get("bp_systolic"), get("bp_diastolic")) {
        (Some(s), Some(d)) => Some((
            format!("{}/{}", s.value, d.value),
            matches!(s.interpretation.as_deref(), Some("H" | "L")) || matches!(d.interpretation.as_deref(), Some("H" | "L")),
        )),
        _ => None,
    };
    let others: Vec<Obs> = c.vitals.iter().filter(|o| !o.code.starts_with("bp_")).cloned().collect();
    let can_add_vitals = c.encounter.status != "finished";
    let lab = c.lab.clone();
    let scans = c.scans.clone();
    let letters = c.letters.clone();
    let before: Vec<Done> = c.procedures.iter().filter(|p| p.encounter_id.as_deref() != Some(c.encounter.id.as_str())).take(5).cloned().collect();
    let title = format!("Vitals — {}", c.encounter.patient_name);
    view! {
        <aside class="consult-side" aria-label="Patient summary">
            <ErrorNote error=error/>
            <section>
                <div class="spread"><h3>"Vitals today"</h3>
                    {can_add_vitals.then(|| view! { <button class="btn small ghost" on:click=move |_| taking.set(true)>"Add"</button> })}
                </div>
                {if c.vitals.is_empty() {
                    view! { <p class="muted small">"Not taken yet."</p> }.into_any()
                } else {
                    view! {
                        <dl class="vit">
                            {bp.map(|(v, flag)| view! { <div><dt>"BP"</dt><dd class:hi=flag>{v}</dd></div> })}
                            {others.into_iter().map(|o| {
                                let flag = matches!(o.interpretation.as_deref(), Some("H" | "L"));
                                let unit = o.unit.as_deref().map(unit_text).unwrap_or("").to_owned();
                                view! { <div><dt>{o.label.clone()}</dt><dd class:hi=flag>{o.value.clone()}<small>{format!(" {unit}")}</small></dd></div> }
                            }).collect_view()}
                        </dl>
                    }.into_any()
                }}
            </section>
            {(!c.answers.is_empty()).then(|| view! {
                <section>
                    <h3>"Told while booking"</h3>
                    {c.answers.iter().map(|a| view! { <p><span class="muted small">{a.question.clone()}</span><br/>{a.answer.clone()}</p> }).collect_view()}
                </section>
            })}
            <section>
                <div class="spread"><h3>"Allergies"</h3><button class="btn small ghost" on:click=move |_| adding.update(|a| *a = !*a)>"Add"</button></div>
                {if c.allergies.is_empty() {
                    let nka = c.no_known_allergies;
                    view! {
                        <label class="check">
                            <input type="checkbox" prop:checked=nka on:change=move |ev| post(format!("/patients/{}/no-known-allergies", pid.get_value()), json!({"on": event_target_checked(&ev)}))/>
                            "No known allergies"
                        </label>
                    }.into_any()
                } else {
                    view! {
                        <div class="tags">
                            {c.allergies.iter().map(|a| {
                                let aid = a.id.clone();
                                view! {
                                    <span class="tag warn">
                                        {format!("{}{}", a.allergen, a.reaction.clone().map(|r| format!(", {r}")).unwrap_or_default())}
                                        <button class="tag-x" aria-label=format!("Remove {}", a.allergen) on:click=move |_| post(format!("/allergies/{aid}/remove"), json!({}))>"×"</button>
                                    </span>
                                }
                            }).collect_view()}
                        </div>
                    }.into_any()
                }}
                <Show when=move || adding.get()>
                    <div class="inline-form">
                        <input class="input" placeholder="Allergic to, e.g. Penicillin" aria-label="Allergic to" prop:value=move || allergen.get() on:input=move |ev| allergen.set(event_target_value(&ev))/>
                        <input class="input" placeholder="Reaction, e.g. Rash" aria-label="Reaction" prop:value=move || reaction.get() on:input=move |ev| reaction.set(event_target_value(&ev))/>
                        <button class="btn small primary" disabled=move || allergen.get().trim().is_empty() on:click=add_allergy>"Save allergy"</button>
                    </div>
                </Show>
            </section>
            {(!c.problems.is_empty()).then(|| view! {
                <section><h3>"Long-term problems"</h3>
                    <div class="tags">{c.problems.iter().map(|p| {
                        let pid = p.id.clone();
                        view! { <span class="tag">{p.text.clone()}<button class="tag-x" aria-label=format!("Remove {}", p.text) on:click=move |_| post(format!("/conditions/{pid}/remove"), json!({}))>"×"</button></span> }
                    }).collect_view()}</div>
                </section>
            })}
            {(!c.current_medicines.is_empty()).then(|| view! {
                <section><h3>"Last medicines"</h3>
                    <ul class="plain small">{c.current_medicines.iter().map(|m| view! { <li>{rx_text(m)}</li> }).collect_view()}</ul>
                </section>
            })}
            {(!before.is_empty()).then(|| view! {
                <section><h3>"Procedures before"</h3>
                    <ul class="plain small">{before.iter().map(|p| view! { <li>{p.line()}<div class="muted">{crate::util::day_label(p.performed_at)}</div></li> }).collect_view()}</ul>
                </section>
            })}
            <LetterList l=letters printing=printing reload=reload/>
            <section><h3>"Past visits"</h3>
                {if c.past.is_empty() {
                    view! { <p class="muted small">"First visit."</p> }.into_any()
                } else {
                    view! {
                        <ul class="plain small">
                            {c.past.iter().map(|p| view! {
                                <li>
                                    <strong>{crate::pages::bookings::day_text(&p.visit_date)}</strong>
                                    {p.doctor_name.clone().map(|d| format!(", {d}"))}
                                    <div class="muted">{if p.diagnoses.is_empty() { p.complaint.clone().unwrap_or_else(|| "—".into()) } else { p.diagnoses.join(", ") }}</div>
                                </li>
                            }).collect_view()}
                        </ul>
                    }.into_any()
                }}
            </section>
            <Show when=move || taking.get()>
                <VitalsSheet encounter_id=eid.get_value() title=title.clone() on_close=Callback::new(move |saved: bool| { taking.set(false); if saved { reload.run(()); } })/>
            </Show>
            <section>
                <h3>"Lab"</h3>
                {if lab.is_empty() {
                    view! { <p class="muted small">"No lab tests."</p> }.into_any()
                } else {
                    view! {
                        <ul class="plain small">
                            {lab.into_iter().map(|l| {
                                let state = match l.status.as_str() { "reported" => "Report given", "registered" => "Sample due", _ => "In the lab" };
                                view! {
                                    <li>
                                        <strong>{crate::pages::bookings::day_text(&l.day)}</strong>{format!(", {}, {state}", l.tests)}
                                        {l.abnormal.clone().map(|a| view! { <div class="hi">{a}</div> })}
                                        {(l.status == "reported" && l.abnormal.is_none()).then(|| view! { <div class="muted">"All normal"</div> })}
                                    </li>
                                }
                            }).collect_view()}
                        </ul>
                    }.into_any()
                }}
            </section>
            {(!scans.is_empty()).then(|| view! {
                <section>
                    <h3>"Scans"</h3>
                    <ul class="plain small">
                        {scans.into_iter().map(|x| {
                            let state = match (x.status.as_str(), x.starts_at) {
                                ("reported", _) => "Report signed".to_string(),
                                ("booked", Some(t)) => format!("Booked {}", crate::util::clock(t)),
                                ("to_book", _) => "To book".to_string(),
                                ("done", _) => "Report due".to_string(),
                                _ => "Scanning".to_string(),
                            };
                            view! {
                                <li>
                                    <strong>{crate::pages::bookings::day_text(&x.day)}</strong>{format!(", {}, {state}", x.scan)}
                                    {x.impression.clone().map(|imp| view! { <div class:hi=x.urgent>{imp}</div> })}
                                    {x.images.iter().enumerate().map(|(i, p)| { let id = p.id.clone(); view! { <button class="btn small ghost" title=p.title.clone() on:click=move |_| super::scans::open_image(id.clone(), error)>{format!("Image {}", i + 1)}</button> } }).collect_view()}
                                </li>
                            }
                        }).collect_view()}
                    </ul>
                </section>
            })}
        </aside>
    }
}

fn rx_text(m: &Rx) -> String {
    format!(
        "{}{}{}{}",
        m.medicine_name,
        m.frequency.clone().map(|f| format!(", {f}")).unwrap_or_default(),
        m.duration_days.filter(|d| *d > 0).map(|d| format!(", {d} days")).unwrap_or_default(),
        m.instructions.clone().filter(|i| !i.is_empty()).map(|i| format!(", {i}")).unwrap_or_default()
    )
}

fn area(label: &'static str, value: RwSignal<String>, dirty: RwSignal<bool>, rows: u32) -> impl IntoView {
    let id = super::settings::next_id();
    view! {
        <div class="field">
            <label for=id.clone()>{label}</label>
            <textarea id=id class="input" rows=rows prop:value=move || value.get() on:input=move |ev| { value.set(event_target_value(&ev)); dirty.set(true); }></textarea>
        </div>
    }
}

const FOLLOW: [(i64, &str); 5] = [(0, "None"), (3, "3 days"), (7, "1 week"), (14, "2 weeks"), (30, "1 month")];

#[component]
fn Form(c: Consultation, data: RwSignal<Option<Consultation>>, reload: Callback<()>, print_it: RwSignal<bool>) -> impl IntoView {
    let last = StoredValue::new(c.current_medicines.clone());
    let nav = expect_context::<Nav>();
    let eid = StoredValue::new(c.encounter.id.clone());
    let n = c.note.clone().unwrap_or_default();
    let tools = RwSignal::new(None::<Tools>);
    spawn_local(async move {
        if let Ok(t) = api::get::<Data<Tools>>("/doctor-tools").await {
            tools.set(Some(t.data));
        }
    });
    let was = Filled::read(&n.form);
    // Until the forms are here, a draft saved now would drop the answers: keep them out of the way.
    let waiting = was.is_some();
    let extra = RwSignal::new(None::<(String, Vec<String>)>);
    let s = |v: Option<String>| RwSignal::new(v.unwrap_or_default());
    let complaint = s(n.chief_complaint);
    let history = s(n.history);
    let exam = s(n.examination);
    let plan = s(n.plan);
    let advice = s(n.advice);
    let dirty = RwSignal::new(false);
    // Draft times are wall-clock from this screen; the note's own updated_at is the sync clock.
    let saved_at = RwSignal::new(None::<i64>);
    let error = RwSignal::new(None::<String>);
    let warning = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let follow = RwSignal::new(0_i64);
    let next_key = StoredValue::new(1_u32);
    let meds = RwSignal::new(vec![Med::new(0)]);
    let dx_text = RwSignal::new(String::new());
    let dx_long = RwSignal::new(false);
    let done_text = RwSignal::new(String::new());
    let done_note = RwSignal::new(String::new());
    let child = c.encounter.age.is_some_and(|a| a < clinicflow_domain::dose::ADULT_FROM);
    let has_lab = expect_context::<crate::app::Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.has("laboratory")));
    let lab_catalog = RwSignal::new(Vec::<crate::pages::lab::CatalogTest>::new());
    let lab_chosen = RwSignal::new(Vec::<crate::pages::lab::CatalogTest>::new());
    let lab_urgent = RwSignal::new(false);
    let has_scans = expect_context::<crate::app::Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.has("radiology")));
    let scan_catalog = RwSignal::new(Vec::<crate::pages::lab::CatalogTest>::new());
    let scans_chosen = RwSignal::new(Vec::<crate::pages::lab::CatalogTest>::new());
    let scans_urgent = RwSignal::new(false);
    if has_scans {
        spawn_local(async move {
            if let Ok(r) = api::get::<crate::api::Data<Vec<crate::pages::lab::CatalogTest>>>("/radiology/catalog").await {
                scan_catalog.set(r.data);
            }
        });
    }
    if has_lab {
        spawn_local(async move {
            if let Ok(r) = api::get::<crate::api::Data<Vec<crate::pages::lab::CatalogTest>>>("/lab/catalog").await {
                lab_catalog.set(r.data.into_iter().filter(|t| t.price.unwrap_or(0) > 0).collect());
            }
        });
    }

    let note_json = move || {
        json!({"chief_complaint": complaint.get_untracked(), "history": history.get_untracked(), "examination": exam.get_untracked(),
               "plan": plan.get_untracked(), "advice": advice.get_untracked(),
               "form": extra.get_untracked().map(|(id, answers)| json!({"form_id": id, "answers": answers}))})
    };
    let save_draft = move || {
        if !dirty.get_untracked() || (waiting && tools.with_untracked(Option::is_none)) {
            return;
        }
        dirty.set(false);
        let body = note_json();
        spawn_local(async move {
            match api::post::<Value>(&format!("/consultations/{}/draft", eid.get_value()), body).await {
                Ok(_) => saved_at.set(Some(js_sys::Date::now() as i64)),
                Err(e) => {
                    dirty.set(true);
                    error.set(Some(e));
                }
            }
        })
    };
    let tick = set_interval_with_handle(save_draft, std::time::Duration::from_secs(5)).ok();
    on_cleanup(move || {
        if let Some(t) = tick {
            t.clear();
        }
    });

    let add_dx = move |picked: Option<&'static Diagnosis>| {
        let text = picked.map(|p| p.name.to_owned()).unwrap_or_else(|| dx_text.get_untracked());
        if text.trim().is_empty() {
            return;
        }
        let body = json!({"text": text.trim(), "code": diagnosis::code_for(&text), "long_term": dx_long.get_untracked()});
        spawn_local(async move {
            match api::post::<Value>(&format!("/consultations/{}/diagnoses", eid.get_value()), body).await {
                Ok(_) => {
                    dx_text.set(String::new());
                    dx_long.set(false);
                    save_draft();
                    reload.run(());
                }
                Err(e) => error.set(Some(e)),
            }
        })
    };
    let remove_dx = move |cid: String| {
        spawn_local(async move {
            match api::post::<Value>(&format!("/conditions/{cid}/remove"), json!({})).await {
                Ok(_) => {
                    save_draft();
                    reload.run(());
                }
                Err(e) => error.set(Some(e)),
            }
        })
    };

    let add_done = move || {
        let body = json!({"text": done_text.get_untracked(), "note": done_note.get_untracked()});
        spawn_local(async move {
            match api::post::<Value>(&format!("/consultations/{}/procedures", eid.get_value()), body).await {
                Ok(_) => {
                    done_text.set(String::new());
                    done_note.set(String::new());
                    save_draft();
                    reload.run(());
                }
                Err(e) => error.set(Some(e)),
            }
        })
    };
    let remove_done = move |pid: String| {
        spawn_local(async move {
            match api::post::<Value>(&format!("/procedures/{pid}/remove"), json!({})).await {
                Ok(_) => reload.run(()),
                Err(e) => error.set(Some(e)),
            }
        })
    };

    let complete = move |allergy_ok: bool| {
        busy.set(true);
        error.set(None);
        let medicines: Vec<Value> = meds.get_untracked().iter().filter(|m| !m.name.get_untracked().trim().is_empty()).map(Med::json).collect();
        let days = follow.get_untracked();
        let body = json!({"note": note_json(), "medicines": medicines, "follow_up_days": (days > 0).then_some(days), "allergy_ok": allergy_ok,
            "lab_tests": lab_chosen.get_untracked().iter().map(|t| t.id.clone()).collect::<Vec<_>>(), "lab_urgent": lab_urgent.get_untracked(),
            "scans": scans_chosen.get_untracked().iter().map(|t| t.id.clone()).collect::<Vec<_>>(), "scans_urgent": scans_urgent.get_untracked()});
        spawn_local(async move {
            match api::post::<Value>(&format!("/consultations/{}/complete", eid.get_value()), body).await {
                Ok(_) => {
                    warning.set(None);
                    dirty.set(false);
                    if print_it.get_untracked() {
                        // Stay on this visit, now finished; it prints itself.
                        busy.set(false);
                        set_timeout(move || reload.run(()), std::time::Duration::ZERO);
                        return;
                    }
                    // Call the next patient and open them.
                    let next = next_patient().await;
                    busy.set(false);
                    // Swap visits after this task ends: the swap removes this form and its tasks.
                    set_timeout(move || nav.consult.set(next), std::time::Duration::ZERO);
                    return;
                }
                Err(e) if ["Allergy warning", "Dose warning", "Two alike"].iter().any(|w| e.starts_with(w)) => warning.set(Some(e)),
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };

    // Medicines join the list; a name already there is not written twice.
    // The rows belong to the form, not to the button's part of the page: that part closes right after the click and
    // would take their signals with it.
    let form_owner = StoredValue::new(Owner::current().map(|o| o.downgrade()));
    let add_meds = Callback::new(move |list: Vec<FavMed>| {
        let Some(owner) = form_owner.get_value().and_then(|o| o.upgrade()) else { return };
        let mut k = next_key.get_value();
        meds.update(|v| {
            v.retain(|m| !m.name.get_untracked().trim().is_empty());
            for f in &list {
                if !v.iter().any(|m| m.name.get_untracked().trim().eq_ignore_ascii_case(&f.medicine_name)) {
                    v.push(owner.with(|| Med::from(k, f)));
                    k += 1;
                }
            }
        });
        next_key.set_value(k);
    });
    let written = Callback::new(move |()| {
        let n = |s: RwSignal<String>| s.get_untracked().trim().parse::<i64>().unwrap_or(0);
        meds.get_untracked()
            .iter()
            .filter(|m| !m.name.get_untracked().trim().is_empty())
            .map(|m| FavMed {
                medicine_id: m.id.get_untracked(),
                medicine_name: m.name.get_untracked().trim().to_owned(),
                morning: n(m.morning),
                noon: n(m.noon),
                night: n(m.night),
                duration_days: n(m.days),
                instructions: m.instructions.get_untracked().trim().to_owned(),
            })
            .collect::<Vec<_>>()
    });
    // Tests and scans are ordered when the clinic's list has them; otherwise they are written in the plan.
    let add_set = Callback::new(move |items: Vec<Item>| {
        let mut plan_lines = Vec::new();
        for x in &items {
            let (catalog, chosen) = match x.kind.as_str() {
                "lab" => (lab_catalog, lab_chosen),
                "scan" => (scan_catalog, scans_chosen),
                "medicine" => {
                    add_meds.run(vec![FavMed {
                        medicine_id: None,
                        medicine_name: x.name.clone(),
                        morning: x.morning,
                        noon: x.noon,
                        night: x.night,
                        duration_days: x.days,
                        instructions: x.instructions.clone(),
                    }]);
                    continue;
                }
                _ => {
                    advice.update(|a| *a = [a.trim(), &x.name].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n"));
                    continue;
                }
            };
            match catalog.with_untracked(|c| crate::pages::lab::by_name(c, &x.name)) {
                Some(t) => chosen.update(|v| {
                    if !v.iter().any(|y| y.id == t.id) {
                        v.push(t);
                    }
                }),
                None => plan_lines.push(format!("{}: {}", if x.kind == "lab" { "Lab test" } else { "Scan" }, x.name)),
            }
        }
        if !plan_lines.is_empty() {
            plan.update(|p| *p = [p.trim(), &plan_lines.join("\n")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n"));
        }
        dirty.set(true);
    });

    let done = move || {
        data.with(|d| {
            d.as_ref()
                .map(|c| c.procedures.iter().filter(|p| p.encounter_id.as_deref() == Some(c.encounter.id.as_str())).cloned().collect::<Vec<_>>())
                .unwrap_or_default()
        })
    };
    let diagnoses = move || data.with(|d| d.as_ref().map(|c| c.diagnoses.clone()).unwrap_or_default());
    view! {
        <section class="consult-form" aria-label="Consultation">
            <ErrorNote error=error/>
            {area("Main complaint", complaint, dirty, 2)}
            {area("History", history, dirty, 2)}
            {area("Examination", exam, dirty, 2)}
            <fieldset class="field">
                <legend class="label">"Diagnosis"</legend>
                <div class="tags">
                    {move || diagnoses().into_iter().map(|d| {
                        let cid = d.id.clone();
                        view! {
                            <span class="tag">{d.text.clone()}{d.code.clone().map(|c| format!(", {c}"))}
                                <button class="tag-x" aria-label=format!("Remove {}", d.text) on:click=move |_| remove_dx(cid.clone())>"×"</button>
                            </span>
                        }
                    }).collect_view()}
                </div>
                <div class="inline-form">
                    <input class="input" placeholder="Type a diagnosis, e.g. Viral fever" aria-label="New diagnosis" prop:value=move || dx_text.get()
                        on:input=move |ev| dx_text.set(event_target_value(&ev))
                        on:keydown=move |ev| if ev.key() == "Enter" { add_dx(None); }/>
                    <label class="check small"><input type="checkbox" prop:checked=move || dx_long.get() on:change=move |ev| dx_long.set(event_target_checked(&ev))/>"Long-term"</label>
                    <button class="btn small" disabled=move || dx_text.get().trim().is_empty() on:click=move |_| add_dx(None)>"Add"</button>
                </div>
                {move || {
                    let found = diagnosis::search(&dx_text.get(), 6);
                    (!found.is_empty()).then(|| view! {
                        <div class="list picks med-picks">
                            {found.into_iter().map(|x| view! {
                                <button class="li" on:click=move |_| add_dx(Some(x))><span class="grow">{x.name}</span><span class="sub">{x.code}</span></button>
                            }).collect_view()}
                        </div>
                    })
                }}
            </fieldset>
            <fieldset class="field">
                <legend class="label">"Medicines"</legend>
                {child.then(|| view! { <p class="muted small">"Under 12 years: work out each dose by weight."</p> })}
                <div class="meds">
                    <For each=move || meds.get() key=|m| m.key let:m>
                        <MedRow m=m.clone() on_remove=Callback::new(move |k: u32| meds.update(|v| v.retain(|x| x.key != k)))/>
                    </For>
                </div>
                <div class="row">
                <button class="btn small" on:click=move |_| { let k = next_key.get_value(); next_key.set_value(k + 1); meds.update(|v| v.push(Med::new(k))); }>
                    <Icon name="plus"/>"Add medicine"
                </button>
                {(!last.with_value(Vec::is_empty)).then(|| view! {
                    <button class="btn small ghost" on:click=move |_| {
                        let mut k = next_key.get_value();
                        meds.update(|v| {
                            v.retain(|m| !m.name.get_untracked().trim().is_empty());
                            for r in last.get_value() {
                                if !v.iter().any(|m| m.name.get_untracked().trim().eq_ignore_ascii_case(&r.medicine_name)) {
                                    v.push(Med::again(k, &r));
                                    k += 1;
                                }
                            }
                        });
                        next_key.set_value(k);
                    }>"Repeat last medicines"</button>
                })}
                </div>
                <Favourites tools=tools now=written on_use=add_meds/>
            </fieldset>
            <fieldset class="field">
                <legend class="label">"Procedures done"</legend>
                <div class="tags">
                    {move || done().into_iter().map(|p| {
                        let pid = p.id.clone();
                        view! {
                            <span class="tag">{p.line()}
                                <button class="tag-x" aria-label=format!("Remove {}", p.text) on:click=move |_| remove_done(pid.clone())>"×"</button>
                            </span>
                        }
                    }).collect_view()}
                </div>
                <div class="inline-form">
                    <input class="input" placeholder="What was done, e.g. Wound dressing" aria-label="Procedure" prop:value=move || done_text.get()
                        on:input=move |ev| done_text.set(event_target_value(&ev))
                        on:keydown=move |ev| if ev.key() == "Enter" && !done_text.get_untracked().trim().is_empty() { add_done(); }/>
                    <input class="input" placeholder="Note, e.g. Left foot" aria-label="Note about the procedure" prop:value=move || done_note.get()
                        on:input=move |ev| done_note.set(event_target_value(&ev))/>
                    <button class="btn small" disabled=move || done_text.get().trim().is_empty() on:click=move |_| add_done()>"Add"</button>
                </div>
            </fieldset>
            <OrderSets tools=tools on_add=add_set/>
            {has_lab.then(|| view! {
                <fieldset class="field">
                    <legend class="label">"Lab tests"</legend>
                    <crate::pages::lab::TestPicker catalog=lab_catalog chosen=lab_chosen/>
                    <Show when=move || !lab_chosen.with(Vec::is_empty)>
                        <label class="check"><input type="checkbox" prop:checked=move || lab_urgent.get() on:change=move |ev| lab_urgent.set(event_target_checked(&ev))/>"Urgent"</label>
                    </Show>
                </fieldset>
            })}
            {has_scans.then(|| view! {
                <fieldset class="field">
                    <legend class="label">"Scans"</legend>
                    <crate::pages::lab::TestPicker catalog=scan_catalog chosen=scans_chosen placeholder="Add a scan, e.g. X-ray chest" label="Add a scan"/>
                    <Show when=move || !scans_chosen.with(Vec::is_empty)>
                        <label class="check"><input type="checkbox" prop:checked=move || scans_urgent.get() on:change=move |ev| scans_urgent.set(event_target_checked(&ev))/>"Urgent"</label>
                    </Show>
                </fieldset>
            })}
            <ExtraForm tools=tools value=extra dirty=dirty was=was/>
            {area("Plan", plan, dirty, 2)}
            {area("Advice for the patient", advice, dirty, 2)}
            <fieldset class="field">
                <legend class="label">"Follow-up"</legend>
                <div class="chips" role="radiogroup">
                    {FOLLOW.into_iter().map(|(d, t)| view! {
                        <button class="chip" role="radio" aria-checked=move || (follow.get() == d).to_string() class:on=move || follow.get() == d on:click=move |_| follow.set(d)>{t}</button>
                    }).collect_view()}
                </div>
            </fieldset>
            <div class="consult-foot">
                {move || warning.get().map(|w| view! {
                    <div class="note warn" role="alert">
                        <p>{w}</p>
                        <div class="toolbar">
                            <button class="btn" on:click=move |_| warning.set(None)>"Change medicines"</button>
                            <button class="btn danger" on:click=move |_| complete(true)>"Give anyway"</button>
                        </div>
                    </div>
                })}
                <span class="muted small">{move || saved_at.get().map(|t| format!("Draft saved {}", clock(t))).unwrap_or_default()}</span>
                <span class="row">
                    <button class="btn" disabled=move || busy.get() on:click=move |_| { print_it.set(true); complete(false) }>"Complete & print"</button>
                    <button class="btn primary" disabled=move || busy.get() on:click=move |_| { print_it.set(false); complete(false) }>"Complete & next"</button>
                </span>
            </div>
        </section>
    }
}

/// After Complete: call the doctor's next waiting patient. Returns their visit, or None when nobody waits.
async fn next_patient() -> Option<String> {
    #[derive(Deserialize)]
    struct Q {
        queue_id: String,
        waiting: Vec<Value>,
        #[serde(default)]
        now: Option<Value>,
    }
    #[derive(Deserialize)]
    struct Mine {
        data: Option<Q>,
    }
    let q = api::get::<Mine>("/queue/mine").await.ok()?.data?;
    // Someone already called and not yet seen comes first.
    if let Some(now) = q.now.as_ref().filter(|n| n["status"] != "in_consultation") {
        return now["encounter_id"].as_str().map(String::from);
    }
    if q.waiting.is_empty() {
        return None;
    }
    let d = api::post::<Data<Value>>(&format!("/queue/{}/call-next", q.queue_id), json!({})).await.ok()?;
    d.data["now"]["encounter_id"].as_str().map(String::from)
}

#[component]
fn MedRow(m: Med, on_remove: Callback<u32>) -> impl IntoView {
    let key = m.key;
    let has_list = expect_context::<Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.has("pharmacy")));
    let found = RwSignal::new(Vec::<Listed>::new());
    let (name, picked) = (m.name, m.id);
    let typed = move |v: String| {
        name.set(v.clone());
        picked.set(None);
        if !has_list || v.trim().chars().count() < 2 {
            found.set(vec![]);
            return;
        }
        spawn_local(async move {
            if let Ok(r) = api::get::<Data<Vec<Listed>>>(&format!("/pharmacy/medicines?q={}", api::q(v.trim()))).await
                && name.try_get_untracked().is_some_and(|now| now == v)
            {
                found.set(r.data.into_iter().take(6).collect());
            }
        });
    };
    let small = |label: &'static str, s: RwSignal<String>| {
        view! { <input class="input dose" inputmode="numeric" aria-label=label title=label prop:value=move || s.get() on:input=move |ev| s.set(event_target_value(&ev))/> }
    };
    view! {
        <div class="med">
            <input class="input" placeholder="Medicine and strength, e.g. Paracetamol 650" aria-label="Medicine" autocomplete="off" prop:value=move || name.get() on:input=move |ev| typed(event_target_value(&ev))/>
            <div class="med-dose">
                {small("Morning", m.morning)}<span>"-"</span>{small("Noon", m.noon)}<span>"-"</span>{small("Night", m.night)}
                <span class="muted small">"for"</span>{small("Days", m.days)}<span class="muted small">"days"</span>
            </div>
            <input class="input" placeholder="e.g. After food" aria-label="Instructions" prop:value=move || m.instructions.get() on:input=move |ev| m.instructions.set(event_target_value(&ev))/>
            <button class="btn icon ghost" aria-label="Remove medicine" on:click=move |_| on_remove.run(key)><Icon name="close"/></button>
            <div class="list picks med-picks">
                {move || found.get().into_iter().map(|x| {
                    let (id, full) = (x.id.clone(), x.name.clone());
                    view! {
                        <button class="li" on:click=move |_| { name.set(full.clone()); picked.set(Some(id.clone())); found.set(vec![]); }>
                            <span class="grow">{x.name.clone()}<div class="sub">{x.generic_name.clone().unwrap_or_default()}</div></span>
                            <span class="sub">{if x.in_stock > 0 { format!("{} in stock", x.in_stock) } else { "Not in stock".into() }}</span>
                        </button>
                    }
                }).collect_view()}
            </div>
        </div>
    }
}

/// A finished visit: the final note, medicines and follow-up, with Amend.
#[component]
fn Finished(c: Consultation, reload: Callback<()>, print_it: RwSignal<bool>, printing: RwSignal<Option<Letter>>) -> impl IntoView {
    // After the page has drawn, and without a letter printed before it.
    let print = move || {
        printing.set(None);
        set_timeout(
            || {
                let _ = window().print();
            },
            std::time::Duration::from_millis(300),
        );
    };
    if print_it.get_untracked() {
        print_it.set(false);
        print();
    }
    let note = c.note.clone().unwrap_or_default();
    let amending = RwSignal::new(false);
    let advice = RwSignal::new(note.advice.clone().unwrap_or_default());
    let plan = RwSignal::new(note.plan.clone().unwrap_or_default());
    let reason = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let dirty = RwSignal::new(false);
    let nid = StoredValue::new(note.id.clone());
    let base = StoredValue::new(note.clone());
    let amend = move |_| {
        let n = base.get_value();
        let body = json!({"chief_complaint": n.chief_complaint, "history": n.history, "examination": n.examination, "assessment": n.assessment,
                          "plan": plan.get_untracked(), "advice": advice.get_untracked(), "reason": reason.get_untracked()});
        spawn_local(async move {
            match api::post::<Value>(&format!("/clinical-notes/{}/amend", nid.get_value()), body).await {
                Ok(_) => {
                    amending.set(false);
                    reload.run(());
                }
                Err(e) => error.set(Some(e)),
            }
        })
    };
    let visit = StoredValue::new(c.encounter.id.clone());
    let whatsapp = expect_context::<Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.has("whatsapp")));
    let sent = RwSignal::new(false);
    let paper = move |send: bool| {
        error.set(None);
        spawn_local(async move {
            let url = format!("/consultations/{}/prescription{}", visit.get_value(), if send { "/send" } else { "" });
            match api::post::<Data<Value>>(&url, json!({})).await {
                Ok(_) if send => sent.set(true),
                Ok(d) => api::open(d.data["url"].as_str().unwrap_or_default()),
                Err(e) => error.set(Some(e)),
            }
        })
    };
    let done: Vec<String> = c.procedures.iter().filter(|p| p.encounter_id.as_deref() == Some(c.encounter.id.as_str())).map(Done::line).collect();
    let row = |label: &'static str, v: Option<String>| v.filter(|v| !v.is_empty()).map(|v| view! { <div><dt>{label}</dt><dd>{v}</dd></div> });
    view! {
        <section class="consult-form" aria-label="Finished visit">
            <ErrorNote error=error/>
            <div class="spread">
                <Badge tone="ok">{format!("Done{}", if note.note_version > 1 { format!(", amended (version {})", note.note_version) } else { String::new() })}</Badge>
                <span class="row">
                    <button class="btn small" on:click=move |_| print()>"Print prescription"</button>
                    <button class="btn small" on:click=move |_| paper(false)>"PDF"</button>
                    {whatsapp.then(|| view! { <button class="btn small" disabled=move || sent.get() on:click=move |_| paper(true)>{move || if sent.get() { "Sent to WhatsApp" } else { "Send on WhatsApp" }}</button> })}
                    <button class="btn small" on:click=move |_| amending.update(|a| *a = !*a)>"Amend"</button>
                </span>
            </div>
            <dl class="facts">
                {row("Main complaint", note.chief_complaint.clone())}
                {row("History", note.history.clone())}
                {row("Examination", note.examination.clone())}
                {Filled::read(&note.form).map(filled_rows)}
                {(!c.diagnoses.is_empty()).then(|| view! { <div><dt>"Diagnosis"</dt><dd>{c.diagnoses.iter().map(|d| d.text.clone()).collect::<Vec<_>>().join(", ")}</dd></div> })}
                {(!c.medicines.is_empty()).then(|| view! { <div><dt>"Medicines"</dt><dd><ul class="plain">{c.medicines.iter().map(|m| view! { <li>{rx_text(m)}</li> }).collect_view()}</ul></dd></div> })}
                {(!done.is_empty()).then(|| view! { <div><dt>"Procedures"</dt><dd>{done.join(", ")}</dd></div> })}
                {row("Plan", note.plan.clone())}
                {row("Advice", note.advice.clone())}
                {c.follow_up.clone().map(|f| view! { <div><dt>"Follow-up"</dt><dd>{crate::pages::bookings::day_text(&f.due_date)}</dd></div> })}
                {row("Amended because", note.amendment_reason.clone())}
            </dl>
            <Show when=move || amending.get()>
                <div class="panel section">
                    <p class="muted small">"The note stays as it was; the change is saved as a new version with your reason."</p>
                    {area("Plan", plan, dirty, 2)}
                    {area("Advice for the patient", advice, dirty, 2)}
                    {area("Why are you changing it?", reason, dirty, 1)}
                    <button class="btn primary" disabled=move || reason.get().trim().is_empty() on:click=amend>"Save amendment"</button>
                </div>
            </Show>
            <Prescription c=c/>
        </section>
    }
}

/// The printed page (mock-up docs/mockups/prescription-print.html); on the screen it is hidden.
/// The clinic and the doctor, at the top of everything printed for a patient.
pub(super) fn print_head(h: Letterhead) -> impl IntoView {
    let skills = [h.qualification, h.speciality].into_iter().flatten().collect::<Vec<_>>().join(", ");
    view! {
        <header>
            <div><h1>{h.clinic}</h1><p>{h.address}</p>{h.phone.map(|p| view! { <p>"Phone "{p}</p> })}</div>
            <div class="rx-doctor"><b>{h.doctor}</b><p>{skills}</p>{h.registration.map(|r| view! { <p>"Reg. no. "{r}</p> })}</div>
        </header>
    }
}

#[component]
fn Prescription(c: Consultation) -> impl IntoView {
    let h = c.letterhead;
    let e = c.encounter;
    let note = c.note.unwrap_or_default();
    let about = about(&e);
    let doctor = h.doctor.clone();
    let line = |label: &'static str, v: Option<String>| v.filter(|v| !v.trim().is_empty()).map(|v| view! { <p><b>{label}</b>": "{v}</p> });
    let allergies = c.allergies.iter().map(|a| a.allergen.clone()).collect::<Vec<_>>().join(", ");
    view! {
        <article class="rx-print" aria-hidden="true">
            {print_head(h)}
            <div class="rx-patient"><span><b>{e.patient_name}</b>" "{about}</span><span>{e.mrn}</span><span>{super::bookings::day_text(&e.visit_date)}" "{e.visit_date.get(..4).unwrap_or_default().to_owned()}</span></div>
            {line("Allergies", Some(allergies))}
            {line("Complaint", note.chief_complaint)}
            {line("Diagnosis", Some(c.diagnoses.iter().map(|d| d.text.clone()).collect::<Vec<_>>().join(", ")))}
            {(!c.medicines.is_empty()).then(|| view! {
                <table><thead><tr><th>"Medicine"</th><th>"How much"</th><th>"Days"</th><th>"Instructions"</th></tr></thead>
                    <tbody>{c.medicines.iter().map(|m| view! {
                        <tr><td><b>{m.medicine_name.clone()}</b></td><td>{dose_words(m.frequency.as_deref().unwrap_or_default())}</td>
                            <td>{m.duration_days.filter(|d| *d > 0).map(|d| d.to_string())}</td><td>{m.instructions.clone()}</td></tr>
                    }).collect_view()}</tbody></table>
            })}
            {line("Plan", note.plan)}
            {line("Advice", note.advice)}
            {c.follow_up.map(|f| view! { <p><b>"Come back on"</b>": "{super::bookings::day_text(&f.due_date)}</p> })}
            <footer><span></span><span>"Signature"<br/>{doctor}</span></footer>
        </article>
    }
}

//! Today's patients, with a doctor filter, and Check in.

use super::prints::{self, Paper, Printing, TokenSlip};
use crate::api::{self, Data, q};
use crate::app::Ctx;
use crate::model::{EncounterRow, Patient, Practitioner};
use crate::util::clock;
use clinicflow_ui_kit::{Badge, Chips, Empty, ErrorNote, Icon, Pick};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;

pub fn status_badge(status: &str) -> (&'static str, &'static str) {
    match status {
        // Encounter status (FHIR, as in today's ClinicFlow).
        "planned" => ("warn", "Pay first"),
        "arrived" => ("info", "Waiting"),
        "triaged" => ("info", "Vitals done"),
        "in_progress" => ("info", "With doctor"),
        "finished" => ("ok", "Doctor done"),
        "cancelled" => ("bad", "Cancelled"),
        _ => ("", "—"),
    }
}

/// Reception and nurses check patients in; a doctor does not, unless Settings › Roles allows it.
pub(super) fn may_check_in() -> bool {
    expect_context::<Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.can("encounters.check_in")))
}

#[component]
pub fn Today() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let doctors = RwSignal::new(Vec::<Practitioner>::new());
    let doctor = RwSignal::new(String::new());
    let rows = RwSignal::new(Vec::<EncounterRow>::new());
    let error = RwSignal::new(None::<String>);
    let checking_in = RwSignal::new(false);
    let may_check_in = may_check_in();
    // A visit waiting to pay, opened to let the patient in without (id, name).
    let go_ahead = super::pay_first::may_go_ahead();
    let letting = RwSignal::new(None::<(String, String)>);

    let load = move || {
        spawn_local(async move {
            let d = doctor.get_untracked();
            let path = if d.is_empty() { "/encounters/today".to_owned() } else { format!("/encounters/today?practitioner_id={}", q(&d)) };
            match api::get::<Data<Vec<EncounterRow>>>(&path).await {
                Ok(r) => rows.set(r.data),
                Err(e) => {
                    ctx.check(&e);
                    error.set(Some(e));
                }
            }
        })
    };
    spawn_local(async move {
        if let Ok(d) = api::get::<Data<Vec<Practitioner>>>("/practitioners").await {
            doctors.set(d.data);
        }
    });
    Effect::new(move |_| {
        doctor.track();
        load();
    });

    let doctor_options = Signal::derive(move || {
        let mut opts = vec![(String::new(), "All doctors".to_owned())];
        opts.extend(doctors.get().into_iter().map(|d| (d.id, d.name)));
        opts
    });
    let count = move |of: &[&str]| rows.get().iter().filter(|v| of.contains(&v.status.as_str())).count();

    view! {
        <div class="page">
            <section class="now" aria-label="With the doctor now">
                <div>
                    <h2>"With the doctor now"</h2>
                    <div class="now-tokens">
                        {move || {
                            let inside: Vec<EncounterRow> = rows.get().into_iter().filter(|v| v.status == "in_progress").collect();
                            if inside.is_empty() {
                                return view! { <p class="now-none">"Nobody is with a doctor right now."</p> }.into_any();
                            }
                            inside
                                .into_iter()
                                .map(|v| view! {
                                    <div class="now-card">
                                        <span class="token big">{v.token.unwrap_or_else(|| "—".into())}</span>
                                        <div><strong>{v.patient_name}</strong><span>{v.practitioner_name.unwrap_or_default()}</span></div>
                                    </div>
                                })
                                .collect_view()
                                .into_any()
                        }}
                    </div>
                </div>
                <dl class="tally">
                    <div><dt>"Waiting"</dt><dd>{move || count(&["arrived", "triaged"])}</dd></div>
                    <div><dt>"Pay first"</dt><dd>{move || count(&["planned"])}</dd></div>
                    <div><dt>"Done"</dt><dd>{move || count(&["finished"])}</dd></div>
                </dl>
            </section>
            <div class="toolbar">
                <Pick options=doctor_options selected=doctor label="Doctor"/>
                {may_check_in.then(|| view! { <button class="btn primary" on:click=move |_| checking_in.set(true)><Icon name="plus"/>"Check in"</button> })}
            </div>
            <ErrorNote error=error/>
            <Show when=move || checking_in.get()>
                <CheckIn doctors=doctors on_done=move || { checking_in.set(false); load(); }/>
            </Show>
            {move || letting.get().map(|(id, name)| view! {
                <div class="panel">
                    <div class="section spread"><h3>{format!("{name} has not paid yet")}</h3><button class="btn small" on:click=move |_| letting.set(None)>"Close"</button></div>
                    <super::pay_first::GoAhead shown=Signal::derive(|| true) stage=Signal::derive(|| "visit") id=id done=Callback::new(move |()| { letting.set(None); load(); })/>
                </div>
            })}
            <div class="panel">
                <div class="qhead" aria-hidden="true"><span>"Token"</span><span>"Patient"</span><span>"Doctor"</span><span>"In at"</span><span>"Status"</span></div>
                <div role="list">
                    {move || {
                        let list = rows.get();
                        if list.is_empty() {
                            return view! { <Empty title="No patients yet today" hint=if may_check_in { "Use Check in when a patient arrives." } else { "Patients appear here when they check in." }/> }.into_any();
                        }
                        list.into_iter()
                            .map(|v| {
                                let (tone, text) = status_badge(&v.status);
                                let slip = match v.status.as_str() {
                                    "in_progress" => "token live",
                                    "finished" | "cancelled" => "token dim",
                                    _ => "token",
                                };
                                view! {
                                    <div class="qrow" role="listitem">
                                        <span class=slip>{v.token.clone().unwrap_or_else(|| "—".into())}</span>
                                        <div class="who">
                                            <strong>{v.patient_name.clone()}</strong>
                                            <span>{format!("{}{}", v.mrn, v.age.map(|a| format!(", {a} y")).unwrap_or_default())}</span>
                                        </div>
                                        <span class="doc clip">{v.practitioner_name.clone().unwrap_or_default()}</span>
                                        <span class="time mono">{clock(v.created_at)}</span>
                                        {if v.status == "planned" && go_ahead {
                                            let who = (v.id.clone(), v.patient_name.clone());
                                            view! { <button class="btn small ghost let-in" title="Let this patient in before paying" on:click=move |_| letting.set(Some(who.clone()))><Badge tone=tone>{text}</Badge></button> }.into_any()
                                        } else {
                                            view! { <Badge tone=tone>{text}</Badge> }.into_any()
                                        }}
                                    </div>
                                }
                            })
                            .collect_view()
                            .into_any()
                    }}
                </div>
            </div>
        </div>
    }
}

/// The Check-in sheet; `start` when it opens from a patient (Patients › Check in).
#[component]
pub fn CheckIn(
    doctors: RwSignal<Vec<Practitioner>>,
    #[prop(optional)] start: Option<Patient>,
    on_done: impl Fn() + Clone + Send + Sync + 'static,
) -> impl IntoView {
    let search = RwSignal::new(String::new());
    let found = RwSignal::new(Vec::<Patient>::new());
    let picked = RwSignal::new(start);
    let new_name = RwSignal::new(String::new());
    let new_phone = RwSignal::new(String::new());
    let new_age = RwSignal::new(String::new());
    let doctor = RwSignal::new(doctors.get_untracked().first().map(|d| d.id.clone()).unwrap_or_default());
    let pay_first = RwSignal::new(false);
    let follow_up = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let given = RwSignal::new(None::<TokenSlip>);
    let printing = RwSignal::new(None::<Paper>);
    let clinic = expect_context::<Ctx>().session.with_untracked(|s| s.as_ref().map(|s| s.clinic.name.clone()).unwrap_or_default());

    Effect::new(move |_| {
        let s = search.get();
        if s.trim().len() < 2 {
            found.set(vec![]);
            return;
        }
        spawn_local(async move {
            if let Ok(r) = api::get::<Data<Vec<Patient>>>(&format!("/patients?q={}", q(&s))).await
                && search.get_untracked() == s
            {
                found.set(r.data);
            }
        });
    });

    let done = on_done.clone();
    let save = move |_| {
        if busy.get() {
            return;
        }
        let done = done.clone();
        let clinic = clinic.clone();
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let patient = match picked.get_untracked() {
                Some(p) => Ok(p),
                None => {
                    let age = new_age.get_untracked().trim().parse::<i64>().ok();
                    let phone = Some(new_phone.get_untracked()).filter(|p| !p.trim().is_empty());
                    api::post::<Data<Patient>>("/patients", json!({"name": new_name.get_untracked(), "phone": phone, "age": age})).await.map(|d| d.data)
                }
            };
            let res = match patient {
                Ok(p) => api::post::<Data<EncounterRow>>(
                    "/encounters",
                    json!({"patient_id": p.id, "practitioner_id": doctor.get_untracked(), "pay_first": pay_first.get_untracked(), "follow_up": follow_up.get_untracked()}),
                )
                .await,
                Err(e) => Err(e),
            };
            busy.set(false);
            match res {
                Ok(v) => match v.data.token.clone().filter(|_| v.data.status != "planned") {
                    Some(token) => given.set(Some(TokenSlip {
                        clinic,
                        token,
                        doctor: v.data.practitioner_name.unwrap_or_default(),
                        patient: v.data.patient_name,
                        at: v.data.created_at,
                    })),
                    None => done(),
                },
                Err(e) => error.set(Some(e)),
            }
        });
    };

    // A real dialog: the browser keeps focus inside it and Esc closes it.
    let sheet = NodeRef::<leptos::html::Dialog>::new();
    Effect::new(move |_| {
        if let Some(d) = sheet.get() {
            let _ = d.show_modal();
        }
    });
    let close = on_done.clone();
    let cancel = on_done.clone();

    view! {
        <dialog class="sheet" node_ref=sheet aria-labelledby="checkin-title" on:close=move |_| on_done()>
            <div class="sheet-head">
                <h2 id="checkin-title">"Check in"</h2>
                <button class="btn icon ghost" aria-label="Close" on:click=move |_| close()><Icon name="close"/></button>
            </div>
            {move || given.get().map(|t| {
                let slip = t.clone();
                view! {
                    <div class="sheet-body">
                        <div class="panel done">
                            <span class="done-mark"><Icon name="check"/></span>
                            <div><h2>{format!("Token {}", t.token)}</h2><p class="muted">{format!("{}, {}", t.patient, t.doctor)}</p></div>
                            <button class="btn" on:click=move |_| prints::print(Paper::Token(slip.clone()), printing)>"Print token"</button>
                        </div>
                        <Printing what=printing/>
                    </div>
                }
            })}
            <div class="sheet-body" hidden=move || given.with(Option::is_some)>
                {move || match picked.get() {
                    Some(p) => view! {
                        <div>
                            <span class="label">"Patient"</span>
                            <div class="chosen">
                                <div class="grow"><strong>{p.name.clone()}</strong><div class="muted small">{format!("{} {}", p.mrn, p.phone.clone().unwrap_or_default())}</div></div>
                                <button class="btn small" on:click=move |_| picked.set(None)>"Change"</button>
                            </div>
                        </div>
                    }.into_any(),
                    None => view! {
                        <div>
                            <div class="field">
                                <label for="psearch">"Find the patient"</label>
                                <input id="psearch" class="input" autocomplete="off" placeholder="Name, phone or MRN" prop:value=move || search.get() on:input=move |ev| search.set(event_target_value(&ev))/>
                            </div>
                            <div class="results list">
                                {move || found.get().into_iter().map(|p| {
                                    let p2 = p.clone();
                                    view! {
                                        <button class="li" on:click=move |_| picked.set(Some(p2.clone()))>
                                            <strong class="grow clip">{p.name.clone()}</strong>
                                            <span class="sub">{format!("{} {}", p.mrn, p.phone.clone().unwrap_or_default())}</span>
                                        </button>
                                    }
                                }).collect_view()}
                            </div>
                            <div class="divider">"or a new patient"</div>
                            <div class="fields">
                                <div class="field">
                                    <label for="nname">"Name"</label>
                                    <input id="nname" class="input" autocomplete="off" prop:value=move || new_name.get() on:input=move |ev| new_name.set(event_target_value(&ev))/>
                                </div>
                                <div class="field">
                                    <label for="nphone">"Phone"</label>
                                    <input id="nphone" class="input" inputmode="tel" autocomplete="off" prop:value=move || new_phone.get() on:input=move |ev| new_phone.set(event_target_value(&ev))/>
                                </div>
                                <div class="field">
                                    <label for="nage">"Age"</label>
                                    <input id="nage" class="input" inputmode="numeric" autocomplete="off" prop:value=move || new_age.get() on:input=move |ev| new_age.set(event_target_value(&ev))/>
                                </div>
                            </div>
                        </div>
                    }.into_any(),
                }}
                <div>
                    <span class="label">"Doctor"</span>
                    {move || view! { <Chips options=doctors.get().into_iter().map(|d| (d.id, d.name)).collect() selected=doctor label="Doctor"/> }}
                    <label class="check">
                        <input type="checkbox" prop:checked=move || follow_up.get() on:change=move |ev| follow_up.set(event_target_checked(&ev))/>
                        "Follow-up visit"
                    </label>
                    <label class="check">
                        <input type="checkbox" prop:checked=move || pay_first.get() on:change=move |ev| pay_first.set(event_target_checked(&ev))/>
                        "Pay before seeing the doctor"
                    </label>
                    <ErrorNote error=error/>
                </div>
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| cancel()>{move || if given.with(Option::is_some) { "Done" } else { "Cancel" }}</button>
                <button class="btn primary" hidden=move || given.with(Option::is_some) disabled=move || busy.get() || (picked.get().is_none() && new_name.get().trim().is_empty()) on:click=save>
                    "Check in"
                </button>
            </div>
        </dialog>
    }
}

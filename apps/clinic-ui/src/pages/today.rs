//! Today's patients, with a doctor filter, and Check in.

use crate::api::{self, Data, q};
use crate::app::Ctx;
use crate::model::{Doctor, Patient, VisitRow};
use crate::util::clock;
use clinicflow_ui_kit::{Badge, Chips, Empty, ErrorNote};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;

pub fn status_badge(status: &str) -> (&'static str, &'static str) {
    match status {
        "awaiting_payment" => ("warn", "Pay first"),
        "waiting" => ("info", "Waiting"),
        "with_nurse" => ("info", "With nurse"),
        "with_doctor" => ("info", "With doctor"),
        "finished" => ("ok", "Doctor done"),
        "done" => ("ok", "Done"),
        "no_show" => ("bad", "No-show"),
        "cancelled" => ("bad", "Cancelled"),
        _ => ("", "—"),
    }
}

#[component]
pub fn Today() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let doctors = RwSignal::new(Vec::<Doctor>::new());
    let doctor = RwSignal::new(String::new());
    let rows = RwSignal::new(Vec::<VisitRow>::new());
    let error = RwSignal::new(None::<String>);
    let checking_in = RwSignal::new(false);

    let load = move || {
        spawn_local(async move {
            let d = doctor.get_untracked();
            let path = if d.is_empty() { "/visits/today".to_owned() } else { format!("/visits/today?doctor_id={}", q(&d)) };
            match api::get::<Data<Vec<VisitRow>>>(&path).await {
                Ok(r) => rows.set(r.data),
                Err(e) => {
                    ctx.check(&e);
                    error.set(Some(e));
                }
            }
        })
    };
    spawn_local(async move {
        if let Ok(d) = api::get::<Data<Vec<Doctor>>>("/doctors").await {
            doctors.set(d.data);
        }
    });
    Effect::new(move |_| {
        doctor.track();
        load();
    });

    view! {
        <div class="spread" style="margin-bottom:.8rem">
            {move || {
                let mut opts = vec![(String::new(), "All doctors".to_owned())];
                opts.extend(doctors.get().into_iter().map(|d| (d.id, d.name)));
                view! { <Chips options=opts selected=doctor label="Doctor"/> }
            }}
            <button class="btn primary" on:click=move |_| checking_in.set(true)>"Check in"</button>
        </div>
        <ErrorNote error=error/>
        <Show when=move || checking_in.get()>
            <CheckIn doctors=doctors on_done=move || { checking_in.set(false); load(); }/>
        </Show>
        <div class="panel list">
            {move || {
                let list = rows.get();
                if list.is_empty() {
                    return view! { <Empty title="No patients yet today" hint="Use Check in when a patient arrives."/> }.into_any();
                }
                list.into_iter()
                    .map(|v| {
                        let (tone, text) = status_badge(&v.status);
                        view! {
                            <div class="li">
                                <span class="token">{v.token.clone()}</span>
                                <div class="grow">
                                    <strong>{v.patient_name.clone()}</strong>
                                    <span class="muted">{format!("  {}{}", v.mrn, v.age.map(|a| format!(" · {a} y")).unwrap_or_default())}</span>
                                    <div class="muted">{v.doctor_name.clone()} " · in at " {clock(v.checked_in_at)}</div>
                                </div>
                                <Badge tone=tone>{text}</Badge>
                            </div>
                        }
                    })
                    .collect_view()
                    .into_any()
            }}
        </div>
    }
}

#[component]
fn CheckIn(doctors: RwSignal<Vec<Doctor>>, on_done: impl Fn() + Clone + Send + Sync + 'static) -> impl IntoView {
    let search = RwSignal::new(String::new());
    let found = RwSignal::new(Vec::<Patient>::new());
    let picked = RwSignal::new(None::<Patient>);
    let new_name = RwSignal::new(String::new());
    let new_phone = RwSignal::new(String::new());
    let new_age = RwSignal::new(String::new());
    let doctor = RwSignal::new(doctors.get_untracked().first().map(|d| d.id.clone()).unwrap_or_default());
    let pay_first = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);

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
                Ok(p) => api::post::<serde_json::Value>(
                    "/visits",
                    json!({"patient_id": p.id, "doctor_id": doctor.get_untracked(), "pay_first": pay_first.get_untracked()}),
                )
                .await
                .map(|_| ()),
                Err(e) => Err(e),
            };
            busy.set(false);
            match res {
                Ok(()) => done(),
                Err(e) => error.set(Some(e)),
            }
        });
    };

    view! {
        <div class="panel" style="margin-bottom:1rem">
            <div class="section spread"><h2>"Check in"</h2><button class="btn ghost small" on:click=move |_| on_done()>"Close"</button></div>
            <div class="section">
                {move || match picked.get() {
                    Some(p) => view! {
                        <div class="spread">
                            <div><strong>{p.name.clone()}</strong><span class="muted">{format!("  {} {}", p.mrn, p.phone.clone().unwrap_or_default())}</span></div>
                            <button class="btn small" on:click=move |_| picked.set(None)>"Change"</button>
                        </div>
                    }.into_any(),
                    None => view! {
                        <div class="field">
                            <label for="psearch">"Patient (name, phone or MRN)"</label>
                            <input id="psearch" class="input" autocomplete="off" prop:value=move || search.get() on:input=move |ev| search.set(event_target_value(&ev))/>
                        </div>
                        <div class="list">
                            {move || found.get().into_iter().map(|p| {
                                let p2 = p.clone();
                                view! {
                                    <button class="li" on:click=move |_| picked.set(Some(p2.clone()))>
                                        <strong>{p.name.clone()}</strong>
                                        <span class="muted">{format!("{} {}", p.mrn, p.phone.clone().unwrap_or_default())}</span>
                                    </button>
                                }
                            }).collect_view()}
                        </div>
                        <p class="muted" style="margin:.6rem 0 .3rem">"New patient"</p>
                        <div class="row">
                            <input class="input grow" placeholder="Name" aria-label="Name" prop:value=move || new_name.get() on:input=move |ev| new_name.set(event_target_value(&ev))/>
                            <input class="input" style="max-width:12rem" placeholder="Phone" aria-label="Phone" inputmode="tel" prop:value=move || new_phone.get() on:input=move |ev| new_phone.set(event_target_value(&ev))/>
                            <input class="input" style="max-width:6rem" placeholder="Age" aria-label="Age" inputmode="numeric" prop:value=move || new_age.get() on:input=move |ev| new_age.set(event_target_value(&ev))/>
                        </div>
                    }.into_any(),
                }}
            </div>
            <div class="section">
                <div class="section-title">"Doctor"</div>
                {move || view! { <Chips options=doctors.get().into_iter().map(|d| (d.id, d.name)).collect() selected=doctor label="Doctor"/> }}
                <label class="row" style="margin-top:.7rem">
                    <input type="checkbox" prop:checked=move || pay_first.get() on:change=move |ev| pay_first.set(event_target_checked(&ev))/>
                    "Pay before seeing the doctor"
                </label>
                <ErrorNote error=error/>
                <button class="btn primary" style="margin-top:.7rem" disabled=move || busy.get() || (picked.get().is_none() && new_name.get().trim().is_empty()) on:click=save>
                    "Check in"
                </button>
            </div>
        </div>
    }
}

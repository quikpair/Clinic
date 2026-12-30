//! The queue (mock-up docs/mockups/queue-tv-kiosk.html, screens 1–2): each doctor's tokens today, Call next, Recall,
//! Not here, Urgent, Cancel token and the doctor's status. Doctors see their own queue with Start consultation.
//! Refreshes every 10 seconds.

use crate::api;
use crate::app::Ctx;
use crate::util::ago_text;
use clinicflow_ui_kit::{Badge, Empty, ErrorNote};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Token {
    pub id: String,
    #[serde(default)]
    pub encounter_id: Option<String>,
    pub token_no: String,
    pub status: String,
    pub priority: String,
    pub patient_name: String,
    #[serde(default)]
    pub gender: Option<String>,
    #[serde(default)]
    pub age: Option<i64>,
    #[serde(default)]
    pub called_at: Option<i64>,
    pub called_count: i64,
    #[serde(default)]
    pub requeued_at: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct DoctorQueue {
    pub queue_id: String,
    pub doctor_name: String,
    #[serde(default)]
    pub room: Option<String>,
    pub doctor_status: String,
    #[serde(default)]
    pub delay_minutes: Option<i64>,
    #[serde(default)]
    pub status_note: Option<String>,
    #[serde(default)]
    pub now: Option<Token>,
    pub waiting: Vec<Token>,
    pub done: i64,
    pub wait_minutes: i64,
    #[serde(default)]
    pub pay_first: usize,
}

#[derive(Deserialize)]
struct Board {
    data: Vec<DoctorQueue>,
    can_call: bool,
}

#[derive(Deserialize)]
struct Mine {
    data: Option<DoctorQueue>,
    doctor: String,
}

/// "Available", "On break, back 11:30", "Running 20 min late", "Gone for the day".
pub fn doctor_status_text(status: &str, delay: Option<i64>, note: Option<&str>) -> (&'static str, String) {
    match status {
        "break" => ("", note.map(|n| format!("On break, {n}")).unwrap_or_else(|| "On break".into())),
        "late" => ("warn", format!("Running {} min late", delay.unwrap_or(0))),
        "done" => ("", "Gone for the day".into()),
        _ => ("ok", "Available".into()),
    }
}

fn minutes_text(m: i64) -> String {
    match m {
        0 => "no wait".into(),
        m if m < 60 => format!("about {m} min"),
        m => format!("about {} h {} min", m / 60, m % 60),
    }
}

fn person(t: &Token) -> String {
    let mut s = t.patient_name.clone();
    if let Some(a) = t.age {
        s.push_str(&format!(", {a} y"));
    }
    if let Some(g) = t.gender.as_deref().and_then(|g| g.chars().next()) {
        s.push_str(&format!(", {}", g.to_ascii_uppercase()));
    }
    s
}

/// "back 11:30" from minutes from now (India time).
fn back_at(minutes: i64) -> String {
    format!("back {}", crate::util::clock(js_sys::Date::now() as i64 + minutes * 60_000))
}

#[component]
pub fn Queue(doctor_view: bool) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let board = RwSignal::new(Vec::<DoctorQueue>::new());
    let can_call = RwSignal::new(false);
    let mine_name = RwSignal::new(String::new());
    let loaded = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);

    let load = move || {
        spawn_local(async move {
            let r = if doctor_view {
                api::get::<Mine>("/queue/mine").await.map(|m| {
                    mine_name.set(m.doctor);
                    (m.data.into_iter().collect::<Vec<_>>(), true)
                })
            } else {
                api::get::<Board>("/queue").await.map(|b| (b.data, b.can_call))
            };
            match r {
                Ok((d, c)) => {
                    board.set(d);
                    can_call.set(c);
                    loaded.set(true);
                }
                Err(e) => {
                    ctx.check(&e);
                    error.set(Some(e));
                }
            }
        })
    };
    load();
    crate::live::refresh(&["queue_tokens", "queues", "encounters", "practitioners", "appointments", "invoices", "payments"], 60, load);

    // Every action answers with the changed queue or token; reload the board either way.
    let run = Callback::new(move |(path, body): (String, Value)| {
        spawn_local(async move {
            match api::post::<Value>(&path, body).await {
                Ok(_) => {
                    error.set(None);
                    load();
                }
                Err(e) => {
                    ctx.check(&e);
                    error.set(Some(e));
                }
            }
        })
    });

    view! {
        <div class="page">
            <p class="muted small">
                {move || if doctor_view {
                    format!("{}, your patients today. Patients see the same tokens on the TV.", mine_name.get())
                } else {
                    "Today's tokens by doctor. Patients see the same on the TV.".to_owned()
                }}
            </p>
            <ErrorNote error=error/>
            {move || {
                let list = board.get();
                if !loaded.get() {
                    return view! { <p class="muted">"Loading…"</p> }.into_any();
                }
                if list.is_empty() {
                    return view! { <Empty title="No tokens yet today" hint="Tokens appear here when patients check in."/> }.into_any();
                }
                view! {
                    <div class="qcols" class:solo=doctor_view>
                        {list.into_iter().map(|q| view! { <Column q=q can_call=can_call.get() doctor_view=doctor_view run=run/> }).collect_view()}
                    </div>
                }.into_any()
            }}
        </div>
    }
}

#[component]
fn Column(q: DoctorQueue, can_call: bool, doctor_view: bool, run: Callback<(String, Value)>) -> impl IntoView {
    let qid = StoredValue::new(q.queue_id.clone());
    let (tone, status) = doctor_status_text(&q.doctor_status, q.delay_minutes, q.status_note.as_deref());
    let changing = RwSignal::new(false);
    let set_status = move |status: &str, delay: Option<i64>, note: Option<String>| {
        changing.set(false);
        run.run((format!("/queue/{}/doctor-status", qid.get_value()), json!({"status": status, "delay_minutes": delay, "note": note})));
    };
    let now = q.now.clone();
    let called = now.as_ref().is_some_and(|t| t.status != "in_consultation");
    // A doctor who writes on paper never opens Consult: reception says when the patient is out.
    let inside = !doctor_view && now.as_ref().is_some_and(|t| t.status == "in_consultation");
    let now_id = StoredValue::new(now.as_ref().map(|t| t.id.clone()).unwrap_or_default());
    let token_action = move |what: &'static str| run.run((format!("/queue/tokens/{}/{what}", now_id.get_value()), json!({})));
    // Start consultation: the patient goes in, and the doctor's Consult page opens on them.
    let now_visit = StoredValue::new(now.as_ref().and_then(|t| t.encounter_id.clone()));
    let start = move |_| {
        let nav = use_context::<crate::app::Nav>();
        spawn_local(async move {
            if api::post::<Value>(&format!("/queue/tokens/{}/start", now_id.get_value()), json!({})).await.is_ok()
                && let (Some(nav), Some(visit)) = (nav, now_visit.get_value())
            {
                // Switch pages after this task ends: the switch removes this page and its tasks.
                set_timeout(
                    move || {
                        nav.consult.set(Some(visit));
                        nav.page.set(crate::app::Page::Consult);
                    },
                    std::time::Duration::ZERO,
                );
            }
        });
    };
    let waiting = q.waiting.clone();
    let n_waiting = waiting.len();
    view! {
        <section class="qcol panel" aria-label=q.doctor_name.clone()>
            <header class="qcol-head">
                <div>
                    <strong>{q.doctor_name.clone()}</strong>
                    {q.room.clone().map(|r| view! { <span class="muted small">{format!(", {r}")}</span> })}
                </div>
                <button class="btn small ghost" disabled=!can_call on:click=move |_| changing.update(|c| *c = !*c) aria-expanded=move || changing.get().to_string()>
                    <Badge tone=tone>{status}</Badge>
                </button>
            </header>
            <Show when=move || changing.get()>
                <div class="chips" role="group" aria-label="Doctor status">
                    <button class="chip" on:click=move |_| set_status("available", None, None)>"Available"</button>
                    <button class="chip" on:click=move |_| set_status("break", None, Some(back_at(15)))>"Break 15 min"</button>
                    <button class="chip" on:click=move |_| set_status("break", None, Some(back_at(30)))>"Break 30 min"</button>
                    <button class="chip" on:click=move |_| set_status("late", Some(15), None)>"Late 15 min"</button>
                    <button class="chip" on:click=move |_| set_status("late", Some(30), None)>"Late 30 min"</button>
                    <button class="chip" on:click=move |_| set_status("done", None, None)>"Gone for the day"</button>
                </div>
            </Show>
            <div class="qnow">
                <span class="label small">{if called { "Called" } else { "Now" }}</span>
                <span class="qbig mono">{now.as_ref().map(|t| t.token_no.clone()).unwrap_or_else(|| "—".into())}</span>
                {now.as_ref().map(|t| view! {
                    <span class="small">
                        <strong>{person(t)}</strong>
                        <span class="muted">{match (t.status.as_str(), t.called_at) {
                            ("in_consultation", _) => ", with the doctor".to_owned(),
                            (_, Some(at)) if t.called_count > 1 => format!(", called {} times, last {}", t.called_count, ago_text(at)),
                            (_, Some(at)) => format!(", called {}", ago_text(at)),
                            _ => String::new(),
                        }}</span>
                    </span>
                })}
            </div>
            <Show when=move || can_call>
                <div class="toolbar">
                    {(!called).then(|| view! {
                        <button class="btn primary" disabled=n_waiting == 0 on:click=move |_| run.run((format!("/queue/{}/call-next", qid.get_value()), json!({}))) >"Call next"</button>
                    })}
                    {inside.then(|| view! { <button class="btn" on:click=move |_| token_action("done")>"Doctor done"</button> })}
                    {called.then(|| view! {
                        {if doctor_view {
                            view! { <button class="btn primary" on:click=start>"Start consultation"</button> }.into_any()
                        } else {
                            view! { <button class="btn primary" on:click=move |_| token_action("start")>"Gone in"</button> }.into_any()
                        }}
                        <button class="btn" on:click=move |_| token_action("recall")>"Recall"</button>
                        <button class="btn" on:click=move |_| token_action("not-here")>"Not here"</button>
                    })}
                </div>
            </Show>
            <p class="muted small">
                {format!(
                    "Waiting {n_waiting}{}, done {}{}",
                    if n_waiting > 0 { format!(", {}", minutes_text(q.wait_minutes)) } else { String::new() },
                    q.done,
                    if q.pay_first > 0 { format!(", {} paying first at billing", q.pay_first) } else { String::new() },
                )}
            </p>
            <div role="list" class="qlist">
                {waiting.into_iter().map(|t| view! { <Waiting t=t can_call=can_call doctor_view=doctor_view run=run/> }).collect_view()}
            </div>
        </section>
    }
}

#[component]
fn Waiting(t: Token, can_call: bool, doctor_view: bool, run: Callback<(String, Value)>) -> impl IntoView {
    let id = StoredValue::new(t.id.clone());
    let urgent = t.priority == "urgent";
    let token_no = t.token_no.clone();
    let cancel = move |_| {
        let ok = web_sys::window()
            .and_then(|w| w.confirm_with_message(&format!("Cancel token {token_no}? The patient left without seeing the doctor.")).ok())
            .unwrap_or(false);
        if ok {
            run.run((format!("/queue/tokens/{}/cancel", id.get_value()), json!({"reason": "Left before being seen"})));
        }
    };
    view! {
        <div class="li" role="listitem">
            <span class="token">{t.token_no.clone()}</span>
            <span class="grow clip">{person(&t)}</span>
            {urgent.then(|| view! { <Badge tone="warn">"Urgent"</Badge> })}
            {t.requeued_at.is_some().then(|| view! { <Badge tone="">"Was not here"</Badge> })}
            <Show when=move || can_call>
                <button class="btn small ghost" on:click=move |_| run.run((format!("/queue/tokens/{}/urgent", id.get_value()), json!({"urgent": !urgent})))>
                    {if urgent { "Not urgent" } else { "Urgent" }}
                </button>
                {(!doctor_view).then(|| view! { <button class="btn small ghost" on:click=cancel.clone()>"Cancel"</button> })}
            </Show>
        </div>
    }
}

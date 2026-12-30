//! Settings for admins (mock-up docs/mockups/admin-setup.html): organisation, clinics with departments and rooms,
//! staff, roles, plan and cloud sync. A side list on desktop; a row of chips on tablet and phone.
//! Company admins see everything; clinic admins their own clinics, staff and roles.

use super::bookings::{Closure, day_text, time_text};
use crate::api::{self, Data};
use crate::app::Ctx;
use crate::util::ago_text;
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, Icon, initials};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};
use std::cell::Cell;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Organisation,
    Clinics,
    Doctors,
    Staff,
    Roles,
    Attendance,
    Prices,
    Tests,
    Scans,
    Devices,
    Messages,
    Online,
    PayFirst,
    Import,
    Sharing,
    Assistants,
    Abdm,
    Templates,
    Steps,
    Activity,
    Export,
    Plan,
    Sync,
    ThisPc,
}

impl Part {
    fn label(self) -> &'static str {
        match self {
            Part::Organisation => "Organisation",
            Part::Clinics => "Clinics",
            Part::Doctors => "Doctors",
            Part::Staff => "Staff",
            Part::Roles => "Roles",
            Part::Attendance => "Attendance rules",
            Part::Prices => "Services and prices",
            Part::Tests => "Lab tests",
            Part::Scans => "Scans and rooms",
            Part::Devices => "TVs and kiosks",
            Part::Messages => "Patient messages",
            Part::Online => "Online payment",
            Part::PayFirst => "Pay first",
            Part::Import => "Import data",
            Part::Sharing => "Data sharing",
            Part::Assistants => "AI assistants",
            Part::Abdm => "ABHA (ABDM)",
            Part::Activity => "Activity",
            Part::Templates => "Doctor's templates",
            Part::Steps => "Booking steps",
            Part::Export => "Export data",
            Part::Plan => "Plan",
            Part::Sync => "Cloud sync",
            Part::ThisPc => "This PC",
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct ClinicRow {
    id: String,
    code: String,
    name: String,
    #[serde(default)]
    city: Option<String>,
    open: bool,
    departments: i64,
    rooms: i64,
}

#[component]
pub fn Settings(company_admin: bool) -> impl IntoView {
    let parts: Vec<Part> = if company_admin {
        vec![
            Part::Organisation,
            Part::Clinics,
            Part::Doctors,
            Part::Staff,
            Part::Roles,
            Part::Attendance,
            Part::Prices,
            Part::Tests,
            Part::Scans,
            Part::Templates,
            Part::Devices,
            Part::Steps,
            Part::Messages,
            Part::Online,
            Part::PayFirst,
            Part::Import,
            Part::Sharing,
            Part::Assistants,
            Part::Abdm,
            Part::Activity,
            Part::Export,
            Part::Plan,
            Part::Sync,
        ]
    } else {
        vec![
            Part::Clinics,
            Part::Doctors,
            Part::Staff,
            Part::Roles,
            Part::Attendance,
            Part::Prices,
            Part::Tests,
            Part::Scans,
            Part::Templates,
            Part::Devices,
            Part::Steps,
            Part::Messages,
            Part::Import,
            Part::Assistants,
            Part::Sync,
        ]
    };
    let has = |module: &str| expect_context::<Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.has(module)));
    let can = |what: &str| expect_context::<Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.can(what)));
    let parts: Vec<Part> = parts
        .into_iter()
        .filter(|p| match p {
            Part::Sharing => has("interoperability"),
            Part::Assistants => has("ai_connectors"),
            Part::Abdm => has("abdm"),
            Part::Online | Part::PayFirst => has("billing"),
            Part::Tests => has("laboratory"),
            Part::Scans => has("radiology"),
            Part::Templates => has("reception"),
            Part::Steps => has("booking"),
            Part::Attendance => has("hrm") && can("hrm.attendance"),
            _ => true,
        })
        .collect();
    let part = RwSignal::new(parts[0]);
    // Only the desktop app has a PC of its own to look after.
    let parts = RwSignal::new(parts);
    if company_admin {
        spawn_local(async move {
            if api::get::<Value>("/this-pc").await.is_ok() {
                parts.update(|p| p.push(Part::ThisPc));
            }
        });
    }
    view! {
        <div class="settings">
            <nav class="set-nav" aria-label="Settings">
                {move || parts.get().into_iter().map(|p| view! {
                    <button class="set-item" class:on=move || part.get() == p aria-current=move || (part.get() == p).then_some("page") on:click=move |_| part.set(p)>
                        {p.label()}
                    </button>
                }).collect_view()}
            </nav>
            <div class="set-body">
                {move || match part.get() {
                    Part::Organisation => view! { <OrganisationPart/> }.into_any(),
                    Part::Clinics => view! { <ClinicsPart company_admin=company_admin/> }.into_any(),
                    Part::Doctors => view! { <super::doctors::DoctorsPart/> }.into_any(),
                    Part::Staff => view! { <StaffPart company_admin=company_admin/> }.into_any(),
                    Part::Roles => view! { <RolesPart/> }.into_any(),
                    Part::Attendance => view! { <super::attendance_settings::RulesPart/> }.into_any(),
                    Part::Prices => view! { <super::prices::PricesPart company_admin=company_admin/> }.into_any(),
                    Part::Activity => view! { <super::activity::ActivityPart/> }.into_any(),
                    Part::Templates => view! { <super::doctor_tools::TemplatesPart/> }.into_any(),
                    Part::Steps => view! { <super::booking_steps::BookingStepsPart/> }.into_any(),
                    Part::Export => view! { <super::plan::ExportPart/> }.into_any(),
                    Part::Tests => view! { <super::lists::TestsPart/> }.into_any(),
                    Part::Scans => view! { <super::lists::ScansPart/> }.into_any(),
                    Part::Devices => view! { <super::devices::DevicesPart/> }.into_any(),
                    Part::Messages => view! { <super::messages::MessagesPart/> }.into_any(),
                    Part::PayFirst => view! { <super::pay_first::PayFirstPart/> }.into_any(),
                    Part::Online => view! { <super::pay_online::OnlinePart/> }.into_any(),
                    Part::Import => view! { <super::imports::ImportPart/> }.into_any(),
                    Part::Assistants => view! { <super::assistants::AssistantsPart/> }.into_any(),
                    Part::Sharing => view! { <super::sharing::SharingPart/> }.into_any(),
                    Part::Abdm => view! { <super::abdm::AbdmPart/> }.into_any(),
                    Part::Plan => view! { <super::plan::PlanPart/> }.into_any(),
                    Part::Sync => view! { <super::sync::CloudSync/> }.into_any(),
                    Part::ThisPc => view! { <super::this_pc::ThisPcPart/> }.into_any(),
                }}
            </div>
        </div>
    }
}

// ---------------------------------------------------------------- small form helpers (a form is one JSON value)

thread_local! {
    static NEXT: Cell<u32> = const { Cell::new(0) };
}

pub(crate) fn next_id() -> String {
    NEXT.with(|n| {
        n.set(n.get() + 1);
        format!("set-f{}", n.get())
    })
}

pub(crate) fn get_str(form: RwSignal<Value>, key: &str) -> String {
    form.with(|f| match &f[key] {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    })
}

pub(crate) fn text(label: &'static str, form: RwSignal<Value>, key: &'static str) -> impl IntoView {
    text_with(label, form, key, "text", "", Signal::derive(|| false))
}

pub(crate) fn text_with(
    label: &'static str,
    form: RwSignal<Value>,
    key: &'static str,
    kind: &'static str,
    hint: &'static str,
    locked: Signal<bool>,
) -> impl IntoView {
    let id = next_id();
    view! {
        <div class="field">
            <label for=id.clone()>{label}</label>
            <input id=id class="input" type=kind disabled=move || locked.get() prop:value=move || get_str(form, key)
                on:input=move |ev| form.update(|f| f[key] = json!(event_target_value(&ev)))/>
            {(!hint.is_empty()).then(|| view! { <span class="hint">{hint}</span> })}
        </div>
    }
}

pub(crate) fn select(label: &'static str, form: RwSignal<Value>, key: &'static str, options: Vec<(String, String)>) -> impl IntoView {
    let id = next_id();
    view! {
        <div class="field">
            <label for=id.clone()>{label}</label>
            <select id=id class="input" on:change=move |ev| form.update(|f| f[key] = json!(event_target_value(&ev)))>
                {options.into_iter().map(|(v, t)| {
                    let v2 = v.clone();
                    view! { <option value=v selected=move || get_str(form, key) == v2>{t}</option> }
                }).collect_view()}
            </select>
        </div>
    }
}

pub(crate) fn tick(label: &'static str, form: RwSignal<Value>, key: &'static str) -> impl IntoView {
    view! {
        <label class="check">
            <input type="checkbox" prop:checked=move || form.with(|f| f[key].as_bool().unwrap_or(false))
                on:change=move |ev| form.update(|f| f[key] = json!(event_target_checked(&ev)))/>
            {label}
        </label>
    }
}

pub(crate) fn opts(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter().map(|(a, b)| ((*a).into(), (*b).into())).collect()
}

const IN_USE: [(&str, &str); 2] = [("active", "In use"), ("inactive", "Not in use")];

/// A side sheet (a real dialog: focus stays inside and Esc closes it).
#[component]
pub(crate) fn Sheet(#[prop(into)] title: String, on_close: Callback<()>, children: Children) -> impl IntoView {
    let sheet = NodeRef::<leptos::html::Dialog>::new();
    Effect::new(move |_| {
        if let Some(d) = sheet.get() {
            let _ = d.show_modal();
        }
    });
    let id = next_id();
    let label_id = id.clone();
    view! {
        <dialog class="sheet" node_ref=sheet aria-labelledby=label_id on:close=move |_| on_close.run(())>
            <div class="sheet-head">
                <h2 id=id>{title}</h2>
                <button class="btn icon ghost" aria-label="Close" on:click=move |_| on_close.run(())><Icon name="close"/></button>
            </div>
            {children()}
        </dialog>
    }
}

/// Post a form; on success call `done` with the answer's data.
pub(crate) fn save(path: String, body: Value, busy: RwSignal<bool>, error: RwSignal<Option<String>>, done: impl FnOnce(Value) + 'static) {
    busy.set(true);
    error.set(None);
    spawn_local(async move {
        match api::post::<Data<Value>>(&path, body).await {
            Ok(d) => done(d.data),
            Err(e) => error.set(Some(e)),
        }
        busy.set(false);
    });
}

pub(crate) fn load<T: for<'de> Deserialize<'de> + Send + Sync + 'static>(path: &'static str, into: RwSignal<Option<T>>, error: RwSignal<Option<String>>) {
    spawn_local(async move {
        match api::get::<Data<T>>(path).await {
            Ok(d) => into.set(Some(d.data)),
            Err(e) => error.set(Some(e)),
        }
    });
}

pub(crate) fn loading() -> AnyView {
    view! { <p class="section muted">"Loading…"</p> }.into_any()
}

// ---------------------------------------------------------------- organisation

#[component]
fn OrganisationPart() -> impl IntoView {
    let form = RwSignal::new(Value::Null);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let saved = RwSignal::new(false);
    spawn_local(async move {
        match api::get::<Data<Value>>("/admin/organisation").await {
            Ok(d) => form.set(d.data),
            Err(e) => error.set(Some(e)),
        }
    });
    let locked = Signal::derive(move || form.with(|f| f["code_locked"].as_bool().unwrap_or(false)));
    let on_save = move |_| {
        saved.set(false);
        save("/admin/organisation".into(), form.get_untracked(), busy, error, move |d| {
            form.set(d);
            saved.set(true);
        });
    };
    view! {
        <div class="panel">
            {move || if form.with(Value::is_null) { loading() } else { view! {
                <div class="section">
                    <div class="section-title">"Company"</div>
                    <div class="form2">
                        {text("Company name", form, "name")}
                        {text("Legal name", form, "legal_name")}
                        {text_with("Company code", form, "code", "text", "Starts every patient number (MRN). Locked once patients exist.", locked)}
                        {text("Time zone", form, "timezone")}
                        {text_with("Phone", form, "phone", "tel", "", Signal::derive(|| false))}
                        {text_with("Email", form, "email", "email", "", Signal::derive(|| false))}
                    </div>
                </div>
                <div class="section">
                    <div class="section-title">"Address"</div>
                    <div class="form2">
                        {text("Address", form, "address")}
                        {text("City", form, "city")}
                        {text("State", form, "state")}
                        {text("PIN code", form, "postal_code")}
                    </div>
                </div>
                <div class="section">
                    <div class="section-title">"Tax"</div>
                    <div class="form2">
                        {text("GSTIN", form, "gstin")}
                        {text("PAN", form, "pan")}
                    </div>
                </div>
                <div class="section">
                    <div class="section-title">"Online booking"</div>
                    {tick("Ask patients for a one-time code (OTP) before they book", form, "booking_otp")}
                </div>
                <div class="section">
                    <ErrorNote error=error/>
                    <div class="row-end">
                        {move || saved.get().then(|| view! { <span class="muted">"Saved"</span> })}
                        <button class="btn primary" disabled=move || busy.get() on:click=on_save>"Save changes"</button>
                    </div>
                </div>
            }.into_any() }}
        </div>
        {move || form.with(Value::is_null).then(|| view! { <ErrorNote error=error/> })}
    }
}

// ---------------------------------------------------------------- clinics

#[component]
fn ClinicsPart(company_admin: bool) -> impl IntoView {
    let list = RwSignal::new(None::<Vec<ClinicRow>>);
    let error = RwSignal::new(None::<String>);
    // None: the list; Some(""): a new clinic; Some(id): one clinic.
    let open = RwSignal::new(None::<String>);
    let reload = move || load("/admin/clinics", list, error);
    reload();
    view! {
        <ErrorNote error=error/>
        {move || match open.get() {
            Some(id) => view! { <ClinicDetail id=id open=open on_saved=Callback::new(move |_| reload())/> }.into_any(),
            None => view! {
                <div class="panel">
                    <div class="section spread">
                        <span class="section-title">"Clinics"</span>
                        {company_admin.then(|| view! { <button class="btn primary" on:click=move |_| open.set(Some(String::new()))><Icon name="plus"/>"New clinic"</button> })}
                    </div>
                    {move || match list.get() {
                        None => loading(),
                        Some(cs) if cs.is_empty() => view! { <Empty title="No clinics yet" hint="Add the first clinic to start."/> }.into_any(),
                        Some(cs) => view! {
                            <div class="list">
                                {cs.into_iter().map(|c| {
                                    let id = c.id.clone();
                                    view! {
                                        <button class="li" on:click=move |_| open.set(Some(id.clone()))>
                                            <span class="grow">
                                                <strong>{format!("{}, {}", c.code, c.name)}</strong>
                                                <div class="sub">{format!("{} departments, {} rooms{}", c.departments, c.rooms, c.city.map(|a| format!(", {a}")).unwrap_or_default())}</div>
                                            </span>
                                            {if c.open { view! { <Badge tone="ok">"Open"</Badge> } } else { view! { <Badge tone="muted">"Closed"</Badge> } }}
                                        </button>
                                    }
                                }).collect_view()}
                            </div>
                        }.into_any(),
                    }}
                </div>
            }.into_any(),
        }}
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Dept {
    id: String,
    code: String,
    name: String,
    status: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct RoomRow {
    id: String,
    name: String,
    department_id: Option<String>,
    floor: Option<String>,
    status: String,
}

#[derive(Clone, Debug, Deserialize)]
struct ClinicFull {
    clinic: Value,
    departments: Vec<Dept>,
    rooms: Vec<RoomRow>,
}

#[component]
fn ClinicDetail(id: String, open: RwSignal<Option<String>>, on_saved: Callback<()>) -> impl IntoView {
    let booking = expect_context::<crate::app::Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.has("booking")));
    let attendance = expect_context::<crate::app::Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.has("hrm") && s.can("hrm.attendance")));
    let is_new = id.is_empty();
    let form = RwSignal::new(if is_new { json!({"open": true, "call_order": "booked", "timezone": "Asia/Kolkata"}) } else { Value::Null });
    let depts = RwSignal::new(Vec::<Dept>::new());
    let rooms = RwSignal::new(Vec::<RoomRow>::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let saved = RwSignal::new(false);
    let sheet = RwSignal::new(None::<(&'static str, Value)>);
    let cid = StoredValue::new(id.clone());
    let refresh = move || {
        let id = cid.get_value();
        if id.is_empty() {
            return;
        }
        spawn_local(async move {
            match api::get::<Data<ClinicFull>>(&format!("/admin/clinics/{id}")).await {
                Ok(d) => {
                    form.set(d.data.clinic);
                    depts.set(d.data.departments);
                    rooms.set(d.data.rooms);
                }
                Err(e) => error.set(Some(e)),
            }
        });
    };
    refresh();
    let locked = Signal::derive(move || form.with(|f| f["code_locked"].as_bool().unwrap_or(false)));
    let on_save = move |_| {
        saved.set(false);
        let id = cid.get_value();
        let path = if id.is_empty() { "/admin/clinics".to_owned() } else { format!("/admin/clinics/{id}") };
        let mut body = form.get_untracked();
        if body["same_day_until"].as_str() == Some("") {
            body["same_day_until"] = Value::Null;
        }
        save(path, body, busy, error, move |d| {
            let new_id = d["id"].as_str().unwrap_or_default().to_owned();
            form.set(d);
            saved.set(true);
            on_saved.run(());
            if cid.get_value().is_empty() {
                cid.set_value(new_id.clone());
                open.set(Some(new_id));
            }
        });
    };
    let title = move || {
        if form.with(Value::is_null) {
            String::new()
        } else if cid.get_value().is_empty() {
            "New clinic".into()
        } else {
            form.with(|f| f["name"].as_str().unwrap_or_default().to_owned())
        }
    };
    view! {
        <div class="spread">
            <button class="btn ghost" on:click=move |_| open.set(None)><Icon name="back"/>"All clinics"</button>
        </div>
        <div class="panel">
            {move || if form.with(Value::is_null) { loading() } else { view! {
                <div class="section"><div class="section-title">{title}</div>
                    <div class="form2">
                        {text("Clinic name", form, "name")}
                        {text_with("Clinic code", form, "code", "text", "In visit, bill and prescription numbers. Locked once bills exist.", locked)}
                        {text_with("Phone", form, "phone", "tel", "", Signal::derive(|| false))}
                        {text_with("Email", form, "email", "email", "", Signal::derive(|| false))}
                        {text("Address", form, "line1")}
                        {text("City", form, "city")}
                        {text("State", form, "state")}
                        {text("PIN code", form, "postal_code")}
                        {text("Map link", form, "map_url")}
                        {text("Time zone", form, "timezone")}
                    </div>
                    {tick("Open — patients can book and check in here", form, "open")}
                </div>
                <div class="section">
                    <div class="section-title">"Tokens and booking"</div>
                    <div class="form2">
                        {select("Who the doctor calls next", form, "call_order", opts(&[("booked", "By booked token number"), ("arrival", "In the order patients reach")]))}
                        {text_with("Online booking for today closes at", form, "same_day_until", "time", "Leave empty to allow booking until the last free time.", Signal::derive(|| false))}
                    </div>
                </div>
                <div class="section">
                    <ErrorNote error=error/>
                    <div class="row-end">
                        {move || saved.get().then(|| view! { <span class="muted">"Saved"</span> })}
                        <button class="btn primary" disabled=move || busy.get() on:click=on_save>{if is_new { "Add clinic" } else { "Save changes" }}</button>
                    </div>
                </div>
            }.into_any() }}
        </div>
        {(!is_new && attendance).then(|| view! { <super::attendance_settings::PlacePanel clinic_id=cid.get_value()/> })}
        {(!is_new && booking).then(|| view! { <ClosuresPanel clinic_id=cid.get_value()/> })}
        {(!is_new).then(|| view! {
            <div class="set-two">
                <div class="panel">
                    <div class="section spread">
                        <span class="section-title">"Departments"</span>
                        <button class="btn small" on:click=move |_| sheet.set(Some(("department", json!({"status": "active"})))) ><Icon name="plus"/>"New department"</button>
                    </div>
                    {move || {
                        let ds = depts.get();
                        if ds.is_empty() { return view! { <Empty title="No departments" hint="E.g. General Medicine, Paediatrics."/> }.into_any() }
                        view! { <div class="list">{ds.into_iter().map(|d| {
                            let v = json!({"id": d.id, "code": d.code, "name": d.name, "status": d.status});
                            view! {
                                <button class="li" on:click=move |_| sheet.set(Some(("department", v.clone())))>
                                    <span class="grow"><strong>{d.name.clone()}</strong><div class="sub">{d.code.clone()}</div></span>
                                    {(d.status != "active").then(|| view! { <Badge tone="muted">"Not in use"</Badge> })}
                                </button>
                            }
                        }).collect_view()}</div> }.into_any()
                    }}
                </div>
                <div class="panel">
                    <div class="section spread">
                        <span class="section-title">"Rooms"</span>
                        <button class="btn small" on:click=move |_| sheet.set(Some(("room", json!({"status": "active", "department_id": ""})))) ><Icon name="plus"/>"New room"</button>
                    </div>
                    {move || {
                        let rs = rooms.get();
                        if rs.is_empty() { return view! { <Empty title="No rooms" hint="Rooms show on tokens and the TV screen."/> }.into_any() }
                        let ds = depts.get();
                        view! { <div class="list">{rs.into_iter().map(|r| {
                            let dept = r.department_id.as_ref().and_then(|d| ds.iter().find(|x| &x.id == d)).map(|d| d.name.clone());
                            let sub = [r.floor.clone(), dept].into_iter().flatten().collect::<Vec<_>>().join(", ");
                            let v = json!({"id": r.id, "name": r.name, "floor": r.floor, "department_id": r.department_id.clone().unwrap_or_default(), "status": r.status});
                            view! {
                                <button class="li" on:click=move |_| sheet.set(Some(("room", v.clone())))>
                                    <span class="grow"><strong>{r.name.clone()}</strong><div class="sub">{sub}</div></span>
                                    {(r.status != "active").then(|| view! { <Badge tone="muted">"Not in use"</Badge> })}
                                </button>
                            }
                        }).collect_view()}</div> }.into_any()
                    }}
                </div>
            </div>
        })}
        {move || sheet.get().map(|(kind, v)| view! {
            <PlaceSheet kind=kind start=v clinic_id=cid.get_value() depts=depts.get_untracked()
                on_close=Callback::new(move |changed: bool| { sheet.set(None); if changed { refresh(); on_saved.run(()); } })/>
        })}
    }
}

/// Days the clinic is closed (mock-up docs/mockups/clinic-closures.html).
#[component]
fn ClosuresPanel(clinic_id: String) -> impl IntoView {
    let cid = StoredValue::new(clinic_id);
    let list = RwSignal::new(None::<Vec<Closure>>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let adding = RwSignal::new(false);
    let refresh = move || {
        spawn_local(async move {
            match api::get::<Data<Vec<Closure>>>(&format!("/admin/clinics/{}/closures", cid.get_value())).await {
                Ok(d) => list.set(Some(d.data)),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    refresh();
    view! {
        <div class="panel">
            <div class="section spread">
                <span class="section-title">"Days closed"</span>
                <button class="btn small" on:click=move |_| adding.set(true)><Icon name="plus"/>"Add closed days"</button>
            </div>
            <ErrorNote error=error/>
            {move || match list.get() {
                None => loading(),
                Some(l) if l.is_empty() => view! { <Empty title="No closed days coming up" hint="E.g. Onam, Eid, a power cut. Nobody can book on those days."/> }.into_any(),
                Some(l) => view! { <div class="list">{l.into_iter().map(|c| {
                    let id = StoredValue::new(c.id.clone());
                    let cancelled = match c.cancelled_count { 0 => String::new(), 1 => ", 1 booking cancelled".into(), n => format!(", {n} bookings cancelled") };
                    view! {
                        <div class="li">
                            <span class="grow"><strong>{c.when()}</strong><div class="sub">{format!("{}{cancelled}", c.reason)}</div></span>
                            <button class="btn small" disabled=move || busy.get() on:click=move |_| {
                                save(format!("/admin/clinics/{}/closures/{}/remove", cid.get_value(), id.get_value()), json!({}), busy, error, move |_| refresh());
                            }>"Open again"</button>
                        </div>
                    }
                }).collect_view()}</div> }.into_any(),
            }}
        </div>
        {move || adding.get().then(|| view! {
            <ClosureSheet clinic_id=cid.get_value() on_close=Callback::new(move |changed: bool| { adding.set(false); if changed { refresh(); } })/>
        })}
    }
}

#[derive(Clone, Debug, Deserialize)]
struct ScanMet {
    starts_at: i64,
    scan: String,
    patient_name: String,
    phone: Option<String>,
}

/// What the chosen time meets.
#[derive(Clone, Debug, Deserialize)]
struct AllMeets {
    bookings: Vec<Meets>,
    scans: Vec<ScanMet>,
}

#[derive(Clone, Debug, Deserialize)]
struct Meets {
    starts_at: String,
    token: Option<String>,
    patient_name: String,
    phone: Option<String>,
}

#[component]
fn ClosureSheet(clinic_id: String, on_close: Callback<bool>) -> impl IntoView {
    let cid = StoredValue::new(clinic_id);
    let form = RwSignal::new(json!({"from_date": "", "to_date": "", "part": "days", "from_time": "", "to_time": "", "reason": "", "cancel": true}));
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let meets = RwSignal::new(None::<Vec<Meets>>);
    let scans = RwSignal::new(Vec::<ScanMet>::new());
    let body = move || {
        let mut b = form.get_untracked();
        if b["part"] == json!("days") {
            b["from_time"] = json!("");
            b["to_time"] = json!("");
        } else {
            b["to_date"] = json!("");
        }
        b
    };
    // Which bookings the chosen time meets. Asked again only when the time changes, not while the reason is typed.
    let when =
        Memo::new(move |_| form.with(|f| ["part", "from_date", "to_date", "from_time", "to_time"].map(|k| f[k].as_str().unwrap_or_default().to_owned())));
    Effect::new(move |_| {
        let w = when.get();
        meets.set(None);
        scans.set(vec![]);
        if w[1].is_empty() || (w[0] == "times" && (w[3].is_empty() || w[4].is_empty())) {
            return;
        }
        spawn_local(async move {
            let r = api::post::<Data<AllMeets>>(&format!("/admin/clinics/{}/closures/preview", cid.get_value()), body()).await;
            if when.try_get_untracked().as_ref() != Some(&w) {
                return;
            }
            match r {
                Ok(d) => {
                    error.set(None);
                    meets.set(Some(d.data.bookings));
                    scans.set(d.data.scans);
                }
                Err(e) => error.set(Some(e)),
            }
        });
    });
    let plain = Signal::derive(|| false);
    view! {
        <Sheet title="Add closed days" on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body">
                <div>
                    {select("Closed for", form, "part", opts(&[("days", "Whole days"), ("times", "Part of a day")]))}
                    {move || if when.with(|w| w[0] == "days") { view! {
                        <div class="set-two">
                            {text_with("From", form, "from_date", "date", "", plain)}
                            {text_with("To", form, "to_date", "date", "Leave empty for one day.", plain)}
                        </div>
                    }.into_any() } else { view! {
                        {text_with("Day", form, "from_date", "date", "", plain)}
                        <div class="set-two">
                            {text_with("From time", form, "from_time", "time", "", plain)}
                            {text_with("To time", form, "to_time", "time", "", plain)}
                        </div>
                    }.into_any() }}
                    {text_with("Reason", form, "reason", "text", "Patients see this when they try to book, e.g. Onam.", plain)}
                    {move || meets.get().map(|m| if m.is_empty() {
                        view! { <p class="muted">"No bookings at this time."</p> }.into_any()
                    } else {
                        let n = m.len();
                        view! {
                            <p><strong>{if n == 1 { "1 booking is at this time".to_owned() } else { format!("{n} bookings are at this time") }}</strong></p>
                            {tick("Cancel them and tell the patients on WhatsApp", form, "cancel")}
                            {move || (!form.with(|f| f["cancel"].as_bool().unwrap_or(false))).then(|| view! { <p class="muted small">"They stay in Bookings. Call the patients and move each one to another day."</p> })}
                            <div class="list">{m.into_iter().map(|b| {
                                let (d, t) = b.starts_at.split_once('T').map(|(d, t)| (d.to_owned(), t.to_owned())).unwrap_or_default();
                                view! { <div class="li"><span class="grow">{b.patient_name}<div class="sub">{format!("{}, {}", day_text(&d), b.token.map(|t| format!("token {t}")).unwrap_or_else(|| time_text(&t)))}</div></span>
                                    <span class="sub mono">{b.phone}</span></div> }
                            }).collect_view()}</div>
                        }.into_any()
                    })}
                    {move || Some(scans.get()).filter(|s| !s.is_empty()).map(|s| view! {
                        <p><strong>{if s.len() == 1 { "1 scan is booked at this time".to_owned() } else { format!("{} scans are booked at this time", s.len()) }}</strong></p>
                        <p class="muted small">"Scans are not cancelled. The scan desk is told to call these patients and move them."</p>
                        <div class="list">{s.into_iter().map(|x| view! {
                            <div class="li"><span class="grow">{x.patient_name}<div class="sub">{format!("{}, {}, {}", x.scan, day_text(&super::bills::day_of(x.starts_at)), crate::util::clock(x.starts_at))}</div></span>
                                <span class="sub mono">{x.phone}</span></div>
                        }).collect_view()}</div>
                    })}
                    <ErrorNote error=error/>
                </div>
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(false)>"Back"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=move |_| {
                    save(format!("/admin/clinics/{}/closures", cid.get_value()), body(), busy, error, move |_| on_close.run(true));
                }>{move || match meets.get().map(|m| m.len()).filter(|n| *n > 0 && form.with(|f| f["cancel"].as_bool().unwrap_or(false))) {
                    Some(1) => "Close and cancel 1 booking".to_owned(),
                    Some(n) => format!("Close and cancel {n} bookings"),
                    None => "Close the clinic".to_owned(),
                }}</button>
            </div>
        </Sheet>
    }
}

/// Add or change a department or a room.
#[component]
fn PlaceSheet(kind: &'static str, start: Value, clinic_id: String, depts: Vec<Dept>, on_close: Callback<bool>) -> impl IntoView {
    let is_new = start["id"].as_str().unwrap_or_default().is_empty();
    let form = RwSignal::new(start);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let room = kind == "room";
    let title = match (room, is_new) {
        (false, true) => "New department",
        (false, false) => "Department",
        (true, true) => "New room",
        (true, false) => "Room",
    };
    let path = format!("/admin/clinics/{clinic_id}/{}", if room { "rooms" } else { "departments" });
    let on_save = move |_| save(path.clone(), form.get_untracked(), busy, error, move |_| on_close.run(true));
    let mut dept_opts = vec![(String::new(), "No department".to_owned())];
    dept_opts.extend(depts.into_iter().filter(|d| d.status == "active").map(|d| (d.id, d.name)));
    view! {
        <Sheet title=title on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body">
                <div>
                    {if room {
                        view! {
                            {text("Room name", form, "name")}
                            {text("Floor", form, "floor")}
                            {select("Department", form, "department_id", dept_opts.clone())}
                        }.into_any()
                    } else {
                        view! {
                            {text("Department name", form, "name")}
                            {text_with("Code", form, "code", "text", "Short, e.g. GEN", Signal::derive(|| false))}
                        }.into_any()
                    }}
                    {select("Status", form, "status", opts(&IN_USE))}
                </div>
                <ErrorNote error=error/>
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(false)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=on_save>{if is_new { "Add" } else { "Save changes" }}</button>
            </div>
        </Sheet>
    }
}

// ---------------------------------------------------------------- staff

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct GrantRow {
    role: String,
    clinic_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct StaffRow {
    id: String,
    name: String,
    email: String,
    phone: Option<String>,
    status: String,
    last_login_at: Option<i64>,
    roles: Vec<GrantRow>,
    default_clinic: Option<String>,
    can_sign_in: bool,
}

fn role_label(key: &str) -> &'static str {
    clinicflow_domain::roles::Role::parse(key).map(|r| r.label()).unwrap_or("Staff")
}

#[component]
fn StaffPart(company_admin: bool) -> impl IntoView {
    let list = RwSignal::new(None::<Vec<StaffRow>>);
    let clinics = RwSignal::new(None::<Vec<ClinicRow>>);
    let error = RwSignal::new(None::<String>);
    let search = RwSignal::new(String::new());
    let sheet = RwSignal::new(None::<Option<StaffRow>>);
    let reload = move || load("/admin/staff", list, error);
    reload();
    load("/admin/clinics", clinics, error);
    let clinic_name = move |id: &Option<String>| match id {
        None => "All clinics".to_owned(),
        Some(id) => clinics.with(|cs| cs.as_ref().and_then(|cs| cs.iter().find(|c| &c.id == id)).map(|c| c.name.clone()).unwrap_or_default()),
    };
    view! {
        <ErrorNote error=error/>
        <div class="panel">
            <div class="section spread">
                <input class="input set-search" type="search" placeholder="Find by name or email" aria-label="Find staff" prop:value=move || search.get() on:input=move |ev| search.set(event_target_value(&ev))/>
                <button class="btn primary" on:click=move |_| sheet.set(Some(None))><Icon name="plus"/>"Add staff"</button>
            </div>
            {move || {
                let Some(all) = list.get() else { return loading() };
                let q = search.get().to_lowercase();
                let rows: Vec<StaffRow> = all.into_iter().filter(|s| q.is_empty() || s.name.to_lowercase().contains(&q) || s.email.contains(&q)).collect();
                if rows.is_empty() {
                    return view! { <Empty title="Nobody here" hint="Add staff so they can sign in."/> }.into_any();
                }
                view! { <div style="--cols:minmax(230px,1.6fr) minmax(200px,1.8fr) minmax(130px,1fr) 110px;--cols-m:minmax(200px,1.4fr) minmax(170px,1.4fr) 110px">
                <div class="thead" aria-hidden="true"><span>"Name"</span><span>"Works as"</span><span class="lg">"Last here"</span><span></span></div>
                <div class="list">{rows.into_iter().map(|s| {
                    let where_ = s.roles.iter().map(|g| format!("{}, {}", role_label(&g.role), clinic_name(&g.clinic_id))).collect::<Vec<_>>().join("; ");
                    let where_ = if where_.is_empty() { "No roles yet".to_owned() } else { where_ };
                    let seen = s.last_login_at.map(|t| format!("Signed in {}", ago_text(t))).unwrap_or_else(|| if s.can_sign_in { "Not signed in yet" } else { "Does not sign in" }.into());
                    let off = s.status != "active";
                    let row = s.clone();
                    view! {
                        <button class="li trow" on:click=move |_| sheet.set(Some(Some(row.clone())))>
                            <span class="who-cell grow"><span class="avatar" aria-hidden="true">{initials(&s.name)}</span>
                                <span class="grow"><strong>{s.name.clone()}</strong>
                                    <div class="sub clip">{s.email.clone()}</div>
                                    <div class="sub side">{where_.clone()}</div></span></span>
                            <span class="x">{where_}</span>
                            <span class="x lg">{seen}</span>
                            {off.then(|| view! { <Badge tone="warn">"Access off"</Badge> })}
                        </button>
                    }
                }).collect_view()}</div></div> }.into_any()
            }}
        </div>
        {move || sheet.get().map(|who| view! {
            <StaffSheet who=who clinics=clinics.get_untracked().unwrap_or_default() company_admin=company_admin
                on_close=Callback::new(move |changed: bool| { sheet.set(None); if changed { reload(); } })/>
        })}
    }
}

#[component]
fn StaffSheet(who: Option<StaffRow>, clinics: Vec<ClinicRow>, company_admin: bool, on_close: Callback<bool>) -> impl IntoView {
    let is_new = who.is_none();
    let first_clinic = clinics.first().map(|c| c.id.clone()).unwrap_or_default();
    let start = match &who {
        Some(s) => json!({
            "name": s.name, "email": s.email, "phone": s.phone,
            "roles": s.roles.iter().map(|g| json!({"role": g.role, "clinic_id": g.clinic_id.clone().unwrap_or_default()})).collect::<Vec<_>>(),
            "default_clinic": s.default_clinic.clone().unwrap_or_default(), "signs_in": s.can_sign_in, "password": "",
        }),
        None => {
            json!({"name": "", "email": "", "password": "", "roles": [{"role": "receptionist", "clinic_id": first_clinic}], "default_clinic": first_clinic, "signs_in": true})
        }
    };
    let form = RwSignal::new(start);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let new_password = RwSignal::new(String::new());
    let note = RwSignal::new(None::<&'static str>);
    let id = who.as_ref().map(|s| s.id.clone()).unwrap_or_default();
    let access_on = who.as_ref().is_none_or(|s| s.status == "active");

    // Roles an admin can give: company admin only by company admins.
    let role_opts: Vec<(String, String)> = clinicflow_domain::roles::Role::ALL
        .into_iter()
        .filter(|r| company_admin || *r != clinicflow_domain::roles::Role::CompanyAdmin)
        .map(|r| (r.as_str().to_owned(), r.label().to_owned()))
        .collect();
    let mut where_opts: Vec<(String, String)> = Vec::new();
    if company_admin {
        where_opts.push((String::new(), "All clinics".into()));
    }
    where_opts.extend(clinics.iter().map(|c| (c.id.clone(), c.name.clone())));
    let opens_opts: Vec<(String, String)> = clinics.iter().map(|c| (c.id.clone(), c.name.clone())).collect();

    let path = if is_new { "/admin/staff".to_owned() } else { format!("/admin/staff/{id}") };
    let could = who.as_ref().is_some_and(|s| s.can_sign_in);
    let signs_in = Memo::new(move |_| form.with(|f| f["signs_in"] == true));
    // Off for someone new: they are most likely support staff.
    Effect::new(move |was: Option<bool>| {
        let on = signs_in.get();
        if is_new && was == Some(!on) {
            form.update(|f| {
                let (from, to) = if on { ("support_staff", "receptionist") } else { ("receptionist", "support_staff") };
                if f["roles"][0]["role"] == from {
                    f["roles"][0]["role"] = json!(to);
                }
            });
        }
        on
    });
    let on_save = move |_| {
        let mut body = form.get_untracked();
        body["never_signs_in"] = json!(!signs_in.get_untracked());
        save(path.clone(), body, busy, error, move |_| on_close.run(true));
    };
    let id2 = id.clone();
    let toggle = move |_| {
        let id = id2.clone();
        save(format!("/admin/staff/{id}/access"), json!({"on": !access_on}), busy, error, move |_| on_close.run(true));
    };
    let id3 = id.clone();
    let reset = move |_| {
        let id = id3.clone();
        let body = json!({"password": new_password.get_untracked()});
        save(format!("/admin/staff/{id}/password"), body, busy, error, move |_| {
            new_password.set(String::new());
            note.set(Some("Password changed. They are signed out everywhere and use the new one next time."));
        });
    };

    let id4 = id.clone();
    let lost_phone = move |_| {
        save(format!("/admin/staff/{id4}/two-step-off"), json!({}), busy, error, move |_| {
            note.set(Some("Two-step sign-in is off for them. They sign in with the password alone until they turn it on again."));
        });
    };

    let roles_view = move || {
        let n = form.with(|f| f["roles"].as_array().map(Vec::len).unwrap_or(0));
        (0..n)
            .map(|i| {
                let role_now = move || form.with(|f| f["roles"][i]["role"].as_str().unwrap_or_default().to_owned());
                let clinic_now = move || form.with(|f| f["roles"][i]["clinic_id"].as_str().unwrap_or_default().to_owned());
                let ro = role_opts.clone();
                let wo = where_opts.clone();
                view! {
                    <div class="grant">
                        <select class="input" aria-label="Role" on:change=move |ev| form.update(|f| f["roles"][i]["role"] = json!(event_target_value(&ev)))>
                            {ro.into_iter().map(|(v, t)| { let v2 = v.clone(); view! { <option value=v selected=move || role_now() == v2>{t}</option> } }).collect_view()}
                        </select>
                        <select class="input" aria-label="Where" disabled=move || role_now() == "company_admin" on:change=move |ev| form.update(|f| f["roles"][i]["clinic_id"] = json!(event_target_value(&ev)))>
                            {wo.into_iter().map(|(v, t)| { let v2 = v.clone(); view! { <option value=v selected=move || clinic_now() == v2>{t}</option> } }).collect_view()}
                        </select>
                        <button class="btn icon ghost" aria-label="Remove this role" on:click=move |_| form.update(|f| { if let Some(a) = f["roles"].as_array_mut() { a.remove(i); } })><Icon name="close"/></button>
                    </div>
                }
            })
            .collect_view()
    };
    let add_role = {
        let c = clinics.first().map(|c| c.id.clone()).unwrap_or_default();
        move |_| {
            form.update(|f| {
                if let Some(a) = f["roles"].as_array_mut() {
                    a.push(json!({"role": "receptionist", "clinic_id": c.clone()}));
                }
            })
        }
    };
    let no_roles = move || form.with(|f| f["roles"].as_array().is_none_or(Vec::is_empty));

    view! {
        <Sheet title=if is_new { "Add staff".to_owned() } else { who.as_ref().map(|s| s.name.clone()).unwrap_or_default() } on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body">
                <div>
                    {text("Name", form, "name")}
                    {text_with("Phone", form, "phone", "tel", "", Signal::derive(|| false))}
                    {tick("Can sign in", form, "signs_in")}
                    {move || if signs_in.get() {
                        view! {
                            {text_with("Email", form, "email", "email", "They sign in with this.", Signal::derive(|| false))}
                            {(!could).then(|| text_with("First password", form, "password", "text", "At least 8 characters. Give it to them; they can change it later.", Signal::derive(|| false)))}
                        }.into_any()
                    } else {
                        view! { <p class="muted small">"For cleaners, helpers and others who only need attendance and salary. They do not count in your plan's staff."</p> }.into_any()
                    }}
                </div>
                <div>
                    <span class="label">"Roles and where"</span>
                    {roles_view}
                    {move || no_roles().then(|| view! { <p class="note warn">"No roles yet — this person won't be able to do anything until you add one."</p> })}
                    <div><button class="btn small" on:click=add_role><Icon name="plus"/>"Add a role"</button></div>
                </div>
                <div>
                    {select("Opens in", form, "default_clinic", opens_opts)}
                </div>
                {could.then(|| view! {
                    <div>
                        <span class="label">"Password"</span>
                        <div class="grant two">
                            <input class="input" type="text" aria-label="New password" placeholder="New password (8 or more)" prop:value=move || new_password.get() on:input=move |ev| new_password.set(event_target_value(&ev))/>
                            <button class="btn" disabled=move || busy.get() || new_password.get().chars().count() < 8 on:click=reset.clone()>"Reset password"</button>
                        </div>
                        <button class="btn ghost small" disabled=move || busy.get() on:click=lost_phone.clone()>"Lost their phone? Turn off two-step sign-in"</button>
                        {move || note.get().map(|n| view! { <p class="note ok">{n}</p> })}
                    </div>
                })}
                {(!is_new).then(|| view! {
                    <div>
                        <span class="label">{if could { "Access" } else { "Still works here" }}</span>
                        <p class="muted small">{if !could { "Turn this off when they leave. Their attendance and salary history stays." } else if access_on { "Turning access off signs them out at once. Their history stays." } else { "Their access is off. Turn it on to let them sign in again." }}</p>
                        <div><button class="btn" class:danger=access_on disabled=move || busy.get() on:click=toggle.clone()>{match (could, access_on) { (true, true) => "Turn off access", (true, false) => "Turn on access", (false, true) => "Turn off", (false, false) => "Turn on" }}</button></div>
                    </div>
                })}
                <ErrorNote error=error/>
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(false)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=on_save>{if is_new { "Add staff" } else { "Save changes" }}</button>
            </div>
        </Sheet>
    }
}

// ---------------------------------------------------------------- roles

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct RoleRow {
    key: String,
    label: String,
    fixed: bool,
    permissions: Vec<String>,
    people: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct PermRow {
    key: String,
    label: String,
    group: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct RolesData {
    roles: Vec<RoleRow>,
    permissions: Vec<PermRow>,
    mine: Vec<String>,
    company_admin: bool,
}

#[component]
fn RolesPart() -> impl IntoView {
    let data = RwSignal::new(None::<RolesData>);
    let error = RwSignal::new(None::<String>);
    let open = RwSignal::new(None::<RoleRow>);
    let reload = move || load("/admin/roles", data, error);
    reload();
    view! {
        <ErrorNote error=error/>
        <div class="panel">
            <div class="section">
                <div class="section-title">"Roles"</div>
                <p class="muted">"What each role may do. Changes apply the next time staff sign in."</p>
            </div>
            {move || {
                let Some(d) = data.get() else { return loading() };
                let total = d.permissions.len();
                view! { <div class="list">{d.roles.into_iter().map(|r| {
                    let row = r.clone();
                    view! {
                        <button class="li" on:click=move |_| open.set(Some(row.clone()))>
                            <span class="grow">
                                <strong>{r.label.clone()}</strong>
                                <div class="sub">{if r.fixed { "Everything — cannot be changed".to_owned() } else { format!("{} of {total} things", r.permissions.len()) }}</div>
                            </span>
                            <span class="sub">{match r.people { 0 => "Nobody".to_owned(), 1 => "1 person".to_owned(), n => format!("{n} people") }}</span>
                        </button>
                    }
                }).collect_view()}</div> }.into_any()
            }}
        </div>
        {move || open.get().zip(data.get()).map(|(r, d)| view! {
            <RoleSheet role=r data=d on_close=Callback::new(move |changed: bool| { open.set(None); if changed { reload(); } })/>
        })}
    }
}

#[component]
fn RoleSheet(role: RoleRow, data: RolesData, on_close: Callback<bool>) -> impl IntoView {
    let picked = RwSignal::new(role.permissions.clone());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let locked_role = role.fixed || (role.key == "clinic_admin" && !data.company_admin);
    let mut groups: Vec<String> = Vec::new();
    for p in &data.permissions {
        if !groups.contains(&p.group) {
            groups.push(p.group.clone());
        }
    }
    let key = role.key.clone();
    let on_save = move |_| {
        let body = json!({"permissions": picked.get_untracked()});
        save(format!("/admin/roles/{key}"), body, busy, error, move |_| on_close.run(true));
    };
    let mine = data.mine.clone();
    view! {
        <Sheet title=role.label.clone() on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body">
                {if role.fixed {
                    view! { <p class="muted">"Company admins can do everything, always."</p> }.into_any()
                } else if locked_role {
                    view! { <p class="muted">"Only a company admin can change what clinic admins may do."</p> }.into_any()
                } else {
                    view! { <p class="muted small">"Greyed-out permissions are ones you don't hold yourself, so you can't grant them."</p> }.into_any()
                }}
                {groups.into_iter().map(|g| {
                    let perms: Vec<PermRow> = data.permissions.iter().filter(|p| p.group == g).cloned().collect();
                    let mine = mine.clone();
                    view! {
                        <div>
                            <span class="label">{g.clone()}</span>
                            {perms.into_iter().map(|p| {
                                let k = p.key.clone();
                                let k2 = p.key.clone();
                                let blocked = locked_role || !mine.contains(&p.key);
                                view! {
                                    <label class="check" class:muted=blocked>
                                        <input type="checkbox" disabled=blocked prop:checked=move || picked.with(|v| v.contains(&k))
                                            on:change=move |ev| {
                                                let on = event_target_checked(&ev);
                                                let k = k2.clone();
                                                picked.update(|v| { v.retain(|x| *x != k); if on { v.push(k); } });
                                            }/>
                                        {p.label.clone()}
                                    </label>
                                }
                            }).collect_view()}
                        </div>
                    }
                }).collect_view()}
                <ErrorNote error=error/>
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(false)>{if locked_role { "Close" } else { "Cancel" }}</button>
                {(!locked_role).then(|| view! { <button class="btn primary" disabled=move || busy.get() on:click=on_save.clone()>"Save changes"</button> })}
            </div>
        </Sheet>
    }
}

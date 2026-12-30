//! Settings › Devices (mock-up docs/mockups/queue-tv-kiosk.html, notes under screen 3): add a TV or a kiosk, get a
//! 6-digit code (10 minutes) to type on it once at `/tv` or `/kiosk`, make a new code, remove it.

use super::settings::{Sheet, get_str, loading, save, select, text, tick};
use crate::api::{self, Data};
use crate::model::Practitioner;
use crate::util::ago_text;
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, Icon};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Device {
    id: String,
    clinic_id: String,
    clinic_name: String,
    #[serde(rename = "type")]
    kind: String,
    name: String,
    status: String,
    #[serde(default)]
    last_seen_at: Option<i64>,
    #[serde(default)]
    kiosk: Option<Rules>,
    #[serde(default)]
    tv: Option<TvRules>,
}

/// What a TV shows.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
struct TvRules {
    doctors: Vec<String>,
    #[serde(default)]
    ticker: Option<String>,
}

/// What a kiosk may do.
#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Rules {
    walk_ins: bool,
    register: bool,
    slips: bool,
    doctors: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Clinic {
    id: String,
    name: String,
}

#[derive(Clone, Debug, Deserialize)]
struct WithCode {
    data: Device,
    code: String,
    company: String,
}

fn kind_name(kind: &str) -> &'static str {
    match kind {
        "tv" => "TV",
        "attendance" => "Attendance screen",
        _ => "Kiosk",
    }
}

/// Where a device opens ClinicFlow: this server's address.
fn screen_link(kind: &str) -> String {
    let b = api::base();
    let origin = if b.is_empty() { web_sys::window().and_then(|w| w.location().origin().ok()).unwrap_or_default() } else { b };
    format!("{origin}/{kind}")
}

#[component]
pub fn DevicesPart() -> impl IntoView {
    let hrm = expect_context::<crate::app::Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.has("hrm")));
    let list = RwSignal::new(None::<Vec<Device>>);
    let clinics = RwSignal::new(Vec::<Clinic>::new());
    let doctors = RwSignal::new(Vec::<Practitioner>::new());
    let error = RwSignal::new(None::<String>);
    let adding = RwSignal::new(None::<&'static str>);
    let code = RwSignal::new(None::<WithCode>);
    let setting = RwSignal::new(None::<Device>);
    let reload = move || {
        spawn_local(async move {
            match api::get::<Data<Vec<Device>>>("/devices").await {
                Ok(d) => list.set(Some(d.data)),
                Err(e) => error.set(Some(e)),
            }
        })
    };
    reload();
    spawn_local(async move {
        if let Ok(c) = api::get::<Data<Vec<Clinic>>>("/admin/clinics").await {
            clinics.set(c.data);
        }
        if let Ok(d) = api::get::<Data<Vec<Practitioner>>>("/practitioners").await {
            doctors.set(d.data);
        }
    });
    let new_code = move |id: String| {
        spawn_local(async move {
            match api::post::<WithCode>(&format!("/devices/{id}/code"), json!({})).await {
                Ok(c) => {
                    code.set(Some(c));
                    reload();
                }
                Err(e) => error.set(Some(e)),
            }
        })
    };
    let remove = move |d: Device| {
        let ok =
            web_sys::window().and_then(|w| w.confirm_with_message(&format!("Remove {}? It stops showing ClinicFlow at once.", d.name)).ok()).unwrap_or(false);
        if ok {
            spawn_local(async move {
                match api::post::<Value>(&format!("/devices/{}/remove", d.id), json!({})).await {
                    Ok(_) => reload(),
                    Err(e) => error.set(Some(e)),
                }
            })
        }
    };
    view! {
        <ErrorNote error=error/>
        <div class="panel">
            <div class="section spread">
                <span class="section-title">"TVs and kiosks"</span>
                <div class="toolbar">
                    {hrm.then(|| view! { <button class="btn" on:click=move |_| adding.set(Some("attendance"))><Icon name="plus"/>"Add attendance screen"</button> })}
                    <button class="btn" on:click=move |_| adding.set(Some("kiosk"))><Icon name="plus"/>"Add kiosk"</button>
                    <button class="btn primary" on:click=move |_| adding.set(Some("tv"))><Icon name="plus"/>"Add TV"</button>
                </div>
            </div>
            <p class="section muted small">
                "A TV shows each doctor's tokens in the waiting room (no patient names). A kiosk lets patients with a booking check themselves in with their phone; in its settings you can also let it give tokens without a booking."
                {hrm.then_some(" An attendance screen stays at the desk: staff without a phone check in there with a PIN.")}
            </p>
            {move || match list.get() {
                None => loading(),
                Some(ds) if ds.is_empty() => view! { <Empty title="No TVs or kiosks yet" hint="Add a TV for the waiting room."/> }.into_any(),
                Some(ds) => view! {
                    <div class="list">
                        {ds.into_iter().map(|d| {
                            let (id, d2, d3) = (d.id.clone(), d.clone(), d.clone());
                            let (tone, state) = match (d.status.as_str(), d.last_seen_at) {
                                ("pending", _) => ("warn", "Waiting for its code".to_owned()),
                                (_, Some(at)) => ("ok", format!("Paired, seen {}", ago_text(at))),
                                _ => ("ok", "Paired".to_owned()),
                            };
                            view! {
                                <div class="li">
                                    <span class="grow">
                                        <strong>{d.name.clone()}</strong>
                                        <div class="sub">{format!("{}, {}", kind_name(&d.kind), d.clinic_name)}</div>
                                    </span>
                                    <Badge tone=tone>{state}</Badge>
                                    {(d.kind != "attendance").then(|| view! { <button class="btn small" on:click=move |_| setting.set(Some(d3.clone()))>"Settings"</button> })}
                                    <button class="btn small" on:click=move |_| new_code(id.clone())>"New code"</button>
                                    <button class="btn small danger" on:click=move |_| remove(d2.clone())>"Remove"</button>
                                </div>
                            }
                        }).collect_view()}
                    </div>
                }.into_any(),
            }}
        </div>
        {move || adding.get().map(|kind| view! {
            <AddDevice kind=kind clinics=clinics.get() doctors=doctors.get()
                on_close=Callback::new(move |_| adding.set(None))
                on_added=Callback::new(move |c: WithCode| { adding.set(None); code.set(Some(c)); reload(); })/>
        })}
        {move || setting.get().map(|d| {
            let on_close = Callback::new(move |saved: bool| { setting.set(None); if saved { reload(); } });
            let doctors = doctors.get_untracked();
            if d.kind == "tv" { view! { <TvSheet d=d doctors=doctors on_close=on_close/> }.into_any() } else { view! { <KioskSheet d=d doctors=doctors on_close=on_close/> }.into_any() }
        })}
        {move || code.get().map(|c| view! { <CodeSheet c=c on_close=Callback::new(move |_| code.set(None))/> })}
    }
}

#[component]
fn AddDevice(kind: &'static str, clinics: Vec<Clinic>, doctors: Vec<Practitioner>, on_close: Callback<()>, on_added: Callback<WithCode>) -> impl IntoView {
    let first = clinics.first().map(|c| c.id.clone()).unwrap_or_default();
    let form = RwSignal::new(
        json!({"clinic_id": first, "name": match kind { "tv" => "Waiting room TV", "attendance" => "Attendance at the desk", _ => "Front desk kiosk" }}),
    );
    let picked = RwSignal::new(Vec::<String>::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let doctors = StoredValue::new(doctors);
    let add = move |_| {
        busy.set(true);
        let body = json!({"clinic_id": get_str(form, "clinic_id"), "type": kind, "name": get_str(form, "name"), "doctors": picked.get_untracked()});
        spawn_local(async move {
            match api::post::<WithCode>("/devices", body).await {
                Ok(c) => on_added.run(c),
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };
    view! {
        <Sheet title=match kind { "tv" => "Add TV", "attendance" => "Add attendance screen", _ => "Add kiosk" } on_close=on_close>
            <div class="sheet-body">
                <ErrorNote error=error/>
                {text("Name", form, "name")}
                {select("Clinic", form, "clinic_id", clinics.into_iter().map(|c| (c.id, c.name)).collect())}
                {(kind == "tv").then(|| view! {
                    <DoctorTicks title="Doctors on this TV" doctors=doctors.get_value() clinic=Signal::derive(move || get_str(form, "clinic_id")) picked=picked/>
                })}
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(())>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=add>"Add and get code"</button>
            </div>
        </Sheet>
    }
}

/// None ticked means everyone.
#[component]
fn DoctorTicks(title: &'static str, doctors: Vec<Practitioner>, clinic: Signal<String>, picked: RwSignal<Vec<String>>) -> impl IntoView {
    view! {
        <fieldset class="field">
            <legend class="label">{title}</legend>
            <span class="hint">"None ticked: every doctor at the clinic."</span>
            {move || {
                let clinic = clinic.get();
                doctors.clone().into_iter().filter(|d| d.clinic_id.is_empty() || d.clinic_id == clinic).map(|d| {
                    let (id, id2) = (d.id.clone(), d.id.clone());
                    view! {
                        <label class="check">
                            <input type="checkbox" prop:checked=move || picked.with(|p| p.contains(&id))
                                on:change=move |ev| {
                                    let on = event_target_checked(&ev);
                                    picked.update(|p| { p.retain(|x| *x != id2); if on { p.push(id2.clone()); } });
                                }/>
                            {d.name}
                        </label>
                    }
                }).collect_view()
            }}
        </fieldset>
    }
}

/// A TV's settings: which doctors, and the running text.
#[component]
fn TvSheet(d: Device, doctors: Vec<Practitioner>, on_close: Callback<bool>) -> impl IntoView {
    let r = d.tv.clone().unwrap_or_default();
    let form = RwSignal::new(json!({"ticker": r.ticker.unwrap_or_default()}));
    let picked = RwSignal::new(r.doctors);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let (id, clinic) = (d.id, d.clinic_id);
    let keep = move |_| {
        let mut body = form.get_untracked();
        body["doctors"] = json!(picked.get_untracked());
        save(format!("/devices/{id}/tv"), body, busy, error, move |_| on_close.run(true));
    };
    let clinic = Signal::derive(move || clinic.clone());
    view! {
        <Sheet title=d.name on_close=Callback::new(move |()| on_close.run(false))>
            <div class="sheet-body">
                <ErrorNote error=error/>
                <div>
                    {text("Running text along the bottom", form, "ticker")}
                    <p class="muted small">"One line, e.g. the clinic's hours. Leave it empty for none. The TV shows a change within a minute."</p>
                </div>
                <DoctorTicks title="Doctors on this TV" doctors=doctors clinic=clinic picked=picked/>
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(false)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=keep>"Save"</button>
            </div>
        </Sheet>
    }
}

/// A kiosk's settings: walk-ins, registering, printing, and which doctors.
#[component]
fn KioskSheet(d: Device, doctors: Vec<Practitioner>, on_close: Callback<bool>) -> impl IntoView {
    let r = d.kiosk.clone().unwrap_or(Rules { walk_ins: false, register: false, slips: true, doctors: vec![] });
    let form = RwSignal::new(json!({"walk_ins": r.walk_ins, "register": r.register, "slips": r.slips}));
    let picked = RwSignal::new(r.doctors);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let (id, clinic) = (d.id, d.clinic_id);
    let keep = move |_| {
        let mut body = form.get_untracked();
        body["doctors"] = json!(picked.get_untracked());
        save(format!("/devices/{id}/kiosk"), body, busy, error, move |_| on_close.run(true));
    };
    let doctors = StoredValue::new(doctors);
    let clinic = Signal::derive(move || clinic.clone());
    view! {
        <Sheet title=d.name on_close=Callback::new(move |()| on_close.run(false))>
            <div class="sheet-body">
                <ErrorNote error=error/>
                <div>
                    {tick("Walk-ins: give a token without a booking", form, "walk_ins")}
                    {move || form.with(|f| f["walk_ins"] == true).then(|| tick("New patients may register", form, "register"))}
                    {tick("Offer to print the token", form, "slips")}
                </div>
                {move || form.with(|f| f["walk_ins"] == true).then(|| view! { <DoctorTicks title="Which doctors" doctors=doctors.get_value() clinic=clinic picked=picked/> })}
                <p class="muted small">"The kiosk picks this up when its page is next opened, or within a minute."</p>
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(false)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=keep>"Save"</button>
            </div>
        </Sheet>
    }
}

#[component]
fn CodeSheet(c: WithCode, on_close: Callback<()>) -> impl IntoView {
    let (kind, thing) = match c.data.kind.as_str() {
        "tv" => ("tv", "TV"),
        "attendance" => ("attendance", "PC or tablet at the desk"),
        _ => ("kiosk", "kiosk tablet"),
    };
    view! {
        <Sheet title=format!("Pair {}", c.data.name) on_close=on_close>
            <div class="sheet-body">
                <p>"On the " {thing} ", open:"</p>
                <p><strong class="mono">{screen_link(kind)}</strong></p>
                <p>"Type the clinic account and this code. It works once, for 10 minutes."</p>
                <dl class="facts">
                    <div><dt>"Clinic account"</dt><dd class="mono">{c.company.clone()}</dd></div>
                    <div><dt>"Code"</dt><dd class="pair-code mono">{c.code.clone()}</dd></div>
                </dl>
            </div>
            <div class="sheet-foot">
                <button class="btn primary" on:click=move |_| on_close.run(())>"Done"</button>
            </div>
        </Sheet>
    }
}

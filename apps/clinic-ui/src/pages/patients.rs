//! Patients (mock-up docs/mockups/patients-doctors.html): search by phone first, register with "Already
//! registered?", and the record — General, Visits, Family, Documents, Bills, Who opened — with Edit, Merge and Archive.

use super::settings::{Sheet, get_str, opts, save, select, text, text_with, tick};
use crate::api::{self, Data, q};
use crate::app::Ctx;
use crate::model::{Patient, Practitioner};
use crate::util::ago_text;
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, Icon, initials, rs};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Card {
    pub id: String,
    pub mrn: String,
    pub name: String,
    pub phone: Option<String>,
    pub age: Option<i64>,
    #[serde(default)]
    pub gender: Option<String>,
    #[serde(default)]
    pub clinics: Vec<String>,
    #[serde(default)]
    pub last_visit_at: Option<i64>,
    #[serde(default)]
    pub relation: Option<String>,
    #[serde(default)]
    pub phone_label: Option<String>,
}

impl Card {
    fn patient(&self) -> Patient {
        Patient { id: self.id.clone(), mrn: self.mrn.clone(), name: self.name.clone(), phone: self.phone.clone(), age: self.age }
    }
}

fn g(gender: &Option<String>) -> &'static str {
    match gender.as_deref() {
        Some("male") => "M",
        Some("female") => "F",
        Some("other") => "O",
        _ => "",
    }
}

/// "M, 36 y, Spouse of Ahmed K, last visit 2 days ago"
fn card_line(c: &Card) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !g(&c.gender).is_empty() {
        parts.push(g(&c.gender).into());
    }
    if let Some(a) = c.age {
        parts.push(format!("{a} y"));
    }
    if let Some(r) = &c.relation {
        parts.push(r.clone());
    } else if !c.clinics.is_empty() {
        parts.push(c.clinics.join(", "));
    }
    if let Some(v) = c.last_visit_at {
        parts.push(format!("last here {}", ago_text(v)));
    }
    parts.join(", ")
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Options {
    relationships: Vec<Opt>,
    categories: Vec<Category>,
    can_edit: bool,
    can_merge: bool,
    clinical: bool,
    is_admin: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Opt {
    key: String,
    label: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Category {
    key: String,
    label: String,
    clinical: bool,
}

fn rel_opts(o: &Options) -> Vec<(String, String)> {
    o.relationships.iter().map(|r| (r.key.clone(), r.label.clone())).collect()
}

#[component]
pub fn Patients() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let options = RwSignal::new(None::<Options>);
    spawn_local(async move {
        match api::get::<Data<Options>>("/patients/options").await {
            Ok(o) => options.set(Some(o.data)),
            Err(e) => ctx.check(&e),
        }
    });
    let nav = expect_context::<crate::app::Nav>();
    let open = RwSignal::new(nav.patient.get_untracked());
    nav.patient.set(None);
    view! {
        {move || match (open.get(), options.get()) {
            (_, None) => super::settings::loading(),
            (Some(id), Some(o)) => view! { <Record id=id options=o open=open/> }.into_any(),
            (None, Some(o)) => view! { <Finder options=o open=open/> }.into_any(),
        }}
    }
}

#[derive(Clone, Copy, PartialEq)]
enum By {
    Phone,
    Name,
}

#[component]
fn Finder(options: Options, open: RwSignal<Option<String>>) -> impl IntoView {
    let by = RwSignal::new(By::Phone);
    let term = RwSignal::new(String::new());
    let found = RwSignal::new(None::<Vec<Card>>);
    let error = RwSignal::new(None::<String>);
    // Register sheet: None closed; Some((phone, unknown)).
    let register = RwSignal::new(None::<(String, bool)>);
    let check_in = RwSignal::new(None::<Patient>);
    let may_check_in = super::today::may_check_in();
    let doctors = RwSignal::new(Vec::<Practitioner>::new());
    spawn_local(async move {
        if let Ok(d) = api::get::<Data<Vec<Practitioner>>>("/practitioners").await {
            doctors.set(d.data);
        }
    });
    Effect::new(move |_| {
        let t = term.get();
        let b = by.get();
        let digits: String = t.chars().filter(|c| c.is_ascii_digit()).collect();
        let path = match b {
            By::Phone if digits.len() >= 10 => format!("/patients?phone={}", q(&t)),
            By::Phone if !t.trim().is_empty() => format!("/patients?q={}", q(&digits)),
            _ if t.trim().len() >= 2 => format!("/patients?q={}", q(&t)),
            _ => "/patients?q=".into(),
        };
        spawn_local(async move {
            match api::get::<Data<Vec<Card>>>(&path).await {
                Ok(r) if term.get_untracked() == t => found.set(Some(r.data)),
                Ok(_) => {}
                Err(e) => error.set(Some(e)),
            }
        });
    });
    let can_edit = options.can_edit;
    let heading = move || {
        let t = term.get();
        let n = found.get().map(|f| f.len()).unwrap_or(0);
        if t.trim().is_empty() {
            "Recently registered".to_owned()
        } else if by.get() == By::Phone {
            match found.get().and_then(|f| f.iter().find_map(|c| c.phone_label.clone())) {
                Some(name) => format!("{name} ({n})"),
                None => format!("Patients on this number ({n})"),
            }
        } else {
            format!("Found ({n})")
        }
    };
    view! {
        <div class="page">
            <div class="pfind">
                    <select class="input pick" aria-label="Search by" on:change=move |ev| by.set(if event_target_value(&ev) == "name" { By::Name } else { By::Phone })>
                        <option value="phone" prop:selected=move || by.get() == By::Phone>"Phone"</option>
                        <option value="name" prop:selected=move || by.get() == By::Name>"Name"</option>
                    </select>
                    <div class="seg" role="group" aria-label="Search by">
                        <button class="chip" class:on=move || by.get() == By::Phone aria-pressed=move || (by.get() == By::Phone).to_string() on:click=move |_| by.set(By::Phone)>"Phone"</button>
                        <button class="chip" class:on=move || by.get() == By::Name aria-pressed=move || (by.get() == By::Name).to_string() on:click=move |_| by.set(By::Name)>"Name or MRN"</button>
                    </div>
                    <input class="input grow" aria-label="Search patients" autocomplete="off"
                        inputmode=move || if by.get() == By::Phone { "tel" } else { "text" }
                        placeholder=move || if by.get() == By::Phone { "Mobile number" } else { "Name, MRN or old file no." }
                        prop:value=move || term.get() on:input=move |ev| term.set(event_target_value(&ev))/>
                {can_edit.then(|| view! {
                    <button class="btn" on:click=move |_| register.set(Some((String::new(), true)))>"Unknown patient"</button>
                    <button class="btn primary" on:click=move |_| register.set(Some((String::new(), false)))><Icon name="plus"/>"Register patient"</button>
                })}
            </div>
            <div class="panel" style="--cols:minmax(220px,2fr) minmax(130px,1fr) 90px minmax(130px,1fr) minmax(160px,1.5fr) minmax(100px,.8fr) 100px;--cols-m:minmax(150px,1.6fr) 56px 128px 92px 98px">
                {move || (by.get() == By::Phone && !term.get().trim().is_empty()).then(|| view! {
                    <p class="section muted small">"Everyone registered on this number is listed — families often share one phone."</p>
                })}
                <div class="section spread">
                    <span class="section-title">{heading}</span>
                    {move || (can_edit && by.get() == By::Phone && term.get().chars().filter(|c| c.is_ascii_digit()).count() >= 10).then(|| view! {
                        <button class="btn small" on:click=move |_| register.set(Some((term.get_untracked(), false)))><Icon name="plus"/>"New patient on this number"</button>
                    })}
                </div>
                <ErrorNote error=error/>
                {move || match found.get() {
                    None => super::settings::loading(),
                    Some(list) if list.is_empty() => view! { <Empty title="Nobody found" hint="Check the number, search by name, or register the patient."/> }.into_any(),
                    Some(list) => view! {
                        <div class="thead" aria-hidden="true"><span>"Patient"</span><span class="lg">"MRN"</span><span>"Age"</span><span>"Phone"</span><span class="lg">"Clinic"</span><span>"Last here"</span><span></span></div>
                        <div class="list" role="list">
                            {list.into_iter().map(|c| {
                                let id = c.id.clone();
                                let p = c.patient();
                                let age = [Some(g(&c.gender).to_owned()).filter(|x| !x.is_empty()), c.age.map(|a| format!("{a} y"))].into_iter().flatten().collect::<Vec<_>>().join(", ");
                                view! {
                                    <div class="li trow prow" role="listitem">
                                        <button class="grow plink who-cell" on:click=move |_| open.set(Some(id.clone()))>
                                            <span class="avatar" aria-hidden="true">{initials(&c.name)}</span>
                                            <span class="grow"><strong>{c.name.clone()}</strong>
                                                <div class="sub side">{card_line(&c)}</div>
                                                <div class="sub side mono">{c.mrn.clone()}</div></span>
                                        </button>
                                        <span class="x mono lg">{c.mrn.clone()}</span>
                                        <span class="x">{age}</span>
                                        <span class="x">{c.phone.clone()}</span>
                                        <span class="x lg">{c.relation.clone().unwrap_or_else(|| c.clinics.join(", "))}</span>
                                        <span class="x">{c.last_visit_at.map(|t| crate::util::cap(&ago_text(t)))}</span>
                                        {may_check_in.then(|| view! { <button class="btn small" on:click=move |_| check_in.set(Some(p.clone()))>"Check in"</button> })}
                                    </div>
                                }
                            }).collect_view()}
                        </div>
                    }.into_any(),
                }}
            </div>
            {move || register.get().map(|(phone, unknown)| view! {
                <RegisterSheet phone=phone unknown=unknown
                    on_close=Callback::new(move |r: Option<String>| { register.set(None); if let Some(id) = r { open.set(Some(id)); } })
                    on_pick=Callback::new(move |id: String| { register.set(None); open.set(Some(id)); })/>
            })}
            {move || check_in.get().map(|p| view! {
                <super::today::CheckIn doctors=doctors start=p on_done=move || check_in.set(None)/>
            })}
        </div>
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Match {
    patient: Card,
    reasons: Vec<String>,
}

fn reason(r: &str) -> &'static str {
    match r {
        "same_phone" => "same phone",
        "same_name" => "same name",
        "similar_name" => "similar name",
        "same_birth_date" => "same date of birth",
        "similar_age" => "similar age",
        _ => "",
    }
}

const GENDERS: [(&str, &str); 4] = [("", "—"), ("male", "Male"), ("female", "Female"), ("other", "Other")];
const LANGS: [(&str, &str); 5] = [("en", "English"), ("ml", "Malayalam"), ("ar", "Arabic"), ("hi", "Hindi"), ("ta", "Tamil")];

/// The registration fields (also used by Edit patient). Date of birth or age: one box, "33" or a date.
fn patient_fields(form: RwSignal<Value>, more: RwSignal<bool>) -> impl IntoView {
    view! {
        {text_with("Mobile number", form, "phone", "tel", "It's fine if family members use the same number.", Signal::derive(|| false))}
        <div class="set-two">
            {text("First name", form, "given_name")}
            {text("Last name", form, "family_name")}
        </div>
        <div class="set-two">
            {select("Gender", form, "gender", opts(&GENDERS))}
            {text_with("Date of birth or age", form, "dob_or_age", "text", "Age (33) or date (1990-04-03). An age stores an estimated date of birth.", Signal::derive(|| false))}
        </div>
        {move || if more.get() {
            view! {
                <div class="set-two">
                    {text_with("Email", form, "email", "email", "", Signal::derive(|| false))}
                    {select("Preferred language", form, "preferred_language", opts(&LANGS))}
                </div>
                {text("Address", form, "line1")}
                <div class="set-two">
                    {text("Town / city", form, "city")}
                    {text("District", form, "district")}
                </div>
                <div class="set-two">
                    {text("PIN code", form, "postal_code")}
                    {text_with("Old file no.", form, "file_no", "text", "From paper records or the old software.", Signal::derive(|| false))}
                </div>
            }.into_any()
        } else {
            view! { <button class="btn ghost small left" on:click=move |_| more.set(true)>"More details: email, address, district, preferred language, old file no."</button> }.into_any()
        }}
    }
}

/// The form as the API wants it: "33" is an age, anything else a date of birth.
fn patient_body(form: RwSignal<Value>, unknown: bool) -> Value {
    let mut f = form.get_untracked();
    let dob = get_str(form, "dob_or_age");
    let dob = dob.trim();
    if let Ok(a) = dob.parse::<i64>() {
        f["age"] = json!(a);
    } else if !dob.is_empty() {
        f["birth_date"] = json!(dob);
    }
    if f["gender"] == json!("") {
        f["gender"] = Value::Null;
    }
    f["unknown"] = json!(unknown);
    f["name"] = json!("");
    f
}

#[component]
fn RegisterSheet(phone: String, unknown: bool, on_close: Callback<Option<String>>, on_pick: Callback<String>) -> impl IntoView {
    let form = RwSignal::new(json!({"phone": phone, "gender": "", "preferred_language": "en"}));
    let more = RwSignal::new(false);
    let matches = RwSignal::new(Vec::<Match>::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    // Ask for possible matches whenever phone, name, birth or gender change.
    Effect::new(move |_| {
        let body = patient_body(form, unknown);
        let key = (get_str(form, "phone"), get_str(form, "given_name"), get_str(form, "family_name"), get_str(form, "dob_or_age"), get_str(form, "gender"));
        if unknown || (key.0.trim().len() < 10 && key.1.trim().len() < 3) {
            matches.set(vec![]);
            return;
        }
        spawn_local(async move {
            crate::util::sleep_ms(350).await;
            let now = (get_str(form, "phone"), get_str(form, "given_name"), get_str(form, "family_name"), get_str(form, "dob_or_age"), get_str(form, "gender"));
            if now != key {
                return;
            }
            if let Ok(m) = api::post::<Data<Vec<Match>>>("/patients/matches", body).await {
                matches.set(m.data);
            }
        });
    });
    let title = if unknown { "Unknown patient" } else { "Register patient" };
    view! {
        <Sheet title=title on_close=Callback::new(move |_| on_close.run(None))>
            <div class="sheet-body">
                <div>
                    <p class="muted">{if unknown { "Saved as \"Unknown Patient\". Add the name when you know it." } else { "Only what you know — every field is optional." }}</p>
                    {patient_fields(form, more)}
                </div>
                {move || (!matches.get().is_empty()).then(|| view! {
                    <div class="note warn" role="status">
                        <strong>"This person may already be registered"</strong>
                        <span class="muted small">"Pick the existing record, or register a new patient if this is a different person."</span>
                        <div class="list">
                            {matches.get().into_iter().map(|m| {
                                let id = m.patient.id.clone();
                                view! {
                                    <div class="li">
                                        <span class="grow">
                                            <strong>{m.patient.name.clone()}</strong>" "<span class="mono muted small">{m.patient.mrn.clone()}</span>
                                            <div class="tags">{m.reasons.clone().into_iter().filter(|r| !reason(r).is_empty()).map(|r| view! { <Badge tone="info">{reason(&r)}</Badge> }).collect_view()}</div>
                                        </span>
                                        <button class="btn small" on:click=move |_| on_pick.run(id.clone())>"Use this patient"</button>
                                    </div>
                                }
                            }).collect_view()}
                        </div>
                    </div>
                })}
                <ErrorNote error=error/>
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(None)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=move |_| {
                    save("/patients".into(), patient_body(form, unknown), busy, error, move |d| {
                        on_close.run(d["id"].as_str().map(String::from));
                    })
                }>{move || if matches.get().is_empty() { "Register" } else { "Register as new patient" }}</button>
            </div>
        </Sheet>
    }
}

// ---------------------------------------------------------------- the record

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Details {
    id: String,
    mrn: String,
    given_name: Option<String>,
    family_name: Option<String>,
    gender: Option<String>,
    birth_date: Option<String>,
    birth_date_estimated: i64,
    phone_e164: Option<String>,
    email: Option<String>,
    preferred_language: String,
    status: String,
    name_status: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Ident {
    system: String,
    value: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Contact {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    value: String,
    label: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct ClinicVisit {
    name: String,
    first_visit_at: Option<i64>,
    last_visit_at: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Member {
    id: String,
    label: String,
    patient_id: Option<String>,
    mrn: Option<String>,
    name: String,
    phone: Option<String>,
    shares_phone: bool,
    emergency: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Money {
    billed: i64,
    paid: i64,
    due: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Rec {
    patient: Details,
    name: String,
    age: Option<i64>,
    address: std::collections::BTreeMap<String, String>,
    identifiers: Vec<Ident>,
    contacts: Vec<Contact>,
    clinics: Vec<ClinicVisit>,
    family: Vec<Member>,
    same_phone: Vec<Card>,
    #[serde(default)]
    phone_label: Option<String>,
    duplicates: Vec<Match>,
    money: Money,
    merged_from: Option<String>,
    care: Care,
}

/// Whether this member of staff may read the medical record.
#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Care {
    open: bool,
    until: Option<i64>,
    can_open: bool,
}

impl Rec {
    fn line(&self) -> String {
        let mut p: Vec<String> = Vec::new();
        if !g(&self.patient.gender).is_empty() {
            p.push(g(&self.patient.gender).into());
        }
        if let Some(a) = self.age {
            p.push(format!("{a} y"));
        }
        if let Some(ph) = &self.patient.phone_e164 {
            p.push(ph.clone());
        }
        if !self.clinics.is_empty() {
            p.push(self.clinics.iter().map(|c| c.name.clone()).collect::<Vec<_>>().join(", "));
        }
        p.join(", ")
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    General,
    Visits,
    Family,
    Documents,
    Bills,
    Opened,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Tab::General => "Overview",
            Tab::Visits => "Visits",
            Tab::Family => "Family",
            Tab::Documents => "Documents",
            Tab::Bills => "Bills",
            Tab::Opened => "Who opened",
        }
    }
}

#[derive(Clone, PartialEq)]
enum Open {
    None,
    Edit,
    Merge(Option<String>),
    Family,
    Upload,
    Contact,
}

#[component]
fn Record(id: String, options: Options, open: RwSignal<Option<String>>) -> impl IntoView {
    let rec = RwSignal::new(None::<Rec>);
    let error = RwSignal::new(None::<String>);
    let tab = RwSignal::new(Tab::General);
    let sheet = RwSignal::new(Open::None);
    let menu = RwSignal::new(false);
    let note = RwSignal::new(None::<String>);
    let rid = id.clone();
    let check_in = RwSignal::new(None::<Patient>);
    let doctors = RwSignal::new(Vec::<Practitioner>::new());
    let may_check_in = super::today::may_check_in();
    if may_check_in {
        spawn_local(async move {
            if let Ok(d) = api::get::<Data<Vec<Practitioner>>>("/practitioners").await {
                doctors.set(d.data);
            }
        });
    }
    let first = StoredValue::new(true);
    let reload = move || {
        let id = rid.clone();
        let open = if first.get_value() { "?open=true" } else { "" };
        first.set_value(false);
        spawn_local(async move {
            match api::get::<Data<Rec>>(&format!("/patients/{id}/record{open}")).await {
                Ok(r) => rec.set(Some(r.data)),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    reload();
    let reload = Callback::new(move |_: ()| reload());
    let mut tabs = vec![Tab::General, Tab::Visits, Tab::Family, Tab::Documents, Tab::Bills];
    if options.is_admin {
        tabs.push(Tab::Opened);
    }
    let o = options.clone();
    let o2 = options.clone();
    view! {
        <div class="page">
            <ErrorNote error=error/>
            {move || rec.get().map(|r| {
                let o = o.clone();
                let pid = r.patient.id.clone();
                let archived = r.patient.status == "archived";
                let tabs = tabs.clone();
                view! {
                    <div class="panel">
                        <div class="section phead">
                            <button class="btn ghost small" on:click=move |_| open.set(None)><Icon name="back"/>"Patients"</button>
                            <span class="avatar big" aria-hidden="true">{initials(&r.name)}</span>
                            <div class="grow">
                                <h2 class="pname">{r.name.clone()}" "<span class="mono muted">{r.patient.mrn.clone()}</span>
                                    {archived.then(|| view! { " " <Badge tone="muted">"Archived"</Badge> })}
                                </h2>
                                <div class="muted">{r.line()}</div>
                            </div>
                            {(may_check_in && !archived).then(|| {
                                let p = Patient { id: r.patient.id.clone(), mrn: r.patient.mrn.clone(), name: r.name.clone(), phone: r.patient.phone_e164.clone(), age: None };
                                view! { <button class="btn primary" on:click=move |_| check_in.set(Some(p.clone()))>"Check in"</button> }
                            })}
                            {o.can_edit.then(|| view! { <button class="btn" on:click=move |_| sheet.set(Open::Edit)>"Edit"</button> })}
                            {(o.can_edit || o.can_merge).then(|| view! {
                                <div class="more">
                                    <button class="btn" aria-expanded=move || menu.get().to_string() on:click=move |_| menu.update(|m| *m = !*m)>"More ▾"</button>
                                    <Show when=move || menu.get()>
                                        <div class="menu" role="menu">
                                            {o.can_merge.then(|| view! { <button role="menuitem" on:click=move |_| { menu.set(false); sheet.set(Open::Merge(None)); }>"Merge a duplicate"</button> })}
                                            {o.can_edit.then(|| {
                                                let pid = pid.clone();
                                                view! { <button role="menuitem" on:click=move |_| {
                                                    menu.set(false);
                                                    let pid = pid.clone();
                                                    let busy = RwSignal::new(false);
                                                    save(format!("/patients/{pid}/archive"), json!({"archived": !archived}), busy, error, move |_| {
                                                        note.set(Some(if archived { "Reactivated".into() } else { "Archived — hidden from search".into() }));
                                                        reload.run(());
                                                    });
                                                }>{if archived { "Reactivate" } else { "Archive" }}</button> }
                                            })}
                                        </div>
                                    </Show>
                                </div>
                            })}
                        </div>
                        {r.merged_from.clone().map(|m| view! { <p class="section note">{format!("{m} was merged into {} — showing that record.", r.patient.mrn)}</p> })}
                        {move || note.get().map(|n| view! { <p class="section note ok" role="status">{n}</p> })}
                        {(!r.care.open && o.clinical).then(|| view! { <ClosedRecord id=r.patient.id.clone() can_open=r.care.can_open reload=reload/> })}
                        {r.care.until.map(|t| view! { <p class="section note warn">{format!("Another clinic's record, open for you until {}. Everything you open is noted.", crate::util::clock(t))}</p> })}
                        <dl class="strip">
                            <div><dt>"First here"</dt><dd>{r.clinics.iter().filter_map(|c| c.first_visit_at).min().map(|t| crate::util::cap(&ago_text(t))).unwrap_or_else(|| "Not yet".into())}</dd></div>
                            <div><dt>"Last here"</dt><dd>{r.clinics.iter().filter_map(|c| c.last_visit_at).max().map(|t| crate::util::cap(&ago_text(t))).unwrap_or_else(|| "Not yet".into())}</dd></div>
                            <div><dt>"Billed"</dt><dd class="num">{rs(r.money.billed)}</dd></div>
                            <div><dt>"Due"</dt><dd class="num" class:bad={r.money.due > 0}>{rs(r.money.due)}</dd></div>
                        </dl>
                    </div>
                    <div class="tabs" role="tablist">
                        {tabs.into_iter().map(|t| view! {
                            <button role="tab" class="tab" class:on=move || tab.get() == t aria-selected=move || (tab.get() == t).to_string() on:click=move |_| tab.set(t)>{t.label()}</button>
                        }).collect_view()}
                    </div>
                }
            })}
            {move || {
                let o = o2.clone();
                rec.get().map(|r| match tab.get() {
                    Tab::General => view! { <General r=r o=o sheet=sheet reload=reload error=error tab=tab/> }.into_any(),
                    Tab::Visits => view! { <div class="rec-grid"><div><Visits id=r.patient.id.clone()/></div><div><SeenAt clinics=r.clinics.clone()/></div></div> }.into_any(),
                    Tab::Family => view! { <Family r=r o=o sheet=sheet reload=reload error=error open=open/> }.into_any(),
                    Tab::Documents => view! { <Documents id=r.patient.id.clone() o=o sheet=sheet/> }.into_any(),
                    Tab::Bills => view! { <Bills id=r.patient.id.clone()/> }.into_any(),
                    Tab::Opened => view! { <Opened id=r.patient.id.clone()/> }.into_any(),
                })
            }}
            {move || {
                let Some(r) = rec.get() else { return ().into_any() };
                let close = Callback::new(move |changed: bool| {
                    sheet.set(Open::None);
                    if changed {
                        reload.run(());
                    }
                });
                match sheet.get() {
                    Open::None | Open::Upload => ().into_any(),
                    Open::Edit => view! { <EditSheet r=r on_close=close/> }.into_any(),
                    Open::Merge(other) => view! { <MergeSheet r=r other=other on_close=Callback::new(move |kept: Option<String>| {
                        sheet.set(Open::None);
                        if let Some(k) = kept { note.set(Some("Merged — everything is on this record now".into())); open.set(Some(k)); }
                        reload.run(());
                    })/> }.into_any(),
                    Open::Family => view! { <FamilySheet r=r rels=rel_opts(&options) on_close=close/> }.into_any(),
                    Open::Contact => view! { <ContactSheet id=r.patient.id.clone() on_close=close/> }.into_any(),
                }
            }}
            {move || check_in.get().map(|p| view! {
                <super::today::CheckIn doctors=doctors start=p on_done=move || { check_in.set(None); reload.run(()); }/>
            })}
        </div>
    }
}

fn system_label(s: &str) -> &str {
    match s {
        "mrn" => "Earlier MRN",
        "local_legacy" => "Old file no.",
        "abha_number" => "ABHA number",
        "abha_address" => "ABHA address",
        "aadhaar_last4" => "Aadhaar (last 4)",
        other => other,
    }
}

#[component]
fn General(r: Rec, o: Options, sheet: RwSignal<Open>, reload: Callback<()>, error: RwSignal<Option<String>>, tab: RwSignal<Tab>) -> impl IntoView {
    let pid = r.patient.id.clone();
    let pid_abha = pid.clone();
    let abdm = expect_context::<Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.has("abdm")));
    let address = ["line1", "city", "district", "postal_code"].iter().filter_map(|k| r.address.get(*k).cloned()).collect::<Vec<_>>().join(", ");
    let birth = r.patient.birth_date.clone().map(|b| if r.patient.birth_date_estimated == 1 { format!("{b} (estimated)") } else { b });
    let lang = LANGS.iter().find(|(k, _)| *k == r.patient.preferred_language).map(|(_, l)| *l).unwrap_or("English");
    let facts: Vec<(&str, String)> = vec![
        ("Gender", GENDERS.iter().find(|(k, _)| Some(*k) == r.patient.gender.as_deref()).map(|(_, l)| (*l).to_owned()).unwrap_or_default()),
        ("Date of birth", birth.unwrap_or_default()),
        ("Phone", r.patient.phone_e164.clone().unwrap_or_default()),
        ("Email", r.patient.email.clone().unwrap_or_default()),
        ("Address", address),
        ("Language", lang.into()),
    ];
    let dups = r.duplicates.clone();
    view! {
        <div class="rec-grid"><div>
        {(!dups.is_empty()).then(|| view! {
            <div class="panel">
                <div class="section"><span class="section-title">"Possible duplicate"</span></div>
                <div class="list">
                    {dups.into_iter().map(|m| {
                        let other = m.patient.id.clone();
                        let other2 = other.clone();
                        let pid = pid.clone();
                        view! {
                            <div class="li">
                                <span class="grow"><strong>{m.patient.name.clone()}</strong>" "<span class="mono muted small">{m.patient.mrn.clone()}</span>
                                    <div class="tags">{m.reasons.clone().into_iter().filter(|r| !reason(r).is_empty()).map(|r| view! { <Badge tone="info">{reason(&r)}</Badge> }).collect_view()}</div>
                                </span>
                                {o.can_merge.then(|| view! { <button class="btn small" on:click=move |_| sheet.set(Open::Merge(Some(other.clone())))>"Compare / Merge"</button> })}
                                {o.can_edit.then(|| view! { <button class="btn small ghost" on:click=move |_| {
                                    let busy = RwSignal::new(false);
                                    save(format!("/patients/{pid}/not-duplicate"), json!({"other_id": other2}), busy, error, move |_| reload.run(()));
                                }>"Not the same"</button> })}
                            </div>
                        }
                    }).collect_view()}
                </div>
            </div>
        })}
        <Visits id=r.patient.id.clone() all=tab/>
        <RecentBills id=r.patient.id.clone() all=tab/>
        </div><div>
        <div class="panel">
            <div class="section"><span class="section-title">"Details"</span></div>
            <dl class="facts section">
                {facts.into_iter().filter(|(k, v)| !v.is_empty() || *k == "Phone").map(|(k, v)| view! { <div><dt>{k}</dt><dd>{if v.is_empty() { "Not given".to_owned() } else { v }}</dd></div> }).collect_view()}
            </dl>
        </div>
        <div class="panel">
            <div class="section spread">
                <span class="section-title">"Other numbers and contacts"</span>
                {o.can_edit.then(|| view! { <button class="btn small" on:click=move |_| sheet.set(Open::Contact)><Icon name="plus"/>"Add"</button> })}
            </div>
            {if r.contacts.is_empty() && !r.identifiers.iter().any(|i| i.system != "not_duplicate_of" && !(abdm && i.system.starts_with("abha"))) {
                view! { <p class="section muted">"None yet."</p> }.into_any()
            } else {
                let pid = r.patient.id.clone();
                view! {
                    <div class="list">
                        {r.contacts.iter().map(|c| {
                            let (pid, cid) = (pid.clone(), c.id.clone());
                            view! {
                                <div class="li">
                                    <span class="grow">{c.value.clone()}<div class="sub">{format!("{}{}", if c.kind == "email" { "Email" } else { "Phone" }, c.label.clone().map(|l| format!(", {l}")).unwrap_or_default())}</div></span>
                                    {o.can_edit.then(|| view! { <button class="btn small ghost" on:click=move |_| {
                                        let busy = RwSignal::new(false);
                                        save(format!("/patients/{pid}/contacts/{cid}/remove"), json!({}), busy, error, move |_| reload.run(()));
                                    }>"Remove"</button> })}
                                </div>
                            }
                        }).collect_view()}
                        {r.identifiers.iter().filter(|i| i.system != "not_duplicate_of" && !(abdm && i.system.starts_with("abha"))).map(|i| view! {
                            <div class="li"><span class="grow mono">{i.value.clone()}<div class="sub">{system_label(&i.system).to_owned()}</div></span></div>
                        }).collect_view()}
                    </div>
                }.into_any()
            }}
        </div>
        <Consents id=r.patient.id.clone() can_edit=o.can_edit/>
        {abdm.then(|| view! { <super::abdm::AbhaCard patient_id=pid_abha.clone() can_edit=o.can_edit reload=reload/> })}
        </div></div>
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Visit {
    id: String,
    encounter_no: String,
    visit_date: String,
    status: String,
    clinic: Option<String>,
    doctor: Option<String>,
}

/// Clinics the patient has been to, beside their visits.
#[component]
fn SeenAt(clinics: Vec<ClinicVisit>) -> impl IntoView {
    view! {
        <div class="panel">
            <div class="section"><span class="section-title">"Clinics"</span></div>
            {if clinics.is_empty() {
                view! { <p class="section muted">"Not seen at a clinic yet."</p> }.into_any()
            } else {
                view! { <div class="list">{clinics.into_iter().map(|c| view! {
                    <div class="li"><span class="grow"><strong>{c.name}</strong>
                        <div class="sub">{format!("First visit {}, last {}", c.first_visit_at.map(ago_text).unwrap_or("—".into()), c.last_visit_at.map(ago_text).unwrap_or("—".into()))}</div></span></div>
                }).collect_view()}</div> }.into_any()
            }}
        </div>
    }
}

/// Visits, newest first. `all`: only the latest few, with a button to the Visits tab.
#[component]
fn Visits(id: String, #[prop(optional)] all: Option<RwSignal<Tab>>) -> impl IntoView {
    let list = RwSignal::new(None::<Vec<Visit>>);
    let error = RwSignal::new(None::<String>);
    spawn_local(async move {
        match api::get::<Data<Vec<Visit>>>(&format!("/patients/{id}/visits")).await {
            Ok(v) => list.set(Some(v.data)),
            Err(e) => error.set(Some(e)),
        }
    });
    let few = if all.is_some() { 5 } else { usize::MAX };
    view! {
        <div class="panel" style="--cols:120px minmax(130px,1fr) minmax(130px,1.2fr) minmax(130px,1.2fr) 130px;--cols-m:110px minmax(120px,1fr) minmax(120px,1fr) 130px">
            <div class="section spread"><span class="section-title">{if all.is_some() { "Latest visits" } else { "Visits" }}</span>
                {all.map(|t| view! { <button class="btn small ghost" on:click=move |_| t.set(Tab::Visits)>"All visits"</button> })}</div>
            <ErrorNote error=error/>
            {move || match list.get() {
                None => super::settings::loading(),
                Some(v) if v.is_empty() => view! { <Empty title="No visits yet" hint="Check in the patient to start a visit."/> }.into_any(),
                Some(v) => view! {
                    <div class="thead" aria-hidden="true"><span>"Date"</span><span class="lg">"Visit no."</span><span>"Doctor"</span><span>"Clinic"</span><span>"Status"</span></div>
                    <div class="list">{v.into_iter().take(few).map(|x| {
                    let (tone, text) = super::today::status_badge(&x.status);
                    view! {
                        <div class="li trow" data-id=x.id>
                            <span class="grow"><strong>{super::bookings::day_text(&x.visit_date)}</strong>
                                <div class="sub side">{x.doctor.clone()}</div>
                                <div class="sub side">{x.clinic.clone()}</div></span>
                            <span class="x mono lg">{x.encounter_no}</span>
                            <span class="x">{x.doctor}</span>
                            <span class="x">{x.clinic}</span>
                            <Badge tone=tone>{text}</Badge>
                        </div>
                    }
                }).collect_view()}</div> }.into_any(),
            }}
        </div>
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Bill {
    id: String,
    invoice_no: Option<String>,
    visit_date: String,
    status: String,
    total: i64,
    balance: i64,
    clinic: Option<String>,
}

const BILL_COLS: &str = "--cols:minmax(170px,1.3fr) 120px minmax(130px,1.2fr) 120px 150px;--cols-m:minmax(150px,1.2fr) 110px 120px 140px";

fn bill_rows(list: Vec<Bill>) -> impl IntoView {
    view! {
        <div class="thead" aria-hidden="true"><span>"Bill no."</span><span>"Date"</span><span class="lg">"Clinic"</span><span class="end">"Total"</span><span>"Status"</span></div>
        <div class="list">{list.into_iter().map(|b| {
            let day = super::bookings::day_text(&b.visit_date);
            view! {
                <div class="li trow" data-id=b.id>
                    <span class="grow"><strong class="mono">{b.invoice_no.unwrap_or_else(|| "—".into())}</strong>
                        <div class="sub side">{day.clone()}</div></span>
                    <span class="x">{day}</span>
                    <span class="x lg">{b.clinic}</span>
                    <span class="pair"><b class="num end">{rs(b.total)}</b>
                    {if b.balance > 0 { view! { <Badge tone="warn">{format!("Due {}", rs(b.balance))}</Badge> }.into_any() }
                     else if b.status == "void" { view! { <Badge tone="muted">"Void"</Badge> }.into_any() }
                     else { view! { <Badge tone="ok">"Paid"</Badge> }.into_any() }}</span>
                </div>
            }
        }).collect_view()}</div>
    }
}

/// The latest few bills, on the overview.
#[component]
fn RecentBills(id: String, all: RwSignal<Tab>) -> impl IntoView {
    let list = RwSignal::new(None::<Vec<Bill>>);
    let error = RwSignal::new(None::<String>);
    spawn_local(async move {
        match api::get::<Data<Vec<Bill>>>(&format!("/patients/{id}/bills")).await {
            Ok(v) => list.set(Some(v.data)),
            Err(e) => error.set(Some(e)),
        }
    });
    view! {
        <div class="panel" style=BILL_COLS>
            <div class="section spread"><span class="section-title">"Latest bills"</span>
                <button class="btn small ghost" on:click=move |_| all.set(Tab::Bills)>"All bills"</button></div>
            <ErrorNote error=error/>
            {move || match list.get() {
                None => super::settings::loading(),
                Some(v) if v.is_empty() => view! { <p class="section muted">"No bills yet."</p> }.into_any(),
                Some(v) => bill_rows(v.into_iter().take(5).collect()).into_any(),
            }}
        </div>
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct StatementBill {
    invoice_no: Option<String>,
    visit_date: String,
    total: i64,
    paid: i64,
    given_back: i64,
    balance: i64,
    account: Option<String>,
    items: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct StatementMoney {
    at: i64,
    no: String,
    method: String,
    amount: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Statement {
    head: super::consult::Letterhead,
    from: String,
    to: String,
    name: String,
    mrn: String,
    bills: Vec<StatementBill>,
    money: Vec<StatementMoney>,
    billed: i64,
    paid: i64,
    given_back: i64,
    due: i64,
}

/// On paper only: bills and payments of a period.
#[component]
fn PrintedStatement(s: Statement) -> impl IntoView {
    let day = super::reports::long_day;
    let no_bills = s.bills.is_empty();
    view! {
        <article class="rx-print rx-statement" aria-hidden="true">
            {super::consult::print_head(s.head)}
            <h2>"Statement of account"</h2>
            <div class="rx-patient"><span><b>{s.name}</b>" "{s.mrn}</span><span>{format!("{} to {}", day(&s.from), day(&s.to))}</span></div>
            <table>
                <thead><tr><th>"Date"</th><th>"Bill"</th><th>"For"</th><th class="num">"Total"</th><th class="num">"Paid"</th><th class="num">"Given back"</th><th class="num">"Due"</th></tr></thead>
                <tbody>
                    {s.bills.into_iter().map(|b| {
                        let more = b.items.len().saturating_sub(4);
                        let what = b.items.into_iter().take(4).collect::<Vec<_>>().join(", ");
                        view! {
                            <tr><td>{day(&b.visit_date)}</td><td>{b.invoice_no}</td><td>{what}{(more > 0).then(|| format!(" and {more} more"))}{b.account.as_ref().map(|a| view! { <div>{format!("Billed to {a}")}</div> })}</td>
                                <td class="num">{rs(b.total)}</td><td class="num">{rs(b.paid)}</td><td class="num">{(b.given_back > 0).then(|| rs(b.given_back))}</td>
                                <td class="num">{if b.account.is_some() { "—".to_owned() } else { rs(b.balance) }}</td></tr>
                        }
                    }).collect_view()}
                    {no_bills.then(|| view! { <tr><td colspan="7">"No bills in this period."</td></tr> })}
                    <tr class="rx-total"><td colspan="3">"Total"</td><td class="num">{rs(s.billed)}</td><td class="num">{rs(s.paid)}</td><td class="num">{rs(s.given_back)}</td><td class="num">{rs(s.due)}</td></tr>
                </tbody>
            </table>
            {(!s.money.is_empty()).then(|| view! {
                <table>
                    <thead><tr><th>"Date"</th><th>"Receipt"</th><th>"How"</th><th class="num">"Amount"</th></tr></thead>
                    <tbody>{s.money.into_iter().map(|m| view! {
                        <tr><td>{day(&super::bills::day_of(m.at))}</td><td>{m.no}</td>
                            <td>{format!("{}{}", super::bills::method_label(&m.method), if m.amount < 0 { ", given back" } else { "" })}</td><td class="num">{rs(m.amount)}</td></tr>
                    }).collect_view()}</tbody>
                </table>
            })}
        </article>
    }
}

#[component]
fn Bills(id: String) -> impl IntoView {
    let pid = StoredValue::new(id.clone());
    let to = RwSignal::new(super::bills::today());
    let from = RwSignal::new(clinicflow_domain::booking::add_days(&to.get_untracked(), -90).unwrap_or_default());
    let paper = RwSignal::new(None::<Statement>);
    let busy = RwSignal::new(false);
    let list = RwSignal::new(None::<Vec<Bill>>);
    let error = RwSignal::new(None::<String>);
    spawn_local(async move {
        match api::get::<Data<Vec<Bill>>>(&format!("/patients/{id}/bills")).await {
            Ok(v) => list.set(Some(v.data)),
            Err(e) => error.set(Some(e)),
        }
    });
    let print = move |_| {
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let path = format!("/patients/{}/statement?from={}&to={}", pid.get_value(), q(&from.get_untracked()), q(&to.get_untracked()));
            match api::get::<Data<Statement>>(&path).await {
                Ok(s) => {
                    paper.set(Some(s.data));
                    // After the page has drawn.
                    set_timeout(
                        || {
                            let _ = window().print();
                        },
                        std::time::Duration::from_millis(300),
                    );
                }
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };
    view! {
        <div class="panel" style=BILL_COLS>
            <div class="section bill-filters">
                <label class="inline-field">"From"<input class="input" type="date" prop:value=move || from.get() on:change=move |ev| from.set(event_target_value(&ev))/></label>
                <label class="inline-field">"To"<input class="input" type="date" prop:value=move || to.get() on:change=move |ev| to.set(event_target_value(&ev))/></label>
                <button class="btn" disabled=move || busy.get() on:click=print>"Print statement"</button>
            </div>
            <ErrorNote error=error/>
            {move || paper.get().map(|s| view! { <PrintedStatement s=s/> })}
            {move || match list.get() {
                None => super::settings::loading(),
                Some(v) if v.is_empty() => view! { <Empty title="No bills yet"/> }.into_any(),
                Some(v) => bill_rows(v).into_any(),
            }}
        </div>
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Access {
    action: String,
    detail: Option<String>,
    at: i64,
    user_name: Option<String>,
}

#[component]
fn Opened(id: String) -> impl IntoView {
    let list = RwSignal::new(None::<Vec<Access>>);
    let error = RwSignal::new(None::<String>);
    spawn_local(async move {
        match api::get::<Data<Vec<Access>>>(&format!("/patients/{id}/access")).await {
            Ok(v) => list.set(Some(v.data)),
            Err(e) => error.set(Some(e)),
        }
    });
    view! {
        <div class="panel">
            <p class="section muted">"Everyone who opened or changed this record, newest first."</p>
            <ErrorNote error=error/>
            {move || match list.get() {
                None => super::settings::loading(),
                Some(v) => view! { <div style="--cols:minmax(180px,1fr) minmax(220px,2.4fr) 140px">
                    <div class="thead" aria-hidden="true"><span>"Who"</span><span>"What they did"</span><span class="end">"When"</span></div>
                    <div class="list">{v.into_iter().map(|a| {
                    let what = match a.action.as_str() { "open" => "Opened the record".to_owned(), _ => a.detail.unwrap_or(a.action) };
                    view! {
                    <div class="li trow">
                        <span class="grow"><strong>{a.user_name.unwrap_or_else(|| "ClinicFlow".into())}</strong><div class="sub side">{what.clone()}</div></span>
                        <span class="x">{what}</span>
                        <span class="sub end">{ago_text(a.at)}</span>
                    </div>
                }}).collect_view()}</div></div> }.into_any(),
            }}
        </div>
    }
}

// ---------------------------------------------------------------- consents, and another clinic's record

/// The patient was seen only at other clinics: doctors and nurses open the record with a reason.
#[component]
fn ClosedRecord(id: String, can_open: bool, reload: Callback<()>) -> impl IntoView {
    let id = StoredValue::new(id);
    let why = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let go = move |_| save(format!("/patients/{}/open", id.get_value()), json!({"reason": why.get_untracked()}), busy, error, move |_: Value| reload.run(()));
    view! {
        <div class="section">
            <p class="note warn">"This patient has not been seen at your clinic, so the medical record is closed."</p>
            {can_open.then(|| view! {
                <label class="field"><span>"Why do you need it?"</span>
                    <input class="input" placeholder="E.g. brought in unconscious, need allergies" prop:value=move || why.get() on:input=move |ev| why.set(event_target_value(&ev))/>
                </label>
                <ErrorNote error=error/>
                <div class="row-end">
                    <span class="muted small">"The administrators are told."</span>
                    <button class="btn primary" disabled=move || busy.get() || why.get().trim().chars().count() < 10 on:click=go>"Open for 60 minutes"</button>
                </div>
            })}
        </div>
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Consent {
    kind: String,
    label: String,
    granted: bool,
    decided_at: Option<i64>,
    by: Option<String>,
}

#[component]
fn Consents(id: String, can_edit: bool) -> impl IntoView {
    let id = StoredValue::new(id);
    let list = RwSignal::new(None::<Vec<Consent>>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    super::stock::get(format!("/patients/{}/consents", id.get_value()), list, error);
    let decide = move |kind: String, granted: bool| {
        save(format!("/patients/{}/consents", id.get_value()), json!({"kind": kind, "granted": granted}), busy, error, move |v: Value| {
            list.set(serde_json::from_value(v).ok());
        });
    };
    view! {
        <div class="panel">
            <div class="section"><span class="section-title">"What the patient agreed to"</span></div>
            <ErrorNote error=error/>
            <div class="list">
                {move || list.get().unwrap_or_default().into_iter().map(|c| {
                    let when = match (c.decided_at, c.granted) {
                        (None, true) => "Yes, until the patient says no".to_owned(),
                        (None, false) => "Not asked yet".to_owned(),
                        (Some(t), g) => format!("{} {}{}", if g { "Agreed" } else { "Said no" }, ago_text(t), c.by.map(|b| format!(", noted by {b}")).unwrap_or_default()),
                    };
                    let (kind, granted) = (c.kind.clone(), c.granted);
                    view! {
                        <div class="li">
                            <span class="grow">{c.label}<div class="sub">{when}</div></span>
                            <Badge tone=if granted { "ok" } else { "plain" }>{if granted { "Yes" } else { "No" }}</Badge>
                            {can_edit.then(|| view! { <button class="btn small" disabled=move || busy.get() on:click=move |_| decide(kind.clone(), !granted)>{if granted { "Patient says no" } else { "Patient agrees" }}</button> })}
                        </div>
                    }
                }).collect_view()}
            </div>
        </div>
    }
}

// ---------------------------------------------------------------- family

#[component]
fn Family(r: Rec, o: Options, sheet: RwSignal<Open>, reload: Callback<()>, error: RwSignal<Option<String>>, open: RwSignal<Option<String>>) -> impl IntoView {
    let pid = r.patient.id.clone();
    let same = r.same_phone.clone();
    let shared = !same.is_empty() || r.family.iter().any(|m| m.shares_phone);
    let label = r.phone_label.clone();
    let naming = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let who = StoredValue::new(pid.clone());
    view! {
        <div class="panel">
            <div class="section spread">
                <span class="section-title">"Family"</span>
                {o.can_edit.then(|| view! { <button class="btn small" on:click=move |_| sheet.set(Open::Family)><Icon name="plus"/>"Add family member"</button> })}
            </div>
            {if r.family.is_empty() {
                view! { <Empty title="No family linked" hint="Link a spouse, child or parent — they can share one phone."/> }.into_any()
            } else {
                view! { <div class="list">{r.family.into_iter().map(|m| {
                    let (pid, mid) = (pid.clone(), m.id.clone());
                    let other = m.patient_id.clone();
                    let sub = match (&m.mrn, m.shares_phone) {
                        (Some(_), true) => format!("{}, Uses the same phone", m.label),
                        (Some(_), false) => format!("{}{}", m.label, m.phone.clone().map(|p| format!(", {p}")).unwrap_or_default()),
                        (None, _) => format!("{}, Not a patient{}", m.label, m.phone.clone().map(|p| format!(", {p}")).unwrap_or_default()),
                    };
                    view! {
                        <div class="li">
                            <span class="avatar" aria-hidden="true">{initials(&m.name)}</span>
                            <span class="grow">
                                {match other {
                                    Some(o) => view! { <button class="plink" on:click=move |_| open.set(Some(o.clone()))><strong>{m.name.clone()}</strong>" "<span class="mono muted small">{m.mrn.clone().unwrap_or_default()}</span></button> }.into_any(),
                                    None => view! { <strong>{m.name.clone()}</strong> }.into_any(),
                                }}
                                <div class="sub">{sub}</div>
                            </span>
                            {m.emergency.then(|| view! { <Badge tone="warn">"Emergency"</Badge> })}
                            {o.can_edit.then(|| view! { <button class="btn small ghost" on:click=move |_| {
                                let busy = RwSignal::new(false);
                                save(format!("/patients/{pid}/family/{mid}/remove"), json!({}), busy, error, move |_| reload.run(()));
                            }>"Remove"</button> })}
                        </div>
                    }
                }).collect_view()}</div> }.into_any()
            }}
            {(!same.is_empty()).then(|| view! {
                <p class="section note">{format!("Also registered on {}: {}.", r.patient.phone_e164.clone().unwrap_or_default(), same.iter().map(|c| c.name.clone()).collect::<Vec<_>>().join(", "))}</p>
            })}
            {(shared || label.is_some()).then(|| {
                let (label, now) = (label.clone(), label.clone().unwrap_or_default());
                view! {
                    <div class="section spread">
                        <span>{label.map_or_else(|| "This phone is shared. Give the family a name to find them by.".to_owned(), |l| format!("Everyone on this phone: {l}"))}</span>
                        {o.can_edit.then(|| view! { <button class="btn small" on:click=move |_| naming.set(Some(now.clone()))>{if now.is_empty() { "Name the family" } else { "Rename" }}</button> })}
                    </div>
                }
            })}
            <Show when=move || naming.with(Option::is_some)>
                <form class="section row" on:submit=move |ev| {
                    ev.prevent_default();
                    save(format!("/patients/{}/family-name", who.get_value()), json!({"name": naming.get_untracked()}), busy, error, move |_| { naming.set(None); reload.run(()); });
                }>
                    <input class="input grow" maxlength="120" aria-label="Family name" placeholder="Khan family" prop:value=move || naming.get().unwrap_or_default() on:input=move |ev| naming.set(Some(event_target_value(&ev)))/>
                    <button class="btn primary" disabled=move || busy.get()>"Save"</button>
                    <button type="button" class="btn" on:click=move |_| naming.set(None)>"Cancel"</button>
                </form>
            </Show>
        </div>
    }
}

#[component]
fn FamilySheet(r: Rec, rels: Vec<(String, String)>, on_close: Callback<bool>) -> impl IntoView {
    let someone_else = RwSignal::new(false);
    let form = RwSignal::new(json!({"relationship": "SPS", "is_emergency_contact": false}));
    let term = RwSignal::new(r.patient.phone_e164.clone().unwrap_or_default());
    let found = RwSignal::new(Vec::<Card>::new());
    let picked = RwSignal::new(None::<Card>);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let me = r.patient.id.clone();
    let taken: Vec<String> = r.family.iter().filter_map(|m| m.patient_id.clone()).collect();
    Effect::new(move |_| {
        let t = term.get();
        if t.trim().len() < 2 {
            found.set(vec![]);
            return;
        }
        let (me, taken) = (me.clone(), taken.clone());
        spawn_local(async move {
            if let Ok(d) = api::get::<Data<Vec<Card>>>(&format!("/patients?q={}", q(&t))).await
                && term.get_untracked() == t
            {
                found.set(d.data.into_iter().filter(|c| c.id != me && !taken.contains(&c.id)).collect());
            }
        });
    });
    let pid = r.patient.id.clone();
    let name = r.name.clone();
    view! {
        <Sheet title="Add family member" on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body">
                <div>
                    <p class="muted">{format!("Link someone to {name}.")}</p>
                    <div class="seg" role="group" aria-label="Who">
                        <button class="chip" class:on=move || !someone_else.get() on:click=move |_| someone_else.set(false)>"A patient"</button>
                        <button class="chip" class:on=move || someone_else.get() on:click=move |_| someone_else.set(true)>"Someone else"</button>
                    </div>
                </div>
                {move || if someone_else.get() {
                    view! { <div>{text("Their name", form, "related_name")}{text_with("Phone", form, "related_phone", "tel", "", Signal::derive(|| false))}</div> }.into_any()
                } else {
                    view! {
                        <div>
                            {move || match picked.get() {
                                Some(c) => view! {
                                    <div class="chosen"><div class="grow"><strong>{c.name.clone()}</strong><div class="muted small">{format!("{}, {}", c.mrn, card_line(&c))}</div></div>
                                        <button class="btn small" on:click=move |_| picked.set(None)>"Change"</button></div>
                                }.into_any(),
                                None => view! {
                                    <div class="field"><label for="fam-q">"Search"</label>
                                        <input id="fam-q" class="input" autocomplete="off" placeholder="Phone, name or MRN" prop:value=move || term.get() on:input=move |ev| term.set(event_target_value(&ev))/></div>
                                    <div class="list results">{move || found.get().into_iter().map(|c| {
                                        let c2 = c.clone();
                                        view! { <button class="li" on:click=move |_| picked.set(Some(c2.clone()))><strong class="grow">{c.name.clone()}</strong><span class="sub">{format!("{}, {}", c.mrn, card_line(&c))}</span></button> }
                                    }).collect_view()}</div>
                                }.into_any(),
                            }}
                        </div>
                    }.into_any()
                }}
                <div>
                    {select("Relationship", form, "relationship", rels.clone())}
                    <span class="hint">{format!("Who they are to {}.", r.name)}</span>
                    {tick("Emergency contact", form, "is_emergency_contact")}
                    <ErrorNote error=error/>
                </div>
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(false)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() || (!someone_else.get() && picked.get().is_none()) on:click=move |_| {
                    let mut body = form.get_untracked();
                    if someone_else.get_untracked() {
                        body["related_patient_id"] = Value::Null;
                    } else {
                        body["related_patient_id"] = json!(picked.get_untracked().map(|c| c.id));
                        body["related_name"] = Value::Null;
                        body["related_phone"] = Value::Null;
                    }
                    save(format!("/patients/{pid}/family"), body, busy, error, move |_| on_close.run(true));
                }>"Add"</button>
            </div>
        </Sheet>
    }
}

#[component]
fn ContactSheet(id: String, on_close: Callback<bool>) -> impl IntoView {
    let form = RwSignal::new(json!({"type": "phone"}));
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    view! {
        <Sheet title="Add a number or email" on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body">
                <div>
                    {select("Type", form, "type", opts(&[("phone", "Phone"), ("email", "Email")]))}
                    {text("Number or email", form, "value")}
                    {text_with("Label", form, "label", "text", "e.g. Work, Son's phone", Signal::derive(|| false))}
                    <ErrorNote error=error/>
                </div>
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(false)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=move |_| save(format!("/patients/{id}/contacts"), form.get_untracked(), busy, error, move |_| on_close.run(true))>"Add"</button>
            </div>
        </Sheet>
    }
}

#[component]
fn EditSheet(r: Rec, on_close: Callback<bool>) -> impl IntoView {
    let p = &r.patient;
    let dob = match (&p.birth_date, p.birth_date_estimated, r.age) {
        (Some(_), 1, Some(a)) => a.to_string(),
        (Some(b), _, _) => b.clone(),
        _ => String::new(),
    };
    let form = RwSignal::new(json!({
        "phone": p.phone_e164, "given_name": p.given_name, "family_name": p.family_name, "gender": p.gender.clone().unwrap_or_default(),
        "dob_or_age": dob, "email": p.email, "preferred_language": p.preferred_language,
        "line1": r.address.get("line1"), "city": r.address.get("city"), "district": r.address.get("district"), "postal_code": r.address.get("postal_code"),
    }));
    let more = RwSignal::new(true);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let id = p.id.clone();
    let unknown = p.name_status == "unknown";
    view! {
        <Sheet title="Edit patient" on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body">
                <div>{patient_fields(form, more)}<ErrorNote error=error/></div>
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(false)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=move |_| {
                    let mut body = patient_body(form, false);
                    body["unknown"] = json!(unknown);
                    save(format!("/patients/{id}/record"), body, busy, error, move |_| on_close.run(true))
                }>"Save"</button>
            </div>
        </Sheet>
    }
}

// ---------------------------------------------------------------- documents

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Doc {
    id: String,
    category: String,
    title: String,
    document_date: Option<String>,
    created_at: i64,
    mime: String,
    classification: String,
    here: bool,
    #[serde(default)]
    show_in_portal: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Docs {
    documents: Vec<Doc>,
    hidden_clinical: bool,
}

#[component]
fn Documents(id: String, o: Options, sheet: RwSignal<Open>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let portal = o.can_edit && ctx.session.with_untracked(|s| s.as_ref().is_some_and(|s| s.has("patient_portal")));
    let list = RwSignal::new(None::<Docs>);
    let error = RwSignal::new(None::<String>);
    let pid = id.clone();
    let reload = move || {
        let id = pid.clone();
        spawn_local(async move {
            match api::get::<Data<Docs>>(&format!("/patients/{id}/documents")).await {
                Ok(v) => list.set(Some(v.data)),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    reload();
    let cats = o.categories.clone();
    let label = move |k: &str| cats.iter().find(|c| c.key == k).map(|c| c.label.clone()).unwrap_or_else(|| k.to_owned());
    let did = id.clone();
    let again = reload.clone();
    view! {
        <div class="panel">
            <div class="section spread">
                <span class="muted grow">"Files open through short-lived private links, and each opening is logged."</span>
                {o.can_edit.then(|| view! { <button class="btn small" on:click=move |_| sheet.set(Open::Upload)><Icon name="plus"/>"Upload document"</button> })}
            </div>
            <ErrorNote error=error/>
            {move || match list.get() {
                None => super::settings::loading(),
                Some(d) => {
                    let hidden = d.hidden_clinical.then(|| view! { <p class="section muted small">"Clinical documents are shown to clinical staff only."</p> });
                    if d.documents.is_empty() {
                        return view! { <Empty title="No documents" hint="Upload lab reports, scans, old records or ID proof."/> {hidden} }.into_any();
                    }
                    let label = label.clone();
                    let reload = again.clone();
                    view! {
                        <div class="list">{d.documents.into_iter().map(|x| {
                            let (pid, xid) = (did.clone(), x.id.clone());
                            let kind = if x.mime == "application/pdf" { "PDF" } else { "Image" };
                            view! {
                                <div class="li">
                                    <span class="grow"><strong>{x.title.clone()}</strong>
                                        <div class="sub">{format!("{}, {}, {kind}", label(&x.category), x.document_date.clone().unwrap_or_else(|| ago_text(x.created_at)))}</div></span>
                                    {(x.classification == "clinical").then(|| view! { <Badge tone="info">"Clinical"</Badge> })}
                                    {portal.then(|| {
                                        let (path, reload) = (format!("/patients/{pid}/documents/{xid}/portal"), reload.clone());
                                        let on = RwSignal::new(x.show_in_portal == 1);
                                        view! { <label class="check"><input type="checkbox" prop:checked=move || on.get() on:change=move |ev| {
                                            let (path, reload, want) = (path.clone(), reload.clone(), event_target_checked(&ev));
                                            on.set(want);
                                            spawn_local(async move {
                                                if let Err(e) = api::post::<Value>(&path, json!({"on": want})).await {
                                                    error.set(Some(e));
                                                    reload();
                                                }
                                            });
                                        }/>"Show in portal"</label> }
                                    })}
                                    {if x.here {
                                        view! { <button class="btn small" on:click=move |_| {
                                            let (pid, xid) = (pid.clone(), xid.clone());
                                            spawn_local(async move {
                                                match api::post::<Data<Value>>(&format!("/patients/{pid}/documents/{xid}/link"), json!({})).await {
                                                    Ok(d) => api::open(d.data["url"].as_str().unwrap_or_default()),
                                                    Err(e) => error.set(Some(e)),
                                                }
                                            });
                                        }>"Open"</button> }.into_any()
                                    } else {
                                        view! { <span class="sub">"On another computer, not copied yet"</span> }.into_any()
                                    }}
                                </div>
                            }
                        }).collect_view()}</div>
                        {hidden}
                    }.into_any()
                }
            }}
        </div>
        {move || (sheet.get() == Open::Upload).then(|| {
            let reload = reload.clone();
            view! { <UploadSheet id=id.clone() cats=o.categories.clone() clinical=o.clinical on_close=Callback::new(move |changed: bool| { sheet.set(Open::None); if changed { reload(); } })/> }
        })}
    }
}

#[component]
fn UploadSheet(id: String, cats: Vec<Category>, clinical: bool, on_close: Callback<bool>) -> impl IntoView {
    let form = RwSignal::new(json!({"category": if clinical { "lab_report" } else { "id_proof" }}));
    let file = RwSignal::new_local(None::<web_sys::File>);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let options: Vec<(String, String)> = cats.iter().filter(|c| clinical || !c.clinical).map(|c| (c.key.clone(), c.label.clone())).collect();
    let is_clinical = move || cats.iter().any(|c| c.clinical && c.key == get_str(form, "category"));
    view! {
        <Sheet title="Upload document" on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body">
                <div>
                    <label class="drop-file">
                        <input type="file" accept="application/pdf,image/*" capture="environment" on:change=move |ev| {
                            let input: web_sys::HtmlInputElement = event_target(&ev);
                            let f = input.files().and_then(|l| l.get(0));
                            if let Some(f) = &f
                                && get_str(form, "title").is_empty()
                            {
                                let n = f.name();
                                let base = n.rsplit_once('.').map(|(a, _)| a.to_owned()).unwrap_or(n);
                                form.update(|v| v["title"] = json!(base));
                            }
                            file.set(f);
                        }/>
                        <strong>{move || file.with(|f| f.as_ref().map(|f| f.name()).unwrap_or_else(|| "Choose a file or take a photo".into()))}</strong>
                        <span class="muted small">"PDF or image, up to 20 MB"</span>
                    </label>
                    {select("Type", form, "category", options)}
                    {text("Title", form, "title")}
                    {text_with("Date on document", form, "document_date", "date", "", Signal::derive(|| false))}
                    {move || is_clinical().then(|| view! { <p class="note">"Clinical document — only clinical staff can open it."</p> })}
                    <ErrorNote error=error/>
                </div>
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(false)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() || file.with(|f| f.is_none()) on:click=move |_| {
                    let Some(f) = file.get_untracked() else { return };
                    if f.size() > 20.0 * 1024.0 * 1024.0 {
                        error.set(Some("The file is larger than 20 MB".into()));
                        return;
                    }
                    let path = format!("/patients/{id}/documents?category={}&title={}&document_date={}&name={}",
                        q(&get_str(form, "category")), q(&get_str(form, "title")), q(&get_str(form, "document_date")), q(&f.name()));
                    busy.set(true);
                    error.set(None);
                    spawn_local(async move {
                        match api::upload::<Data<Value>>(&path, &f).await {
                            Ok(_) => on_close.run(true),
                            Err(e) => error.set(Some(e)),
                        }
                        busy.set(false);
                    });
                }>{move || if busy.get() { "Uploading…" } else { "Upload" }}</button>
            </div>
        </Sheet>
    }
}

// ---------------------------------------------------------------- merge

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Diff {
    field: String,
    label: String,
    keep: Option<String>,
    duplicate: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Preview {
    keep: Card,
    duplicate: Card,
    differences: Vec<Diff>,
    filled: Vec<String>,
    affected: std::collections::BTreeMap<String, i64>,
}

fn table_label(t: &str) -> &'static str {
    match t {
        "encounters" => "Visits",
        "invoices" => "Bills",
        "payments" | "refunds" => "Payments",
        "scan_orders" => "Scans",
        "tasks" => "Tasks",
        "patient_messages" => "Messages",
        "patient_identifiers" => "Numbers",
        "patient_clinics" => "Clinics",
        "patient_contacts" => "Contacts",
        "patient_documents" => "Documents",
        "patient_relationships" => "Family links",
        "prescriptions" => "Prescriptions",
        "queue_tokens" => "Tokens",
        "pharmacy_orders" | "medication_dispenses" | "sales" => "Pharmacy",
        "whatsapp_conversations" => "WhatsApp chats",
        "appointments" | "appointment_waitlist" | "booking_requests" => "Bookings",
        "observations" => "Vitals",
        "clinical_notes" => "Doctor's notes",
        "conditions" => "Diagnoses",
        "allergies" => "Allergies",
        "procedures" => "Procedures",
        "follow_ups" => "Follow-ups",
        "lab_orders" | "lab_reports" => "Lab",
        _ => "History",
    }
}

/// Show an address JSON as text.
fn shown(field: &str, v: &Option<String>) -> String {
    match v {
        None => "—".into(),
        Some(s) if field == "address" => serde_json::from_str::<std::collections::BTreeMap<String, Value>>(s)
            .map(|m| m.values().filter_map(|x| x.as_str()).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", "))
            .unwrap_or_else(|_| s.clone()),
        Some(s) => s.clone(),
    }
}

#[component]
fn MergeSheet(r: Rec, other: Option<String>, on_close: Callback<Option<String>>) -> impl IntoView {
    let me = r.patient.id.clone();
    let dup = RwSignal::new(other);
    let keep_this = RwSignal::new(true);
    let preview = RwSignal::new(None::<Preview>);
    let choose = RwSignal::new(json!({}));
    let reason = RwSignal::new(json!({"reason": ""}));
    let sure = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let term = RwSignal::new(r.patient.phone_e164.clone().unwrap_or_else(|| r.name.clone()));
    let found = RwSignal::new(Vec::<Card>::new());
    let me2 = me.clone();
    Effect::new(move |_| {
        let t = term.get();
        let me = me2.clone();
        if dup.get().is_some() || t.trim().len() < 2 {
            return;
        }
        spawn_local(async move {
            if let Ok(d) = api::get::<Data<Vec<Card>>>(&format!("/patients?q={}", q(&t))).await {
                found.set(d.data.into_iter().filter(|c| c.id != me).collect());
            }
        });
    });
    let me3 = me.clone();
    Effect::new(move |_| {
        let Some(d) = dup.get() else {
            preview.set(None);
            return;
        };
        let (keep, other) = if keep_this.get() { (me3.clone(), d) } else { (d, me3.clone()) };
        sure.set(false);
        spawn_local(async move {
            match api::get::<Data<Preview>>(&format!("/patients/{keep}/merge-preview?duplicate_id={}", q(&other))).await {
                Ok(p) => {
                    choose.set(json!({}));
                    preview.set(Some(p.data));
                }
                Err(e) => error.set(Some(e)),
            }
        });
    });
    let mrn = r.patient.mrn.clone();
    view! {
        <Sheet title="Merge duplicate records" on_close=Callback::new(move |_| on_close.run(None))>
            <div class="sheet-body">
                <div><p class="muted">"Everything moves to one record. The duplicate is kept as \"merged\" and its MRN keeps working."</p></div>
                {move || match dup.get() {
                    None => view! {
                        <div>
                            <div class="field"><label for="merge-q">"Duplicate record"</label>
                                <input id="merge-q" class="input" autocomplete="off" placeholder="Phone, name or MRN" prop:value=move || term.get() on:input=move |ev| term.set(event_target_value(&ev))/></div>
                            <div class="list results">{move || found.get().into_iter().map(|c| {
                                let id = c.id.clone();
                                view! { <button class="li" on:click=move |_| dup.set(Some(id.clone()))><strong class="grow">{c.name.clone()}</strong><span class="sub">{format!("{}, {}", c.mrn, card_line(&c))}</span></button> }
                            }).collect_view()}</div>
                        </div>
                    }.into_any(),
                    Some(_) => {
                        let mrn = mrn.clone();
                        view! {
                            <div>
                                <span class="label">"Which record do you keep?"</span>
                                <div class="seg" role="group" aria-label="Keep">
                                    <button class="chip" class:on=move || keep_this.get() on:click=move |_| keep_this.set(true)>{format!("Keep this one ({mrn})")}</button>
                                    <button class="chip" class:on=move || !keep_this.get() on:click=move |_| keep_this.set(false)>"Keep the other one"</button>
                                </div>
                                <button class="btn ghost small left" on:click=move |_| dup.set(None)>"Pick a different record"</button>
                            </div>
                            {move || preview.get().map(|p| {
                                let moves: Vec<String> = {
                                    let mut m = std::collections::BTreeMap::<&str, i64>::new();
                                    for (t, n) in &p.affected { *m.entry(table_label(t)).or_default() += n; }
                                    m.into_iter().map(|(l, n)| format!("{l} {n}")).collect()
                                };
                                let total: i64 = p.affected.values().sum();
                                view! {
                                    <div>
                                        <span class="label">"Choose what to keep"</span>
                                        {if p.differences.is_empty() {
                                            view! { <p class="muted small">"The two records don't disagree on any detail."</p> }.into_any()
                                        } else {
                                            view! {
                                                <div class="mgrid">
                                                    <span></span><span class="small muted">{format!("Keeps {}", p.keep.mrn)}</span><span class="small muted">{format!("Duplicate, {}", p.duplicate.mrn)}</span>
                                                    {p.differences.into_iter().map(|d| {
                                                        let (f1, f2) = (d.field.clone(), d.field.clone());
                                                        let (f3, f4) = (d.field.clone(), d.field.clone());
                                                        view! {
                                                            <span class="small">{d.label.clone()}</span>
                                                            <label class="check"><input type="radio" name=f1.clone() prop:checked=move || choose.with(|c| c[&f3] != json!("duplicate")) on:change=move |_| choose.update(|c| c[&f1] = json!("keep"))/>{shown(&d.field, &d.keep)}</label>
                                                            <label class="check"><input type="radio" name=f2.clone() prop:checked=move || choose.with(|c| c[&f4] == json!("duplicate")) on:change=move |_| choose.update(|c| c[&f2] = json!("duplicate"))/>{shown(&d.field, &d.duplicate)}</label>
                                                        }
                                                    }).collect_view()}
                                                </div>
                                            }.into_any()
                                        }}
                                        {(!p.filled.is_empty()).then(|| view! { <p class="muted small">{format!("Filled in from the duplicate: {}.", p.filled.join(", ").to_lowercase())}</p> })}
                                    </div>
                                    <div>
                                        <span class="label">{format!("What moves ({total})")}</span>
                                        <p class="small">{if moves.is_empty() { "Nothing else — only the record itself.".to_owned() } else { moves.join(", ") }}</p>
                                        {text("Reason", reason, "reason")}
                                    </div>
                                    {move || sure.get().then(|| view! {
                                        <p class="note warn" role="alert">{format!("{} {} will be merged into {} {}. This is recorded in the audit log.", p.duplicate.name, p.duplicate.mrn, p.keep.name, p.keep.mrn)}</p>
                                    })}
                                }
                            })}
                        }.into_any()
                    }
                }}
                <ErrorNote error=error/>
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(None)>"Cancel"</button>
                <button class="btn primary danger" disabled=move || busy.get() || preview.get().is_none() || get_str(reason, "reason").trim().is_empty() on:click=move |_| {
                    if !sure.get_untracked() {
                        sure.set(true);
                        return;
                    }
                    let Some(p) = preview.get_untracked() else { return };
                    let body = json!({"keep_id": p.keep.id, "duplicate_id": p.duplicate.id, "choose": choose.get_untracked(), "reason": get_str(reason, "reason")});
                    save("/patients/merge".into(), body, busy, error, move |d| on_close.run(d["patient"]["id"].as_str().map(String::from)));
                }>{move || if sure.get() { "Yes, merge" } else { "Merge" }}</button>
            </div>
        </Sheet>
    }
}

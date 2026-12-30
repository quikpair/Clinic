//! The lab test list, the scan list and the scan rooms (mock-up docs/mockups/lab-scan-lists.html). In Settings for
//! admins; the lab manager opens the same page from Lab and the radiologist from Scans.

use super::lab::modality_label;
use super::settings::{Sheet, get_str, load, loading, next_id, opts, save, select, text, text_with, tick};
use crate::api::{self, Data};
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, Icon, parse_rupees, rs};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

const SAMPLES: [(&str, &str); 10] = [
    ("blood", "Blood"),
    ("serum", "Serum"),
    ("plasma", "Plasma"),
    ("urine", "Urine"),
    ("stool", "Stool"),
    ("swab", "Swab"),
    ("sputum", "Sputum"),
    ("csf", "CSF"),
    ("fluid", "Fluid"),
    ("other", "Other"),
];
const KINDS: [&str; 5] = ["xray", "ultrasound", "ct", "mri", "mammography"];

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct RangeRow {
    sex: String,
    age_min_days: Option<i64>,
    age_max_days: Option<i64>,
    low: Option<i64>,
    high: Option<i64>,
    text: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Test {
    id: String,
    category: Option<String>,
    code: String,
    name: String,
    loinc: Option<String>,
    specimen_type: String,
    container: Option<String>,
    result_type: String,
    unit: Option<String>,
    decimals: i64,
    critical_low: Option<i64>,
    critical_high: Option<i64>,
    tat_hours: i64,
    is_panel: i64,
    is_orderable: i64,
    is_active: i64,
    price: Option<i64>,
    choices: Vec<String>,
    ranges: Vec<RangeRow>,
    components: Vec<String>,
    used: bool,
}

/// Thousandths as typed: 13500 is "13.5".
fn milli(v: Option<i64>) -> String {
    let Some(v) = v else { return String::new() };
    let s = format!("{}{}.{:03}", if v < 0 { "-" } else { "" }, v.abs() / 1000, v.abs() % 1000);
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

pub(crate) fn rupees(p: Option<i64>) -> String {
    match p {
        Some(p) if p % 100 == 0 => (p / 100).to_string(),
        Some(p) => format!("{}.{:02}", p / 100, p % 100),
        None => String::new(),
    }
}

fn area(label: &'static str, form: RwSignal<Value>, key: &'static str, rows: u8, hint: &'static str) -> impl IntoView {
    let id = next_id();
    view! {
        <div class="field">
            <label for=id.clone()>{label}</label>
            <textarea id=id class="input area" rows=rows prop:value=move || get_str(form, key)
                on:input=move |ev| form.update(|f| f[key] = json!(event_target_value(&ev)))></textarea>
            {(!hint.is_empty()).then(|| view! { <span class="hint">{hint}</span> })}
        </div>
    }
}

fn plain() -> Signal<bool> {
    Signal::derive(|| false)
}

/// The row's age band in the largest unit that fits it exactly: "from 18", "under 60", "years".
fn ages(min: Option<i64>, max: Option<i64>) -> (String, String, &'static str) {
    let under = max.map(|m| m + 1);
    let fits = |n: i64| [min, under].into_iter().flatten().all(|d| d % n == 0);
    let (n, unit) = if fits(365) {
        (365, "years")
    } else if fits(30) {
        (30, "months")
    } else {
        (1, "days")
    };
    let show = |d: Option<i64>| d.map(|d| (d / n).to_string()).unwrap_or_default();
    (show(min), show(under), unit)
}

// ---------------------------------------------------------------- lab tests

/// Name, details, price and state of a test or scan.
const ROW_COLS: &str = "--cols:minmax(200px,1.5fr) minmax(220px,2fr) 110px 110px";

#[component]
pub fn TestsPart() -> impl IntoView {
    let tests = RwSignal::new(None::<Vec<Test>>);
    let error = RwSignal::new(None::<String>);
    let search = RwSignal::new(String::new());
    // The open form: a test, or a new test (false) or panel (true).
    let open = RwSignal::new(None::<Result<Test, bool>>);
    let reload = move || load("/lab/tests", tests, error);
    reload();
    let close = Callback::new(move |changed: bool| {
        set_timeout(move || open.set(None), std::time::Duration::ZERO);
        if changed {
            reload();
        }
    });
    let sub = |t: &Test, all: &[Test]| {
        let mut s = vec![t.code.clone()];
        if t.is_panel == 1 {
            let n = t.components.iter().filter(|c| all.iter().any(|x| &x.id == *c)).count();
            s.push(format!("panel of {n} test{}", if n == 1 { "" } else { "s" }));
        } else {
            s.extend(t.unit.clone());
            s.extend(t.container.clone());
            if t.is_orderable == 0 {
                s.push("only inside a panel".into());
            }
        }
        s.join(", ")
    };
    view! {
        <div class="panel">
            <div class="section spread">
                <input class="input set-search" type="search" placeholder="Search by name or code" aria-label="Search tests"
                    prop:value=move || search.get() on:input=move |ev| search.set(event_target_value(&ev))/>
                <span class="row-end">
                    <button class="btn" on:click=move |_| open.set(Some(Err(true)))>"New panel"</button>
                    <button class="btn primary" on:click=move |_| open.set(Some(Err(false)))><Icon name="plus"/>"New test"</button>
                </span>
            </div>
            <ErrorNote error=error/>
            <SecondVerifier/>
            {move || match tests.get() {
                None => loading(),
                Some(all) => {
                    let find = search.get().trim().to_lowercase();
                    let shown: Vec<Test> = all.iter().filter(|t| t.name.to_lowercase().contains(&find) || t.code.to_lowercase().contains(&find)).cloned().collect();
                    if shown.is_empty() {
                        return view! { <Empty title="No test found" hint="Check the spelling, or add a new test."/> }.into_any();
                    }
                    let mut sections: Vec<String> = vec![];
                    for t in &shown {
                        let c = t.category.clone().unwrap_or_default();
                        if !sections.contains(&c) {
                            sections.push(c);
                        }
                    }
                    sections.into_iter().map(|sec| {
                        let rows = shown.iter().filter(|t| t.category.clone().unwrap_or_default() == sec).cloned().map(|t| {
                            let line = sub(&t, &all);
                            let price = if t.is_orderable == 1 { rs(t.price.unwrap_or(0)) } else { String::new() };
                            let (name, off, t2) = (t.name.clone(), t.is_active == 0, t);
                            view! {
                                <button class="li trow" on:click=move |_| open.set(Some(Ok(t2.clone())))>
                                    <span class="grow"><strong>{name}</strong><div class="sub side">{line.clone()}</div></span>
                                    <span class="x">{line}</span>
                                    <span class="pair"><b class="num end">{price}</b>{off.then(|| view! { <Badge tone="plain">"Not in use"</Badge> })}</span>
                                </button>
                            }
                        }).collect_view();
                        view! {
                            <div class="list-head">{if sec.is_empty() { "Other".to_owned() } else { sec }}</div>
                            <div class="list" style=ROW_COLS>{rows}</div>
                        }
                    }).collect_view().into_any()
                }
            }}
        </div>
        <ReferrersPart/>
        {move || open.get().map(|t| view! { <TestSheet test=t.clone() all=tests.get_untracked().unwrap_or_default() on_close=close/> })}
    }
}

#[component]
fn TestSheet(test: Result<Test, bool>, all: Vec<Test>, on_close: Callback<bool>) -> impl IntoView {
    let (old, panel) = match test {
        Ok(t) => {
            let p = t.is_panel == 1;
            (Some(t), p)
        }
        Err(p) => (None, p),
    };
    let title = old.as_ref().map(|t| t.name.clone()).unwrap_or_else(|| if panel { "New panel".into() } else { "New test".into() });
    let is_new = old.is_none();
    let used = old.as_ref().is_some_and(|t| t.used);
    let form = RwSignal::new(match &old {
        Some(t) => json!({
            "name": t.name, "section": t.category, "loinc": t.loinc, "specimen_type": t.specimen_type, "container": t.container,
            "result_type": t.result_type, "choices": t.choices.join("\n"), "unit": t.unit, "decimals": t.decimals.to_string(),
            "critical_low": milli(t.critical_low), "critical_high": milli(t.critical_high), "tat_hours": t.tat_hours.to_string(),
            "orderable": t.is_orderable == 1, "active": t.is_active == 1, "price": rupees(t.price),
        }),
        None => json!({
            "code": "", "name": "", "section": "", "loinc": "", "specimen_type": "blood", "container": "", "result_type": "numeric", "choices": "",
            "unit": "", "decimals": "1", "critical_low": "", "critical_high": "", "tat_hours": "24", "orderable": true, "active": true, "price": "",
        }),
    });
    let count = StoredValue::new(0u32);
    let row = move |r: Option<&RangeRow>| {
        count.update_value(|c| *c += 1);
        let (from, under, unit) = r.map(|r| ages(r.age_min_days, r.age_max_days)).unwrap_or((String::new(), String::new(), "years"));
        let v = json!({
            "sex": r.map(|r| r.sex.clone()).unwrap_or_else(|| "any".into()), "from": from, "under": under, "unit": unit,
            "low": milli(r.and_then(|r| r.low)), "high": milli(r.and_then(|r| r.high)), "text": r.and_then(|r| r.text.clone()),
        });
        (count.get_value(), RwSignal::new(v))
    };
    let ranges = RwSignal::new(old.iter().flat_map(|t| &t.ranges).map(|r| row(Some(r))).collect::<Vec<_>>());
    let picked = RwSignal::new(old.as_ref().map(|t| t.components.clone()).unwrap_or_default());
    let find = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let mut sections: Vec<String> = vec![];
    for c in all.iter().filter_map(|t| t.category.clone()) {
        if !sections.contains(&c) {
            sections.push(c);
        }
    }
    let singles = StoredValue::new(all.into_iter().filter(|t| t.is_panel == 0).collect::<Vec<_>>());
    let name_of = move |id: &str| singles.with_value(|s| s.iter().find(|t| t.id == id).map(|t| t.name.clone())).unwrap_or_else(|| "Removed test".into());
    let path = StoredValue::new(old.as_ref().map(|t| format!("/lab/tests/{}", t.id)).unwrap_or_else(|| "/lab/tests".into()));
    let numeric = Memo::new(move |_| form.with(|f| f["result_type"] == "numeric"));
    let choice = Memo::new(move |_| form.with(|f| f["result_type"] == "select"));

    let on_save = move |_| {
        let mut b = form.get_untracked();
        let price = get_str(form, "price");
        let sold = panel || b["orderable"] == json!(true);
        let paise = parse_rupees(&price);
        if sold && !price.trim().is_empty() && paise.is_none() {
            return error.set(Some("Write the price in rupees, like 150".into()));
        }
        b["price"] = json!(paise);
        b["panel"] = json!(panel);
        b["components"] = json!(picked.get_untracked());
        b["choices"] = json!(get_str(form, "choices").lines().collect::<Vec<_>>());
        let Ok(hours) = get_str(form, "tat_hours").trim().parse::<i64>() else { return error.set(Some("Ready in: write a whole number of hours".into())) };
        b["tat_hours"] = json!(hours);
        b["decimals"] = json!(get_str(form, "decimals").parse::<i64>().unwrap_or(0));
        let mut rows = vec![];
        for (_, r) in ranges.get_untracked() {
            let days = match get_str(r, "unit").as_str() {
                "years" => 365,
                "months" => 30,
                _ => 1,
            };
            let age = |key: &str| {
                let s = get_str(r, key);
                let s = s.trim();
                if s.is_empty() { Ok(None) } else { s.parse::<i64>().map(|n| Some(n * days)) }
            };
            let (Ok(from), Ok(under)) = (age("from"), age("under")) else { return error.set(Some("Normal values: write ages as whole numbers".into())) };
            if matches!((from, under), (Some(a), Some(b)) if a >= b) || under == Some(0) {
                return error.set(Some("Normal values: \"From age\" must be less than \"Under age\"".into()));
            }
            rows.push(json!({
                "sex": get_str(r, "sex"), "age_min_days": from, "age_max_days": under.map(|u| u - 1),
                "low": get_str(r, "low"), "high": get_str(r, "high"), "text": get_str(r, "text"),
            }));
        }
        b["ranges"] = json!(rows);
        // An emptied box is null in the form when it was empty from the start.
        if let Some(o) = b.as_object_mut() {
            o.retain(|k, v| !v.is_null() || k == "price");
        }
        save(path.get_value(), b, busy, error, move |_| on_close.run(true));
    };

    let list_id = next_id();
    let list_id2 = list_id.clone();
    let section_id = next_id();
    view! {
        <Sheet title=title on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body">
                <div>
                    {text("Name", form, "name")}
                    {is_new.then(|| text_with("Code", form, "code", "text", "Short, like HB. It cannot change later.", plain()))}
                    <div class="field">
                        <label for=section_id.clone()>"Section"</label>
                        <input id=section_id class="input" list=list_id prop:value=move || get_str(form, "section")
                            on:input=move |ev| form.update(|f| f["section"] = json!(event_target_value(&ev)))/>
                        <span class="hint">"Pick one, or write a new section."</span>
                        <datalist id=list_id2>{sections.into_iter().map(|s| view! { <option value=s></option> }).collect_view()}</datalist>
                    </div>
                    <div class="set-two">
                        {select("Sample", form, "specimen_type", opts(&SAMPLES))}
                        {text("Tube", form, "container")}
                    </div>
                </div>
                {if panel { view! {
                    <div>
                        <span class="section-title">"Tests in this panel"</span>
                        <div class="results">
                            {move || picked.get().into_iter().map(|id| {
                                let name = name_of(&id);
                                let label = format!("Remove {name}");
                                view! {
                                    <div class="li"><span class="grow">{name}</span>
                                        <button class="btn icon ghost" aria-label=label on:click=move |_| picked.update(|p| p.retain(|x| x != &id))><Icon name="close"/></button>
                                    </div>
                                }
                            }).collect_view()}
                        </div>
                        <input class="input" type="search" placeholder="Search a test to add" aria-label="Search a test to add"
                            prop:value=move || find.get() on:input=move |ev| find.set(event_target_value(&ev))/>
                        {move || {
                            let f = find.get().trim().to_lowercase();
                            (!f.is_empty()).then(|| {
                                let hits: Vec<(String, String)> = singles.with_value(|s| s.iter()
                                    .filter(|t| t.is_active == 1 && !picked.get().contains(&t.id) && (t.name.to_lowercase().contains(&f) || t.code.to_lowercase().contains(&f)))
                                    .take(6).map(|t| (t.id.clone(), t.name.clone())).collect());
                                if hits.is_empty() {
                                    return view! { <span class="hint">"No test found. Add it as a new test first."</span> }.into_any();
                                }
                                view! { <div class="results">{hits.into_iter().map(|(id, name)| view! {
                                    <button class="li" on:click=move |_| { picked.update(|p| p.push(id.clone())); find.set(String::new()); }><Icon name="plus"/>{name}</button>
                                }).collect_view()}</div> }.into_any()
                            })
                        }}
                    </div>
                }.into_any() } else { view! {
                    <div>
                        <span class="section-title">"Result"</span>
                        {if used { view! {
                            <p class="muted small">"This test has results already, so its unit and kind of result are locked. To change them, make a new test and switch this one off."</p>
                            {let u = get_str(form, "unit"); (!u.is_empty()).then(|| view! { <p>"Unit: "<strong>{u}</strong></p> })}
                        }.into_any() } else { view! {
                            {select("Kind of result", form, "result_type", opts(&[("numeric", "Number"), ("select", "One of some choices"), ("text", "Text")]))}
                            {move || numeric.get().then(|| text("Unit", form, "unit"))}
                        }.into_any() }}
                        {move || numeric.get().then(|| select("Decimal places", form, "decimals", opts(&[("0", "0"), ("1", "1"), ("2", "2"), ("3", "3")])))}
                        {move || choice.get().then(|| area("Choices", form, "choices", 4, "One on each line, like Negative and Positive."))}
                    </div>
                    <div>
                        <span class="section-title">"Normal values"</span>
                        <For each=move || ranges.get() key=|r| r.0 children=move |(id, r)| view! {
                            <div class="results" style="padding:12px;display:grid;gap:10px">
                                <div class="set-two">
                                    {select("For", r, "sex", opts(&[("any", "Everyone"), ("male", "Male"), ("female", "Female")]))}
                                    {select("Age in", r, "unit", opts(&[("years", "Years"), ("months", "Months"), ("days", "Days")]))}
                                    {text_with("From age", r, "from", "text", "", plain())}
                                    {text_with("Under age", r, "under", "text", "", plain())}
                                </div>
                                {move || if numeric.get() { view! {
                                    <div class="set-two">{text("Lowest normal", r, "low")}{text("Highest normal", r, "high")}</div>
                                }.into_any() } else { view! { {text("Normal result", r, "text")} }.into_any() }}
                                <div class="row-end"><button class="btn ghost" on:click=move |_| ranges.update(|l| l.retain(|x| x.0 != id))>"Remove"</button></div>
                            </div>
                        }/>
                        <p class="muted small">"Leave the ages empty when they do not matter. The row that fits the patient best is used."</p>
                        <div><button class="btn" on:click=move |_| { let r = row(None); ranges.update(|l| l.push(r)); }><Icon name="plus"/>"Add normal values"</button></div>
                    </div>
                    {move || numeric.get().then(|| view! {
                        <div>
                            <span class="section-title">"Tell the doctor at once"</span>
                            <div class="set-two">{text("Below", form, "critical_low")}{text("Above", form, "critical_high")}</div>
                        </div>
                    })}
                }.into_any() }}
                <div>
                    <span class="section-title">"Ordering"</span>
                    {(!panel).then(|| tick("Can be ordered on its own", form, "orderable"))}
                    {move || form.with(|f| panel || f["orderable"] == json!(true)).then(|| text_with("Price (₹)", form, "price", "text", "For new bills. Bills already made do not change.", plain()))}
                    {text_with("Ready in (hours)", form, "tat_hours", "number", "", plain())}
                    {text_with("LOINC code", form, "loinc", "text", "For sharing results with other systems. Leave empty if you do not know it.", plain())}
                    {tick("In use", form, "active")}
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

// ---------------------------------------------------------------- scans and rooms

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Scan {
    id: String,
    code: String,
    name: String,
    modality: String,
    body_site: Option<String>,
    duration_minutes: i64,
    contrast: i64,
    preparation: Option<String>,
    template: Option<String>,
    is_active: i64,
    price: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Room {
    id: String,
    clinic_id: String,
    name: String,
    modalities: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Clinic {
    id: String,
    name: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Rooms {
    rooms: Vec<Room>,
    clinics: Vec<Clinic>,
}

fn kinds_text(list: &str) -> String {
    list.split(',').filter(|m| !m.is_empty()).map(modality_label).collect::<Vec<_>>().join(", ")
}

#[component]
pub fn ScansPart() -> impl IntoView {
    let scans = RwSignal::new(None::<Vec<Scan>>);
    let rooms = RwSignal::new(None::<Rooms>);
    let error = RwSignal::new(None::<String>);
    let search = RwSignal::new(String::new());
    let open = RwSignal::new(None::<Option<Scan>>);
    let room = RwSignal::new(None::<Option<Room>>);
    let reload = move || {
        load("/radiology/scans", scans, error);
        load("/radiology/room-list", rooms, error);
    };
    reload();
    let close = Callback::new(move |changed: bool| {
        set_timeout(
            move || {
                open.set(None);
                room.set(None);
            },
            std::time::Duration::ZERO,
        );
        if changed {
            reload();
        }
    });
    view! {
        <div class="panel">
            <div class="section spread">
                <input class="input set-search" type="search" placeholder="Search by name or code" aria-label="Search scans"
                    prop:value=move || search.get() on:input=move |ev| search.set(event_target_value(&ev))/>
                <span class="row-end"><button class="btn primary" on:click=move |_| open.set(Some(None))><Icon name="plus"/>"New scan"</button></span>
            </div>
            <ErrorNote error=error/>
            {move || match scans.get() {
                None => loading(),
                Some(all) => {
                    let find = search.get().trim().to_lowercase();
                    let shown: Vec<Scan> = all.into_iter().filter(|t| t.name.to_lowercase().contains(&find) || t.code.to_lowercase().contains(&find)).collect();
                    if shown.is_empty() {
                        return view! { <Empty title="No scan found" hint="Check the spelling, or add a new scan."/> }.into_any();
                    }
                    KINDS.into_iter().filter(|k| shown.iter().any(|s| s.modality == *k)).map(|k| {
                        let rows = shown.iter().filter(|s| s.modality == k).cloned().map(|s| {
                            let mut line = vec![s.code.clone(), format!("{} minutes", s.duration_minutes)];
                            if s.contrast == 1 {
                                line.push("contrast".into());
                            }
                            let (name, off, price) = (s.name.clone(), s.is_active == 0, rs(s.price.unwrap_or(0)));
                            view! {
                                <button class="li trow" on:click=move |_| open.set(Some(Some(s.clone())))>
                                    <span class="grow"><strong>{name}</strong><div class="sub side">{line.join(", ")}</div></span>
                                    <span class="x">{line.join(", ")}</span>
                                    <span class="pair"><b class="num end">{price}</b>{off.then(|| view! { <Badge tone="plain">"Not in use"</Badge> })}</span>
                                </button>
                            }
                        }).collect_view();
                        view! {
                            <div class="list-head">{modality_label(k)}</div>
                            <div class="list" style=ROW_COLS>{rows}</div>
                        }
                    }).collect_view().into_any()
                }
            }}
        </div>
        <div class="panel">
            <div class="section spread">
                <span class="section-title grow">"Scan rooms"</span>
                <span class="row-end"><button class="btn" on:click=move |_| room.set(Some(None))><Icon name="plus"/>"Add a room"</button></span>
            </div>
            {move || rooms.get().map(|r| {
                let many = r.clinics.len() > 1;
                let clinics = r.clinics;
                if r.rooms.is_empty() {
                    return view! { <Empty title="No scan rooms" hint="Add a room to book scans into."/> }.into_any();
                }
                r.rooms.into_iter().map(|x| {
                    let place = clinics.iter().find(|c| many && c.id == x.clinic_id).map(|c| format!("{}: ", c.name)).unwrap_or_default();
                    let line = format!("{place}{}", kinds_text(&x.modalities));
                    let name = x.name.clone();
                    view! {
                        <button class="li" on:click=move |_| room.set(Some(Some(x.clone())))>
                            <span class="grow"><strong>{name}</strong><div class="sub">{line}</div></span>
                        </button>
                    }
                }).collect_view().into_any()
            })}
        </div>
        <ReferrersPart/>
        {move || open.get().map(|s| view! { <ScanSheet scan=s on_close=close/> })}
        {move || room.get().map(|r| view! { <RoomSheet room=r clinics=rooms.get_untracked().map(|r| r.clinics).unwrap_or_default() on_close=close/> })}
    }
}

#[component]
fn ScanSheet(scan: Option<Scan>, on_close: Callback<bool>) -> impl IntoView {
    let is_new = scan.is_none();
    let title = scan.as_ref().map(|s| s.name.clone()).unwrap_or_else(|| "New scan".into());
    let path = StoredValue::new(scan.as_ref().map(|s| format!("/radiology/scans/{}", s.id)).unwrap_or_else(|| "/radiology/scans".into()));
    let form = RwSignal::new(match &scan {
        Some(s) => json!({
            "name": s.name, "modality": s.modality, "body_site": s.body_site, "duration_minutes": s.duration_minutes.to_string(), "contrast": s.contrast == 1,
            "preparation": s.preparation, "template": s.template, "price": rupees(s.price), "active": s.is_active == 1,
        }),
        None => json!({"code": "", "name": "", "modality": "xray", "duration_minutes": "15", "contrast": false, "price": "", "active": true}),
    });
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let on_save = move |_| {
        let mut b = form.get_untracked();
        let price = get_str(form, "price");
        let paise = parse_rupees(&price);
        if !price.trim().is_empty() && paise.is_none() {
            return error.set(Some("Write the price in rupees, like 800".into()));
        }
        b["price"] = json!(paise);
        let Ok(minutes) = get_str(form, "duration_minutes").trim().parse::<i64>() else { return error.set(Some("Minutes: write a whole number".into())) };
        b["duration_minutes"] = json!(minutes);
        if let Some(o) = b.as_object_mut() {
            o.retain(|k, v| !v.is_null() || k == "price");
        }
        save(path.get_value(), b, busy, error, move |_| on_close.run(true));
    };
    view! {
        <Sheet title=title on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body">
                <div>
                    {text("Name", form, "name")}
                    {is_new.then(|| text_with("Code", form, "code", "text", "Short, like XR-CHEST. It cannot change later.", plain()))}
                    <div class="set-two">
                        {select("Kind", form, "modality", KINDS.iter().map(|k| ((*k).to_owned(), modality_label(k))).collect())}
                        {text("Body part", form, "body_site")}
                        {text_with("Minutes", form, "duration_minutes", "number", "", plain())}
                        {text("Price (₹)", form, "price")}
                    </div>
                    {tick("Uses contrast", form, "contrast")}
                    {area("Preparation", form, "preparation", 3, "The scan desk sees this and tells the patient.")}
                    {area("The report's starting text", form, "template", 8, "The radiologist changes it for each patient.")}
                    {tick("In use", form, "active")}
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

#[component]
fn RoomSheet(room: Option<Room>, clinics: Vec<Clinic>, on_close: Callback<bool>) -> impl IntoView {
    let is_new = room.is_none();
    let first = clinics.first().map(|c| c.id.clone()).unwrap_or_default();
    let title = room.as_ref().map(|r| r.name.clone()).unwrap_or_else(|| "Add a scan room".into());
    let path = StoredValue::new(room.as_ref().map(|r| format!("/radiology/room-list/{}", r.id)).unwrap_or_else(|| "/radiology/room-list".into()));
    let form = RwSignal::new(json!({
        "clinic_id": room.as_ref().map(|r| r.clinic_id.clone()).unwrap_or(first), "name": room.as_ref().map(|r| r.name.clone()).unwrap_or_default(),
    }));
    let kinds = RwSignal::new(room.map(|r| r.modalities.split(',').filter(|m| !m.is_empty()).map(str::to_owned).collect::<Vec<_>>()).unwrap_or_default());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let where_ = (is_new && clinics.len() > 1).then(|| select("Clinic", form, "clinic_id", clinics.into_iter().map(|c| (c.id, c.name)).collect()));
    let on_save = move |_| {
        let mut b = form.get_untracked();
        b["modalities"] = json!(kinds.get_untracked());
        save(path.get_value(), b, busy, error, move |_| on_close.run(true));
    };
    let remove = move |_| {
        busy.set(true);
        spawn_local(async move {
            match api::post::<Data<Value>>(&format!("{}/remove", path.get_value()), json!({})).await {
                Ok(_) => on_close.run(true),
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };
    view! {
        <Sheet title=title on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body">
                <div>
                    {where_}
                    {text("Room name", form, "name")}
                    <span class="label">"Scans done here"</span>
                    {KINDS.into_iter().map(|k| view! {
                        <label class="check">
                            <input type="checkbox" prop:checked=move || kinds.with(|l| l.iter().any(|x| x == k))
                                on:change=move |ev| { let on = event_target_checked(&ev); kinds.update(|l| { l.retain(|x| x != k); if on { l.push(k.to_owned()); } }); }/>
                            {modality_label(k)}
                        </label>
                    }).collect_view()}
                </div>
                <ErrorNote error=error/>
            </div>
            <div class="sheet-foot">
                {(!is_new).then(|| view! { <button class="btn ghost" disabled=move || busy.get() on:click=remove>"Remove room"</button> })}
                <button class="btn" on:click=move |_| on_close.run(false)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=on_save>{if is_new { "Add" } else { "Save changes" }}</button>
            </div>
        </Sheet>
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Referrer {
    id: String,
    name: String,
    qualification: Option<String>,
    hospital: Option<String>,
    phone: Option<String>,
    is_active: i64,
}

/// Outside doctors who send patients: one list for the lab and the scans. New names typed on an order come here too.
#[component]
fn ReferrersPart() -> impl IntoView {
    let list = RwSignal::new(None::<Vec<Referrer>>);
    let error = RwSignal::new(None::<String>);
    let open = RwSignal::new(None::<Option<Referrer>>);
    let reload = move || load("/referring-doctors", list, error);
    reload();
    let close = Callback::new(move |changed: bool| {
        set_timeout(move || open.set(None), std::time::Duration::ZERO);
        if changed {
            reload();
        }
    });
    view! {
        <div class="panel">
            <div class="section spread">
                <span class="section-title grow">"Referring doctors"</span>
                <span class="row-end"><button class="btn" on:click=move |_| open.set(Some(None))><Icon name="plus"/>"Add a doctor"</button></span>
            </div>
            <ErrorNote error=error/>
            {move || list.get().map(|all| if all.is_empty() {
                view! { <Empty title="No referring doctors" hint="Doctors typed on a lab or scan order are added here."/> }.into_any()
            } else {
                view! { <div class="list">{all.into_iter().map(|d| {
                    let line = [&d.qualification, &d.hospital, &d.phone].into_iter().flatten().cloned().collect::<Vec<_>>().join(", ");
                    let (name, off) = (d.name.clone(), d.is_active == 0);
                    view! {
                        <button class="li" on:click=move |_| open.set(Some(Some(d.clone())))>
                            <span class="grow"><strong>{name}</strong><div class="sub">{line}</div></span>
                            {off.then(|| view! { <Badge tone="plain">"Not in use"</Badge> })}
                        </button>
                    }
                }).collect_view()}</div> }.into_any()
            })}
        </div>
        {move || open.get().map(|d| view! { <ReferrerSheet doctor=d on_close=close/> })}
    }
}

#[component]
fn ReferrerSheet(doctor: Option<Referrer>, on_close: Callback<bool>) -> impl IntoView {
    let is_new = doctor.is_none();
    let title = doctor.as_ref().map(|d| d.name.clone()).unwrap_or_else(|| "Add a referring doctor".into());
    let path = doctor.as_ref().map(|d| format!("/referring-doctors/{}", d.id)).unwrap_or_else(|| "/referring-doctors".into());
    let form = RwSignal::new(match &doctor {
        Some(d) => json!({"name": d.name, "qualification": d.qualification.clone().unwrap_or_default(), "hospital": d.hospital.clone().unwrap_or_default(),
            "phone": d.phone.clone().unwrap_or_default(), "is_active": d.is_active == 1}),
        None => json!({"name": "", "qualification": "", "hospital": "", "phone": "", "is_active": true}),
    });
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let on_save = move |_| save(path.clone(), form.get_untracked(), busy, error, move |_| on_close.run(true));
    view! {
        <Sheet title=title on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body">
                <div>
                    {text("Name", form, "name")}
                    {text("Qualification", form, "qualification")}
                    {text("Hospital or clinic", form, "hospital")}
                    {text("Phone", form, "phone")}
                    {(!is_new).then(|| tick("In use (shows when a new order is made)", form, "is_active"))}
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

/// The list opened from the Lab or Scans page, with a way back to the work.
#[component]
pub fn ListPage(scans: bool, on_back: Callback<()>) -> impl IntoView {
    view! {
        <div class="page">
            <div class="toolbar">
                <button class="btn" on:click=move |_| on_back.run(())><Icon name="back"/>{if scans { "Back to scans" } else { "Back to the lab" }}</button>
            </div>
            {if scans { view! { <ScansPart/> }.into_any() } else { view! { <TestsPart/> }.into_any() }}
        </div>
    }
}

/// A small lab has one person who types and verifies.
#[component]
fn SecondVerifier() -> impl IntoView {
    let on = RwSignal::new(None::<Value>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let admin = expect_context::<crate::app::Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.is_admin()));
    load("/lab/rules", on, error);
    view! {
        <ErrorNote error=error/>
        {move || on.get().map(|v| view! {
            <div class="section"><label class="check">
                <input type="checkbox" disabled=move || !admin || busy.get() prop:checked=v["second_verifier"].as_bool().unwrap_or(true)
                    on:change=move |ev| super::settings::save("/lab/rules".into(), json!({"second_verifier": event_target_checked(&ev)}), busy, error, move |v| on.set(Some(v)))/>
                "Results are verified by someone other than the person who typed them"
            </label></div>
        })}
    }
}

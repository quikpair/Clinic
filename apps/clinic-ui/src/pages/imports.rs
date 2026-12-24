//! Settings › Import data (mock-up docs/mockups/import.html, port step 9b): choose an Excel or CSV file, see how its columns match,
//! Check (changes nothing), then Import. Rows with a problem can be downloaded, fixed and brought in again.

use super::reports::{Choice, download};
use super::settings::save;
use super::stock::get;
use crate::api::{self, Data};
use crate::app::Ctx;
use clinicflow_domain::import::{self, LISTS};
use clinicflow_ui_kit::{Chips, ErrorNote, Icon};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Problem {
    line: usize,
    row: String,
    reason: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Outcome {
    added: usize,
    updated: usize,
    problems: Vec<Problem>,
    saved: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Picked {
    name: String,
    /// Which sheet of an Excel file was read, when it has several.
    sheet: Option<String>,
    text: String,
    headings: Vec<String>,
    first: Vec<String>,
    rows: usize,
}

#[derive(Clone, Debug, Deserialize)]
struct Sheet {
    text: String,
    sheet: String,
    others: usize,
}

fn rows_word(n: usize) -> String {
    if n == 1 { "1 row".into() } else { format!("{n} rows") }
}

/// The rows with a problem, as they were, with the reason in front.
fn problem_file(text: &str, problems: &[Problem]) -> String {
    let quote = |c: &String| if c.contains([',', '"', '\n', '\r']) { format!("\"{}\"", c.replace('"', "\"\"")) } else { c.clone() };
    let line = |first: &str, cells: &[String]| std::iter::once(&first.to_owned()).chain(cells).map(quote).collect::<Vec<_>>().join(",") + "\r\n";
    let rows = import::read(text);
    let mut out = rows.first().map(|r| line("Problem", &r.1)).unwrap_or_default();
    for p in problems {
        if let Some(r) = rows.iter().find(|r| r.0 == p.line) {
            out += &line(&p.reason, &r.1);
        }
    }
    out
}

#[component]
pub fn ImportPart() -> impl IntoView {
    let session = expect_context::<Ctx>().session;
    let has = move |m: &str| session.with_untracked(|s| s.as_ref().is_some_and(|s| s.has(m)));
    let options: Vec<(String, String)> = LISTS
        .iter()
        .filter(|l| match l.key {
            "patients" | "departments" | "doctors" | "doctor_hours" => true,
            "services" => has("billing"),
            "lab_tests" => has("laboratory"),
            "scans" => has("radiology"),
            _ => has("pharmacy"),
        })
        .map(|l| (l.key.into(), l.label.into()))
        .collect();
    let kind = RwSignal::new("patients".to_string());
    let picked = RwSignal::new(None::<Picked>);
    let columns = RwSignal::new(HashMap::<String, usize>::new());
    let outcome = RwSignal::new(None::<Outcome>);
    let clinics = RwSignal::new(None::<Choice>);
    let clinic = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    get("/reports/clinics".into(), clinics, error);
    Effect::new(move |_| {
        if let Some(c) = clinics.get().and_then(|c| c.clinics.first().map(|c| c.id.clone())) {
            clinic.set(c);
        }
    });
    let list = move || import::list(&kind.get()).unwrap_or(&LISTS[0]);
    Effect::new(move |_| {
        kind.track();
        picked.set(None);
        outcome.set(None);
        error.set(None);
    });
    let choose = move |ev: leptos::ev::Event| {
        let input: web_sys::HtmlInputElement = event_target(&ev);
        let Some(file) = input.files().and_then(|l| l.get(0)) else { return };
        // The same file can be chosen again after fixing it.
        error.set(None);
        outcome.set(None);
        picked.set(None);
        let name = file.name();
        let kind_of = name.to_lowercase();
        if kind_of.ends_with(".xls") {
            error.set(Some("This is an old Excel file. In Excel choose File, Save As, Excel Workbook (.xlsx), then choose that file.".into()));
            input.set_value("");
            return;
        }
        busy.set(true);
        spawn_local(async move {
            let read = if kind_of.ends_with(".xlsx") || kind_of.ends_with(".xlsm") {
                api::upload::<Data<Sheet>>("/imports/excel", &file).await.map(|s| (s.data.text, (s.data.others > 0).then_some(s.data.sheet)))
            } else {
                let text = wasm_bindgen_futures::JsFuture::from(file.text()).await.ok().and_then(|t| t.as_string());
                text.map(|t| (t, None)).ok_or_else(|| "The file could not be read".to_owned())
            };
            busy.set(false);
            input.set_value("");
            let (text, sheet) = match read {
                Ok(r) => r,
                Err(e) => {
                    error.set(Some(e));
                    return;
                }
            };
            let rows = import::read(&text);
            let Some((_, headings)) = rows.first().cloned() else {
                error.set(Some("The file is empty".into()));
                return;
            };
            columns.set(import::guess(import::list(&kind.get_untracked()).unwrap_or(&LISTS[0]), &headings));
            picked.set(Some(Picked { name, sheet, headings, first: rows.get(1).map(|r| r.1.clone()).unwrap_or_default(), rows: rows.len() - 1, text }));
        });
    };
    let run = move |keep: bool| {
        let Some(p) = picked.get_untracked() else { return };
        let body = json!({"list": kind.get_untracked(), "text": p.text, "columns": columns.get_untracked(), "clinic": clinic.get_untracked(), "save": keep});
        save("/imports".into(), body, busy, error, move |v| outcome.set(serde_json::from_value(v).ok()));
    };
    let missing = move || columns.with(|c| list().fields.iter().filter(|f| f.required && !c.contains_key(f.key)).map(|f| f.label).collect::<Vec<_>>());
    view! {
        <ErrorNote error=error/>
        <Chips options=options selected=kind label="What to import"/>
        <div class="panel import">
            <div class="section">
                <span class="section-title">{move || list().label}</span>
                <p class="muted">{move || list().hint}</p>
                {move || clinics.get().filter(|c| c.clinics.len() > 1 && matches!(kind.get().as_str(), "patients" | "departments" | "doctors" | "doctor_hours" | "opening_stock")).map(|c| view! {
                    <label class="inline-field">"Clinic"<select class="input" on:change=move |ev| { clinic.set(event_target_value(&ev)); outcome.set(None); }>
                        {c.clinics.into_iter().map(|c| { let id = c.id.clone(); view! { <option value=c.id selected=move || clinic.get() == id>{c.name}</option> } }).collect_view()}
                    </select></label>
                })}
                <div class="row">
                    <button class="btn" on:click=move |_| { let l = list(); download(&format!("{}.csv", l.key.replace('_', "-")), &import::sample(l)); }>"Download sample file"</button>
                    <label class="btn primary file-btn"><input type="file" accept=".xlsx,.xlsm,.xls,.csv,.txt,.tsv,text/csv" aria-label="Choose an Excel or CSV file" disabled=move || busy.get() on:change=choose/>"Choose Excel or CSV file"</label>
                </div>
            </div>
            {move || picked.get().map(|p| {
                let (headings, first) = (StoredValue::new(p.headings.clone()), StoredValue::new(p.first.clone()));
                let text = StoredValue::new(p.text.clone());
                view! {
                    <div class="section"><b>{format!("{}, {}", p.name, rows_word(p.rows))}</b>
                        {p.sheet.map(|s| view! { <p class="muted">{format!("Only the sheet {s} is read. To bring in another sheet, move it to the front in Excel.")}</p> })}</div>
                    <div class="table-wrap"><table class="grid">
                        <thead><tr><th>"ClinicFlow"</th><th>"Column in your file"</th><th>"First row"</th></tr></thead>
                        <tbody>{list().fields.iter().map(|f| view! {
                            <tr>
                                <td>{f.label}{f.required.then_some(" (needed)")}</td>
                                <td><select class="input" aria-label=f.label on:change=move |ev| {
                                    let v = event_target_value(&ev).parse::<usize>().ok();
                                    columns.update(|c| { match v { Some(i) => c.insert(f.key.into(), i), None => c.remove(f.key) }; });
                                    outcome.set(None);
                                }>
                                    <option value="">"Not in the file"</option>
                                    {headings.with_value(|h| h.iter().enumerate().map(|(i, h)| view! {
                                        <option value=i.to_string() selected=move || columns.with(|c| c.get(f.key) == Some(&i))>{if h.is_empty() { format!("Column {}", i + 1) } else { h.clone() }}</option>
                                    }).collect_view())}
                                </select></td>
                                <td class="clip">{move || columns.with(|c| c.get(f.key).and_then(|i| first.with_value(|r| r.get(*i).cloned()))).unwrap_or_default()}</td>
                            </tr>
                        }).collect_view()}</tbody>
                    </table></div>
                    {move || outcome.get().map(|o| {
                        let bad = o.problems.clone();
                        let (n, all) = (o.added + o.updated, o.problems.len());
                        view! {
                            <div class="section">
                                {if o.saved {
                                    view! { <p class="note-ok"><Icon name="check"/>{format!("Imported: {} new, {} updated.", o.added, o.updated)}</p> }.into_any()
                                } else {
                                    view! { <p><b>{o.added}</b>" new, "<b>{o.updated}</b>" updated, "<b>{all}</b>" with a problem. Nothing is saved yet."</p> }.into_any()
                                }}
                                {(all > 0).then(|| view! { <p class="muted">{if o.saved { "These rows were left out:" } else { "These rows will be left out:" }}</p> })}
                            </div>
                            {(all > 0).then(|| view! {
                                <div class="table-wrap import-problems"><table class="grid">
                                    <thead><tr><th class="num">"Line"</th><th>"Row"</th><th>"Problem"</th></tr></thead>
                                    <tbody>{bad.iter().take(200).map(|p| view! { <tr><td class="num">{p.line}</td><td>{p.row.clone()}</td><td>{p.reason.clone()}</td></tr> }).collect_view()}</tbody>
                                </table></div>
                                {(all > 200).then(|| view! { <p class="section muted">{format!("And {} more. Download them all below.", all - 200)}</p> })}
                            })}
                            <div class="section actions">
                                {(all > 0).then(|| { let bad = bad.clone(); view! {
                                    <button class="btn" on:click=move |_| download("problem-rows.csv", &text.with_value(|t| problem_file(t, &bad)))>"Download problem rows"</button>
                                } })}
                                {(!o.saved && n > 0).then(|| view! { <button class="btn primary" disabled=move || busy.get() on:click=move |_| run(true)>{format!("Import {}", rows_word(n))}</button> })}
                            </div>
                        }
                    })}
                    <Show when=move || outcome.with(Option::is_none)>
                        <div class="section actions">
                            {move || { let m = missing(); (!m.is_empty()).then(|| view! { <span class="muted">{format!("Choose the column for {}", m.join(", "))}</span> }) }}
                            <button class="btn primary" disabled=move || busy.get() || !missing().is_empty() on:click=move |_| run(false)>{move || if busy.get() { "Checking…" } else { "Check" }}</button>
                        </div>
                    </Show>
                }
            })}
        </div>
    }
}

//! Reports (mock-up docs/mockups/reports.html, port step 9a): a period against the one before, visits and money by
//! day, then tables that print and download as CSV. The list and who sees what is `clinicflow_domain::report::REPORTS`.

use super::bookings::day_text;
use super::stock::get;
use crate::api::q;
use crate::app::Ctx;
use clinicflow_domain::booking::add_days;
use clinicflow_domain::report::{Cell, Kind, Report, Table, show};
use clinicflow_ui_kit::{Chips, Empty, ErrorNote};
use leptos::prelude::*;
use serde::Deserialize;
use wasm_bindgen::JsCast;

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Figure {
    label: String,
    kind: Kind,
    value: Option<i64>,
    before: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct DayRow {
    day: String,
    visits: i64,
    received: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Summary {
    before_from: String,
    before_to: String,
    figures: Vec<Figure>,
    days: Vec<DayRow>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(crate) struct Clinic {
    pub(crate) id: String,
    pub(crate) name: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(crate) struct Choice {
    all: bool,
    pub(crate) clinics: Vec<Clinic>,
}

/// "1 Dec 2026" — a report's dates carry the year.
pub(crate) fn long_day(d: &str) -> String {
    let t = day_text(d);
    format!("{} {}", t.split_once(' ').map(|(_, r)| r).unwrap_or(&t), d.get(..4).unwrap_or(""))
}

fn shown(v: Option<i64>, kind: Kind) -> String {
    v.map(|n| show(&Cell::Number(n), kind)).unwrap_or_else(|| "—".into())
}

fn cell_text(c: &Cell, kind: Kind) -> String {
    match c {
        Cell::Text(t) if t.is_empty() => "—".into(),
        Cell::Text(t) if kind == Kind::Day => long_day(t),
        c => show(c, kind),
    }
}

fn number(kind: Kind) -> bool {
    !matches!(kind, Kind::Text | Kind::Day)
}

/// The period of a preset.
fn preset(which: &str, today: &str) -> (String, String) {
    let first = |d: &str| format!("{}-01", d.get(..7).unwrap_or(""));
    match which {
        "last" => {
            let end = add_days(&first(today), -1).unwrap_or_default();
            (first(&end), end)
        }
        "week" => (add_days(today, -6).unwrap_or_default(), today.into()),
        _ => (first(today), today.into()),
    }
}

pub(crate) fn download(name: &str, text: &str) {
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else { return };
    let Some(a) = doc.create_element("a").ok().and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok()) else { return };
    // The mark at the start tells Excel the file is UTF-8.
    let _ = a.set_attribute("href", &format!("data:text/csv;charset=utf-8,{}", q(&format!("\u{feff}{text}"))));
    let _ = a.set_attribute("download", name);
    a.click();
}

#[component]
pub fn ReportsPage() -> impl IntoView {
    let session = expect_context::<Ctx>().session;
    let list = session.with_untracked(|s| s.as_ref().map(|s| s.reports()).unwrap_or_default());
    // Under their headings, in the list's order.
    let mut groups: Vec<(&'static str, Vec<&'static Report>)> = vec![];
    for r in &list {
        match groups.last_mut().filter(|g| g.0 == r.group) {
            Some(g) => g.1.push(r),
            None => groups.push((r.group, vec![r])),
        }
    }
    let kind = RwSignal::new(list.first().map(|r| r.key).unwrap_or_default());

    let now = super::bills::today();
    let period = RwSignal::new("month".to_string());
    let (f, t) = preset("month", &now);
    let (from, to) = (RwSignal::new(f), RwSignal::new(t));
    Effect::new(move |_| {
        let p = period.get();
        if p != "custom" {
            let (f, t) = preset(&p, &now);
            from.set(f);
            to.set(t);
        }
    });
    let clinic = RwSignal::new(String::new());
    let clinics = RwSignal::new(None::<Choice>);
    let error = RwSignal::new(None::<String>);
    get("/reports/clinics".into(), clinics, error);
    // Someone tied to some clinics looks at one of them at a time.
    Effect::new(move |_| {
        if let Some(first) = clinics.with(|c| c.as_ref().filter(|c| !c.all).and_then(|c| c.clinics.first().map(|c| c.id.clone()))) {
            clinic.set(first);
        }
    });
    let summary = RwSignal::new(None::<Summary>);
    // The table with the request it answers, so a slow earlier answer never shows under a new choice.
    let table = RwSignal::new(None::<Table>);
    let url = Memo::new(move |_| {
        let k = kind.get();
        let path = if k == "summary" { "summary".to_string() } else { format!("tables/{k}") };
        format!("/reports/{path}?from={}&to={}&clinic={}", q(&from.get()), q(&to.get()), q(&clinic.get()))
    });
    Effect::new(move |_| {
        let u = url.get();
        error.set(None);
        summary.set(None);
        table.set(None);
        let (s, t, e) = (RwSignal::new(None::<Summary>), RwSignal::new(None::<Table>), RwSignal::new(None::<String>));
        if u.starts_with("/reports/summary") {
            get(u.clone(), s, e);
        } else {
            get(u.clone(), t, e);
        }
        Effect::new(move |_| {
            let (a, b, c) = (s.get(), t.get(), e.get());
            if url.get_untracked() == u {
                summary.set(a);
                table.set(b);
                error.set(c);
            }
        });
    });
    let title = move || Report::find(kind.get()).map(|r| r.label).unwrap_or_default();
    let save = move |_| {
        if let Some(t) = table.get_untracked() {
            let name = Report::find(kind.get_untracked()).map(|r| r.label.to_lowercase().replace(' ', "-")).unwrap_or_default();
            download(&format!("{name}_{}_{}.csv", from.get_untracked(), to.get_untracked()), &t.csv());
        }
    };

    view! {
        <div class="settings reports">
        <nav class="set-nav no-print" aria-label="Reports">
            {groups.iter().map(|(group, list)| view! {
                <h3>{*group}</h3>
                {list.iter().map(|r| {
                    let key = r.key;
                    view! {
                        <button class="set-item" class:on=move || kind.get() == key aria-current=move || (kind.get() == key).then_some("page") on:click=move |_| kind.set(key)>{r.label}</button>
                    }
                }).collect_view()}
            }).collect_view()}
        </nav>
        // On a narrow screen a row of so many would hide most of them.
        <label class="report-pick no-print">"Report"
            <select class="input" on:change=move |ev| if let Some(r) = Report::find(&event_target_value(&ev)) { kind.set(r.key) }>
                {groups.into_iter().map(|(group, list)| view! {
                    <optgroup label=group>
                        {list.into_iter().map(|r| view! { <option value=r.key selected=move || kind.get() == r.key>{r.label}</option> }).collect_view()}
                    </optgroup>
                }).collect_view()}
            </select>
        </label>
        <div class="set-body">
            <div class="bill-filters">
                <Chips options=vec![("month".into(), "This month".into()), ("last".into(), "Last month".into()), ("week".into(), "Last 7 days".into()), ("custom".into(), "Choose dates".into())] selected=period label="Period"/>
                <Show when=move || period.get() == "custom">
                    <label class="inline-field">"From"<input class="input" type="date" prop:value=move || from.get() on:change=move |ev| from.set(event_target_value(&ev))/></label>
                    <label class="inline-field">"To"<input class="input" type="date" prop:value=move || to.get() on:change=move |ev| to.set(event_target_value(&ev))/></label>
                </Show>
                {move || clinics.get().filter(|c| c.clinics.len() > 1).map(|list| view! {
                    <label class="inline-field">"Clinic"<select class="input" on:change=move |ev| clinic.set(event_target_value(&ev))>
                        {list.all.then(|| view! { <option value="">"All clinics"</option> })}
                        {list.clinics.into_iter().map(|c| view! { <option value=c.id>{c.name}</option> }).collect_view()}
                    </select></label>
                })}
            </div>
            <ErrorNote error=error/>
            <div class="spread">
                <div><h2 class="report-title">{title}</h2><p class="muted">{move || if Report::find(kind.get()).is_some_and(|r| r.now) { "Right now".to_owned() } else { format!("{} to {}", long_day(&from.get()), long_day(&to.get())) }}</p></div>
                <div class="row no-print">
                    <Show when=move || table.with(|t| t.as_ref().is_some_and(|t| !t.rows.is_empty()))><button class="btn" on:click=save>"Download CSV"</button></Show>
                    <button class="btn" on:click=|_| { let _ = web_sys::window().map(|w| w.print()); }>"Print"</button>
                </div>
            </div>
            {move || summary.get().map(|s| view! { <SummaryView s=s/> })}
            {move || (kind.get() == "summary").then(|| view! { <ByEmail/> })}
            {move || table.get().map(|t| view! { <TableView t=t/> })}
            {move || (summary.with(Option::is_none) && table.with(Option::is_none) && error.with(Option::is_none)).then(|| view! { <p class="muted">"Loading…"</p> })}
        </div></div>
    }
}

#[derive(Clone, Debug, Deserialize)]
struct Time {
    key: String,
    label: String,
    on: bool,
}

#[derive(Clone, Debug, Deserialize)]
struct Email {
    to: String,
    /// The server has a mail account.
    ready: bool,
    times: Vec<Time>,
}

/// The summary by email, for the person signed in.
#[component]
fn ByEmail() -> impl IntoView {
    let data = RwSignal::new(None::<Email>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    get("/reports/email".into(), data, error);
    let flip = move |key: String, on: bool| {
        data.update(|d| {
            if let Some(t) = d.as_mut().and_then(|d| d.times.iter_mut().find(|t| t.key == key)) {
                t.on = on;
            }
        });
        let on: Vec<String> = data.with_untracked(|d| d.iter().flat_map(|d| d.times.iter()).filter(|t| t.on).map(|t| t.key.clone()).collect());
        super::settings::save("/reports/email".into(), serde_json::json!({"on": on}), busy, error, move |_| get("/reports/email".into(), data, error));
    };
    view! {
        <section class="panel section no-print">
            <h3>"Get this by email"</h3>
            <ErrorNote error=error/>
            {move || data.get().map(|d| view! {
                <p class="muted">{if d.ready { format!("Sent to {}, the address you sign in with.", d.to) } else { "Email is not set up yet. Ask ClinicFlow to turn it on.".into() }}</p>
                <div class="switch-list">
                    {d.times.into_iter().map(|t| {
                        let key = t.key.clone();
                        view! {
                            <label class="check">
                                <input type="checkbox" prop:checked=t.on && d.ready disabled=move || busy.get() || !d.ready on:change=move |e| flip(key.clone(), event_target_checked(&e))/>
                                {t.label}
                            </label>
                        }
                    }).collect_view()}
                </div>
            })}
        </section>
    }
}

#[component]
fn SummaryView(s: Summary) -> impl IntoView {
    let visits: Vec<(String, i64)> = s.days.iter().map(|d| (d.day.clone(), d.visits)).collect();
    let received: Vec<(String, i64)> = s.days.iter().map(|d| (d.day.clone(), d.received)).collect();
    view! {
        <div class="panel section figures">
            {s.figures.into_iter().map(|f| view! {
                <div><b>{shown(f.value, f.kind)}</b><span>{f.label}</span><span class="sub">{format!("{} before", shown(f.before, f.kind))}</span></div>
            }).collect_view()}
        </div>
        <p class="muted small">{format!("“Before” is {} to {}, the same number of days.", long_day(&s.before_from), long_day(&s.before_to))}</p>
        <div class="report-charts">
            <Bars title="Visits by day" days=visits kind=Kind::Number/>
            <Bars title="Received by day" days=received kind=Kind::Money/>
        </div>
    }
}

/// One series by day. The day under the pointer (or keyboard focus) is read out in the heading; the numbers are all
/// in the "By day" table.
#[component]
fn Bars(title: &'static str, days: Vec<(String, i64)>, kind: Kind) -> impl IntoView {
    let top = days.iter().map(|d| d.1).max().unwrap_or(0);
    let best = days.iter().filter(|d| d.1 == top && top > 0).map(|d| d.0.clone()).next();
    let at = RwSignal::new(None::<(String, i64)>);
    let ends = (days.first().map(|d| long_day(&d.0)).unwrap_or_default(), days.last().map(|d| long_day(&d.0)).unwrap_or_default());
    let one = days.len() < 2;
    view! {
        <section class="panel section">
            <div class="spread"><h3>{title}</h3>
                <span class="sub" aria-live="polite">{move || match at.get() {
                    Some((d, n)) => format!("{}: {}", long_day(&d), show(&Cell::Number(n), kind)),
                    None => best.clone().map(|d| format!("Most: {} on {}", show(&Cell::Number(top), kind), long_day(&d))).unwrap_or_else(|| "Nothing yet".into()),
                }}</span></div>
            <div class="bars" on:mouseleave=move |_| at.set(None)>
                {days.into_iter().map(|(d, n)| {
                    // A day with more given back than received has no bar; the heading and table still say so.
                    let height = if top > 0 { n.max(0) as f64 * 100.0 / top as f64 } else { 0.0 };
                    let (a, b) = ((d.clone(), n), (d.clone(), n));
                    view! {
                        <button type="button" class="bar" aria-label=format!("{}: {}", long_day(&d), show(&Cell::Number(n), kind))
                            on:mouseenter=move |_| at.set(Some(a.clone())) on:focus=move |_| at.set(Some(b.clone())) on:blur=move |_| at.set(None)>
                            <i style=format!("height:{height:.1}%")></i>
                        </button>
                    }
                }).collect_view()}
            </div>
            <div class="spread sub"><span>{ends.0}</span>{(!one).then_some(view! { <span>{ends.1}</span> })}</div>
        </section>
    }
}

#[component]
fn TableView(t: Table) -> impl IntoView {
    if t.rows.is_empty() {
        return view! { <div class="panel"><Empty title="Nothing in this period" hint="Choose other dates."/></div> }.into_any();
    }
    let kinds: Vec<Kind> = t.columns.iter().map(|c| c.kind).collect();
    let row = move |cells: Vec<Cell>, total: bool| {
        view! {
            <tr class:total-row=total>
                {cells.into_iter().zip(kinds.clone()).map(|(c, k)| {
                    let text = match &c {
                        // "Total" stands in the first column, which may be a day.
                        Cell::Text(t) if total => t.clone(),
                        c => cell_text(c, k),
                    };
                    view! { <td class:num=number(k) class:day=k == Kind::Day>{text}</td> }
                }).collect_view()}
            </tr>
        }
    };
    let totals = (!t.totals.is_empty()).then(|| row(t.totals.clone(), true));
    view! {
        <div class="panel">
            <div class="table-wrap"><table class="grid">
                <thead><tr>{t.columns.iter().map(|c| view! { <th class:num=number(c.kind)>{c.label.clone()}</th> }).collect_view()}</tr></thead>
                <tbody>{t.rows.into_iter().map(|r| row(r, false)).collect_view()}{totals}</tbody>
            </table></div>
            <p class="section muted small">{t.note}</p>
        </div>
    }
    .into_any()
}

//! Super admin › Backups, Server and Logs (mock-up docs/mockups/tasks-kiosk-portal-operations.html).

use crate::api::{self, Data, q};
use crate::pages::settings::loading;
use crate::util::{clock, day_label, day_text};
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, Filter, FilterBar, Icon};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

/// "Today, 02:10"
pub(crate) fn at(ms: i64) -> String {
    format!("{}, {}", day_label(ms), clock(ms))
}

pub(crate) fn count(n: i64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Load from super admin's API; a sign-in that ended goes to the sign-in page.
pub(crate) fn fetch<T: for<'de> Deserialize<'de> + Send + Sync + 'static>(
    url: String,
    into: RwSignal<Option<T>>,
    error: RwSignal<Option<String>>,
    on_error: Callback<String>,
) {
    spawn_local(async move {
        match api::get::<Data<T>>(&url).await {
            Ok(d) => {
                error.set(None);
                into.set(Some(d.data));
            }
            Err(e) => {
                on_error.run(e.clone());
                error.set(Some(e));
            }
        }
    });
}

// ---------------------------------------------------------------- backups

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Backup {
    folder: String,
    at: i64,
    good: bool,
    size: String,
    databases: i64,
    why: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
struct Backups {
    set_up: bool,
    running: bool,
    warning: Option<String>,
    backups: Vec<Backup>,
    folder: String,
}

/// "412M", as `du` says it, → "412 MB".
fn size_words(s: &str) -> String {
    match s.chars().last() {
        Some(c @ ('K' | 'M' | 'G' | 'T')) => format!("{} {c}B", &s[..s.len() - 1]),
        _ => s.to_owned(),
    }
}

#[component]
pub fn BackupsPage(on_error: Callback<String>) -> impl IntoView {
    let data = RwSignal::new(None::<Backups>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    // The folder whose restore steps or failure is shown.
    let open = RwSignal::new(None::<String>);
    let load = move || fetch("/platform/backups".into(), data, error, on_error);
    load();
    // Follow one that is being made.
    let tick = set_interval_with_handle(
        move || {
            if data.with_untracked(|d| d.as_ref().is_some_and(|d| d.running)) {
                load();
            }
        },
        std::time::Duration::from_secs(5),
    )
    .ok();
    on_cleanup(move || {
        if let Some(t) = tick {
            t.clear();
        }
    });
    let start = move |_| {
        busy.set(true);
        spawn_local(async move {
            match api::post::<Value>("/platform/backups/now", json!({})).await {
                Ok(_) => load(),
                Err(e) => {
                    on_error.run(e.clone());
                    error.set(Some(e));
                }
            }
            busy.set(false);
        });
    };
    view! {
        <div class="page">
            <ErrorNote error=error/>
            {move || match data.get() {
                None => loading(),
                Some(b) if !b.set_up => view! { <div class="panel"><Empty title="Backups are not set up on this server" hint="They run on the ClinicFlow server every night."/></div> }.into_any(),
                Some(b) => {
                    let running = b.running;
                    let last = b.backups.iter().find(|x| x.good).map(|x| format!("{}, {}, {}.", at(x.at), size_words(&x.size), count(x.databases, "database", "databases")));
                    let folder = b.folder.clone();
                    view! {
                        <div class="panel"><div class="section">
                            <div class="spread"><div><span class="section-title">"Backups"</span><p class="muted">"Every night. The 14 newest are kept."</p></div>
                                <button class="btn primary" disabled=move || busy.get() || running on:click=start>{if running { "Backing up…" } else { "Back up now" }}</button></div>
                            {match (b.warning, last) {
                                (Some(w), l) => view! { <p class="note bad" role="alert">{w}{l.map(|l| format!(" The last good one: {l}"))}</p> }.into_any(),
                                (None, Some(l)) => view! { <p class="note ok">"Last backup worked. "{l}</p> }.into_any(),
                                _ => ().into_any(),
                            }}
                        </div></div>
                        {(!b.backups.is_empty()).then(|| view! { <div class="panel"><div class="list">{b.backups.into_iter().map(|x| {
                            let (id, id2, good) = (x.folder.clone(), x.folder.clone(), x.good);
                            let shown = Memo::new(move |_| open.get().as_ref() == Some(&id));
                            let (dir, name, why) = (folder.clone(), x.folder.clone(), x.why.clone());
                            view! {
                                <div class="li">
                                    <span class="grow"><strong>{at(x.at)}</strong><div class="sub">{if good { format!("{}, {}", size_words(&x.size), count(x.databases, "database", "databases")) } else { "Nothing was saved".into() }}</div></span>
                                    {if good { view! { <Badge tone="ok">"Good"</Badge> } } else { view! { <Badge tone="bad">"Failed"</Badge> } }}
                                    <button class="btn small" aria-expanded=move || shown.get().to_string() on:click=move |_| open.update(|o| *o = if o.as_ref() == Some(&id2) { None } else { Some(id2.clone()) })>{if good { "How to restore" } else { "See why" }}</button>
                                </div>
                                {move || shown.get().then(|| if good { restore(&dir, &name).into_any() } else { view! { <div class="section"><pre class="log">{if why.is_empty() { "No reason was written down. See Logs.".into() } else { why.clone() }}</pre></div> }.into_any() })}
                            }
                        }).collect_view()}</div></div> })}
                    }.into_any()
                }
            }}
        </div>
    }
}

fn restore(dir: &str, name: &str) -> impl IntoView + use<> {
    view! {
        <div class="section restore">
            <strong>"How to restore"</strong>
            <p class="muted">"Backups are locked with a key that only you hold, so this server cannot open them. On your Mac:"</p>
            <ol>
                <li>"Copy the folder "<code>{format!("{dir}/{name}")}</code>" from the server"</li>
                <li>"Run "<code>{format!("deploy/restore.sh {name} restored")}</code></li>
            </ol>
            <p class="muted">"It then lists the command for each company, so you can bring back one clinic without touching the others."</p>
        </div>
    }
}

// ---------------------------------------------------------------- server

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Use {
    used: i64,
    total: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Database {
    version: String,
    databases: i64,
    size: Option<i64>,
    connections: Option<i64>,
    most_connections: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Waiting {
    whatsapp: i64,
    email: i64,
    oldest: Option<i64>,
    last_file: Option<i64>,
    unreachable: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Storage {
    label: String,
    error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Server {
    processor: Option<i64>,
    memory: Option<Use>,
    disk: Option<Use>,
    database: Database,
    version: String,
    started: Option<i64>,
    waiting: Waiting,
    storage: Vec<Storage>,
    last_backup: Option<String>,
}

const GB: i64 = 1 << 30;

fn bytes(b: i64) -> String {
    if b >= 10 * GB {
        format!("{} GB", b / GB)
    } else if b >= GB {
        format!("{}.{} GB", b / GB, b % GB * 10 / GB)
    } else {
        format!("{} MB", (b >> 20).max(1))
    }
}

/// How long ago, for something still going on: "3 days", "5 hours".
pub(crate) fn since(ms: i64) -> String {
    let m = (crate::util::now_ms() - ms).max(0) / 60_000;
    match m {
        0..=59 => count(m, "minute", "minutes"),
        60..=1439 => count(m / 60, "hour", "hours"),
        _ => count(m / 1440, "day", "days"),
    }
}

fn meter(what: &'static str, pct: Option<i64>, sub: String) -> impl IntoView {
    let p = pct.map(|p| p.clamp(0, 100));
    view! {
        <div class="kpi meter">
            {p.map(|p| view! { <div class="gauge" class:warn=(p >= 85) role="meter" aria-label=what aria-valuenow=p aria-valuemin="0" aria-valuemax="100"><i style=format!("width:{p}%")></i></div> })}
            <dt>{sub}</dt><dd>{p.map(|p| format!("{p}%")).unwrap_or_else(|| "–".into())}</dd><dt><strong>{what}</strong></dt>
        </div>
    }
}

#[component]
pub fn ServerPage(on_error: Callback<String>) -> impl IntoView {
    let data = RwSignal::new(None::<Server>);
    let error = RwSignal::new(None::<String>);
    let checked = RwSignal::new(0_i64);
    let load = move || fetch("/platform/server".into(), data, error, on_error);
    load();
    Effect::new(move |_| {
        if data.with(Option::is_some) {
            checked.set(crate::util::now_ms());
        }
    });
    let pct = |u: &Use| u.used * 100 / u.total.max(1);
    let of = |u: &Use| format!("{} of {}", bytes(u.used), bytes(u.total));
    let unknown = || "Not known on this computer".to_owned();
    view! {
        <div class="page">
            <ErrorNote error=error/>
            {move || match data.get() {
                None => loading(),
                Some(s) => {
                    let full = s.disk.as_ref().map(pct).filter(|p| *p >= 85);
                    let backup = s.last_backup.as_ref().map(|b| format!(" The last nightly backup took {}.", size_words(b))).unwrap_or_default();
                    let d = s.database.clone();
                    let used = d.connections.zip(d.most_connections).map(|(used, total)| Use { used, total });
                    let w = s.waiting.clone();
                    let queue = match w.oldest {
                        None => "None waiting".to_owned(),
                        Some(o) => format!("{} WhatsApp, {}. The oldest has waited {}.", w.whatsapp, count(w.email, "email", "emails"), since(o)),
                    };
                    let bad: Vec<String> = s.storage.iter().filter_map(|a| a.error.as_ref().map(|e| format!("{}: {e}", a.label))).collect();
                    let place = if s.storage.is_empty() { "On this server".to_owned() } else { s.storage.iter().map(|a| a.label.clone()).collect::<Vec<_>>().join(", ") };
                    let row = |name: &'static str, text: String| view! { <div class="li"><span class="grow"><strong>{name}</strong><div class="sub">{text}</div></span></div> };
                    view! {
                        <div class="spread"><span class="muted" role="status">{move || format!("Checked at {}", clock(checked.get()))}</span>
                            <button class="btn" on:click=move |_| load()>"Check again"</button></div>
                        {full.map(|p| view! { <p class="note warn" role="alert">{format!("The disk is {p}% full. Nightly backups need free space too.{backup}")}</p> })}
                        {(!w.unreachable.is_empty()).then(|| view! { <p class="note bad" role="alert">{format!("These companies' databases did not answer: {}.", w.unreachable.join(", "))}</p> })}
                        <dl class="kpis">
                            {meter("Processor", s.processor, if s.processor.is_some() { "In use now".into() } else { unknown() })}
                            {meter("Memory", s.memory.as_ref().map(pct), s.memory.as_ref().map(of).unwrap_or_else(unknown))}
                            {meter("Disk", s.disk.as_ref().map(pct), s.disk.as_ref().map(of).unwrap_or_else(unknown))}
                            {meter("Database connections", used.as_ref().map(pct), used.as_ref().map(|u| format!("{} of {}", u.used, u.total)).unwrap_or_else(unknown))}
                        </dl>
                        <div class="panel"><div class="list">
                            {row("ClinicFlow", format!("{}{}", s.version, s.started.map(|t| format!(", running for {}", since(t))).unwrap_or_default()))}
                            {row("Database", [Some(d.version), d.size.map(bytes), Some(count(d.databases, "database", "databases"))].into_iter().flatten().collect::<Vec<_>>().join(", "))}
                            {row("Messages waiting", queue)}
                            {row("File storage", format!("{place}. {}", w.last_file.map(|t| format!("Last file: {}", at(t))).unwrap_or_else(|| "No files yet".into())))}
                            {(!bad.is_empty()).then(|| view! { <div class="section"><p class="note bad">{bad.join(" ")}</p></div> })}
                        </div></div>
                    }.into_any()
                }
            }}
        </div>
    }
}

// ---------------------------------------------------------------- logs

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Line {
    at: String,
    level: String,
    text: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Lines {
    days: Vec<String>,
    day: String,
    lines: Vec<Line>,
}

#[component]
pub fn LogsPage(on_error: Callback<String>) -> impl IntoView {
    let data = RwSignal::new(None::<Lines>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let day = RwSignal::new(String::new());
    let what = RwSignal::new("problems".to_string());
    let typed = RwSignal::new(String::new());
    let find = RwSignal::new(String::new());
    let load = move || {
        let url = format!("/platform/logs?day={}&all={}&q={}", day.get_untracked(), what.get_untracked() == "all", q(&find.get_untracked()));
        fetch(url, data, error, on_error);
    };
    Effect::new(move |_| {
        day.track();
        what.track();
        find.track();
        load();
    });
    let shows = Signal::derive(|| vec![("problems".to_owned(), "Problems".to_owned()), ("all".to_owned(), "Everything".to_owned())]);
    // The newest day is what an empty choice means.
    let days = Signal::derive(move || {
        data.with(|d| {
            d.iter().flat_map(|d| d.days.iter().enumerate()).map(|(n, x)| (if n == 0 { String::new() } else { x.clone() }, day_text(x))).collect::<Vec<_>>()
        })
    });
    let download = move |_| {
        let Some(d) = data.with_untracked(|d| d.as_ref().map(|d| d.day.clone())) else { return };
        busy.set(true);
        spawn_local(async move {
            match api::post::<Data<Value>>("/platform/logs/download", json!({"day": d})).await {
                Ok(v) => api::fetch_file(v.data["url"].as_str().unwrap_or_default()),
                Err(e) => {
                    on_error.run(e.clone());
                    error.set(Some(e));
                }
            }
            busy.set(false);
        });
    };
    view! {
        <div class="page">
            <div class="panel"><div class="section">
                <div class="spread"><p class="muted">"What the server wrote down. Kept for 14 days."</p>
                    <button class="btn" disabled=move || busy.get() || data.with(|d| d.as_ref().is_none_or(|d| d.days.is_empty())) on:click=download><Icon name="payout"/>"Download day"</button></div>
                <FilterBar filters=vec![Filter::choice("Show", what, shows).usual("problems"), Filter::choice("Day", day, days)]>
                    <form class="find-row grow" on:submit=move |ev| { ev.prevent_default(); find.set(typed.get_untracked()); }>
                        <input class="input grow" type="search" placeholder="Words, a company or a request number" aria-label="Search the log" prop:value=move || typed.get()
                            on:input=move |ev| { let v = event_target_value(&ev); if v.is_empty() { find.set(String::new()); } typed.set(v); }/>
                        <button class="btn" type="submit">"Search"</button>
                    </form>
                </FilterBar>
                <ErrorNote error=error/>
            </div>
            {move || match data.get() {
                None => loading(),
                Some(d) if d.lines.is_empty() => view! { <Empty title=if what.get_untracked() == "all" { "Nothing found" } else { "No problems found" }/> }.into_any(),
                Some(d) => {
                    let most = d.lines.len() == 300;
                    view! { <div class="list">{d.lines.into_iter().map(|l| {
                        let tone = match l.level.as_str() { "ERROR" => "bad", "WARN" => "warn", _ => "plain" };
                        let word = match l.level.as_str() { "ERROR" => "Error", "WARN" => "Warning", _ => "Note" };
                        let when = js_sys::Date::parse(&l.at);
                        view! { <div class="li logline"><span class="mono small">{clock(when as i64)}</span><Badge tone=tone>{word}</Badge><pre class="log grow">{l.text}</pre></div> }
                    }).collect_view()}</div>
                    {most.then(|| view! { <p class="section muted">"The 300 newest. Search, or download the day, for more."</p> })} }.into_any()
                }
            }}
            </div>
        </div>
    }
}

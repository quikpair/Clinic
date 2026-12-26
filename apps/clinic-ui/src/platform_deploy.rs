//! Super admin › Deployment (mock-up docs/mockups/super-admin-deployment.html): what is live, what is new on GitHub,
//! put it live, or go back. The server does the work (deploy/deploy.sh); this page asks and follows.

use crate::api::{self, Data, q};
use crate::pages::settings::loading;
use crate::platform_ops::{at, count, fetch, since};
use clinicflow_ui_kit::{Badge, Empty, ErrorNote};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Step {
    key: String,
    state: String,
    started: i64,
    ended: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Run {
    id: String,
    action: String,
    state: String,
    by: String,
    from: String,
    to: String,
    subject: String,
    started: i64,
    ended: i64,
    error: String,
    steps: Vec<Step>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Commit {
    sha: String,
    at: i64,
    subject: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct GitHub {
    checked: i64,
    branch: String,
    head: String,
    known: bool,
    new: i64,
    commits: Vec<Commit>,
    migrations: Vec<String>,
    tags: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
struct Deploy {
    set_up: bool,
    live: String,
    started: Option<i64>,
    waiting: bool,
    run: Option<Run>,
    log: Vec<String>,
    github: Option<GitHub>,
    releases: Vec<String>,
    history: Vec<Run>,
}

impl Deploy {
    fn active(&self) -> bool {
        self.waiting || self.run.as_ref().is_some_and(|r| r.state == "running")
    }
}

/// "manual-2026-12-25-70b46d0" → "70b46d0"
fn short(release: &str) -> String {
    match release.rsplit_once('-') {
        Some((_, sha)) if sha.len() == 7 => sha.to_owned(),
        _ if release.is_empty() => "–".into(),
        _ => release.to_owned(),
    }
}

fn step_name(key: &str) -> &'static str {
    match key {
        "check" => "Look on GitHub",
        "code" => "Get the code",
        "build" => "Build",
        "backup" => "Back up",
        "restart" => "Restart",
        _ => "Work",
    }
}

/// How long something took, or has taken so far.
fn took(from: i64, to: i64) -> String {
    let s = ((if to > 0 { to } else { crate::util::now_ms() }) - from).max(0) / 1000;
    if s < 60 { format!("{s} sec") } else { format!("{} min", (s + 30) / 60) }
}

fn confirm(text: &str) -> bool {
    window().confirm_with_message(text).unwrap_or(false)
}

fn result(r: &Run, live: &str) -> impl IntoView + use<> {
    let (tone, word) = match (r.state.as_str(), r.action.as_str()) {
        ("running", _) => ("info", "Running"),
        ("failed", _) => ("bad", "Failed"),
        _ if r.to == live => ("ok", "Live"),
        (_, "back") => ("plain", "Went back"),
        _ => ("plain", "Replaced"),
    };
    view! { <Badge tone=tone>{word}</Badge> }
}

fn steps(r: &Run) -> impl IntoView + use<> {
    let list = r.steps.clone();
    view! {
        <ol class="dep-steps">{list.into_iter().map(|s| {
            let words = match s.state.as_str() {
                "running" => format!("{} so far", took(s.started, 0)),
                "done" => format!("Done in {}", took(s.started, s.ended)),
                "failed" => "Stopped here".into(),
                _ => "Waiting".into(),
            };
            view! { <li class=format!("is-{}", s.state)><strong>{step_name(&s.key)}</strong>{words}</li> }
        }).collect_view()}</ol>
    }
}

#[component]
pub fn DeployPage(on_error: Callback<String>) -> impl IntoView {
    let data = RwSignal::new(None::<Deploy>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    // The server does not answer for a moment while it restarts.
    let away = RwSignal::new(false);
    let version = RwSignal::new(String::new());
    let open = RwSignal::new(None::<String>);
    // Kept here, because the panel is drawn again at every look.
    let log_open = RwSignal::new(false);
    let old_log = RwSignal::new(None::<Vec<String>>);
    // This page was made by the version that was live when it opened.
    let mine = RwSignal::new(None::<String>);
    fetch("/platform/deploy".into(), data, error, on_error);
    Effect::new(move |_| {
        if let Some(d) = data.get()
            && mine.get_untracked().is_none()
        {
            mine.set(Some(d.live));
        }
    });
    let follow = move || {
        spawn_local(async move {
            match api::get::<Data<Deploy>>("/platform/deploy").await {
                Ok(d) => {
                    away.set(false);
                    data.set(Some(d.data));
                }
                Err(e) if e == api::SIGNED_OUT => on_error.run(e),
                Err(_) => away.set(true),
            }
        });
    };
    let tick = set_interval_with_handle(
        move || {
            if data.with_untracked(|d| d.as_ref().is_some_and(Deploy::active)) {
                follow();
            }
        },
        Duration::from_secs(3),
    )
    .ok();
    on_cleanup(move || {
        if let Some(t) = tick {
            t.clear();
        }
    });
    let ask = move |path: &'static str, body: Value| {
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::post::<Value>(path, body).await {
                Ok(_) => follow(),
                Err(e) => {
                    on_error.run(e.clone());
                    error.set(Some(e));
                }
            }
            busy.set(false);
        });
    };
    let see = move |id: String| {
        if open.get_untracked().as_ref() == Some(&id) {
            open.set(None);
            return;
        }
        old_log.set(None);
        open.set(Some(id.clone()));
        spawn_local(async move {
            let r = api::get::<Data<Vec<String>>>(&format!("/platform/deploy/log?id={}", q(&id))).await;
            if open.get_untracked().as_ref() == Some(&id) {
                old_log.set(Some(r.map(|d| d.data).unwrap_or_default()));
            }
        });
    };
    let stop = move || busy.get() || data.with(|d| d.as_ref().is_none_or(Deploy::active));

    let running = move |d: &Deploy| {
        let r = d.run.clone();
        let log = d.log.clone();
        let waiting = d.waiting;
        let shown = d.active() || r.as_ref().is_some_and(|r| r.state == "failed");
        shown.then(|| {
            let r = r.filter(|_| !waiting);
            let title = match r.as_ref().map(|r| (r.action.as_str(), r.state.as_str())) {
                None => "Starting".to_owned(),
                Some(("check", "running")) => "Looking on GitHub".into(),
                Some(("check", _)) => "GitHub could not be checked".into(),
                Some(("back", "running")) => "Going back".into(),
                Some((_, "running")) => "Deploying".into(),
                Some(("back", _)) => "Going back did not work".into(),
                Some(_) => "The last deployment stopped".into(),
            };
            let sub = r
                .as_ref()
                .map(|r| format!("{} Started by {}, {}.", if r.subject.is_empty() { String::new() } else { format!("{}.", r.subject) }, r.by, at(r.started)));
            view! {
                <div class="panel"><div class="section">
                    <div><span class="section-title">{title}</span><p class="muted">{sub}</p></div>
                    {r.map(|r| view! {
                        {(!r.error.is_empty()).then(|| view! { <p class="note bad" role="alert">{r.error.clone()}</p> })}
                        {(r.action != "check").then(|| steps(&r))}
                    })}
                    {move || away.get().then(|| view! { <p class="note" role="status">"The server is restarting. This page carries on by itself."</p> })}
                    {(!log.is_empty()).then(|| view! { <details prop:open=log_open.get_untracked() on:toggle=move |ev| log_open.set(event_target::<leptos::web_sys::HtmlDetailsElement>(&ev).open())>
                        <summary>"Details"</summary><div class="dep-log"><pre class="log">{log.join("\n")}</pre></div></details> })}
                </div></div>
            }
        })
    };

    let github = move |d: &Deploy| {
        let live = short(&d.live);
        match d.github.clone() {
            None => view! { <p class="muted">"Not checked yet. Press Check GitHub to see what is new."</p> }.into_any(),
            Some(g) => {
                let current = g.known && g.new == 0 || g.head == live;
                let (head, branch) = (g.head.clone(), g.branch.clone());
                let tables = g.migrations.len();
                let line = if current {
                    "The newest version is live.".to_owned()
                } else if g.known {
                    format!("{} since the live version.", count(g.new, "change", "changes"))
                } else {
                    "The live version is not on GitHub, so the latest changes are listed.".into()
                };
                let go = move |_| {
                    let v = version.get_untracked();
                    let what = if v.is_empty() { format!("the newest version ({head})") } else { v.clone() };
                    if confirm(&format!("Put {what} live? Every clinic gets it. The build takes a while, then ClinicFlow restarts, which takes a few seconds."))
                    {
                        ask("/platform/deploy/start", json!({"version": v}));
                    }
                };
                view! {
                    <p class:note=current class:ok=current>{line}</p>
                    {(!current && !g.commits.is_empty()).then(|| view! { <ul class="dep-new">{g.commits.iter().take(12).map(|c| view! { <li><span>{c.subject.clone()}</span><span class="muted small">{at(c.at)}</span></li> }).collect_view()}</ul> })}
                    {(tables > 0).then(|| view! { <p class="muted">{format!("Includes {}, made after a backup when the server restarts.", count(tables as i64, "database change", "database changes"))}</p> })}
                    <div class="toolbar">
                        <select class="input" aria-label="Version" on:change=move |ev| version.set(event_target_value(&ev))>
                            <option value="">{format!("Newest on {branch}")}</option>
                            {g.tags.into_iter().map(|t| { let on = version.get_untracked() == t; view! { <option value=t.clone() selected=on>{t.clone()}</option> } }).collect_view()}
                        </select>
                        <button class="btn primary" disabled=move || stop() || (current && version.get().is_empty()) on:click=go>"Deploy"</button>
                    </div>
                }
                .into_any()
            }
        }
    };

    let back = move |d: &Deploy| {
        let list = d.releases.clone();
        view! {
            <div class="panel"><div class="section">
                <div><span class="section-title">"Go back"</span><p class="muted">"Puts an earlier version live in under a minute. What clinics have entered since then stays."</p></div>
            </div>
            {if list.is_empty() { view! { <Empty title="No earlier version on the server"/> }.into_any() } else { view! { <div class="list">{list.into_iter().map(|r| {
                let name = r.clone();
                let go = move |_| if confirm(&format!("Go back to {name}? Every clinic gets that version.")) { ask("/platform/deploy/back", json!({"release": name})) };
                view! { <div class="li"><span class="grow"><strong class="mono">{short(&r)}</strong><div class="sub">{r.clone()}</div></span><button class="btn small" disabled=stop on:click=go>"Go back"</button></div> }
            }).collect_view()}</div> }.into_any() }}
            </div>
        }
    };

    let past = move |d: &Deploy| {
        let live = d.live.clone();
        let list = d.history.clone();
        view! {
            <div class="panel" style="--cols:170px minmax(0,1fr) 150px 80px 110px 90px;--cols-m:150px minmax(0,1fr) 110px 90px">
                <div class="section"><span class="section-title">"Past deployments"</span></div>
                {if list.is_empty() { view! { <Empty title="None yet"/> }.into_any() } else { view! {
                    <div class="thead" aria-hidden="true"><span>"When"</span><span>"Version"</span><span class="lg">"By"</span><span class="lg">"Took"</span><span>"Result"</span><span></span></div>
                    <div class="list">{list.into_iter().map(|r| {
                        let (id, id2) = (r.id.clone(), r.id.clone());
                        let shown = Memo::new(move |_| open.get().as_ref() == Some(&id));
                        view! {
                            <div class="li trow">
                                <span class="grow"><strong>{at(r.started)}</strong><div class="sub side">{format!("{} to {}, {}", short(&r.from), short(&r.to), r.by)}</div></span>
                                <span class="x">{format!("{} to {}", short(&r.from), short(&r.to))}{(!r.error.is_empty()).then(|| view! { <div class="sub">{r.error.clone()}</div> })}</span>
                                <span class="x lg">{r.by.clone()}</span>
                                <span class="x lg">{took(r.started, r.ended)}</span>
                                {result(&r, &live)}
                                <button class="btn small" aria-expanded=move || shown.get().to_string() on:click=move |_| see(id2.clone())>"Details"</button>
                            </div>
                            {move || shown.get().then(|| match old_log.get() {
                                None => loading(),
                                Some(l) => view! { <div class="section"><div class="dep-log tall"><pre class="log">{if l.is_empty() { "The details are no longer kept.".into() } else { l.join("\n") }}</pre></div></div> }.into_any(),
                            })}
                        }
                    }).collect_view()}</div> }.into_any() }}
            </div>
        }
    };

    view! {
        <div class="page">
            <ErrorNote error=error/>
            {move || data.get().zip(mine.get()).filter(|(d, m)| d.live != *m).map(|_| view! {
                <p class="note ok spread" role="status"><span>"A different version is live now. Open it to use it; you sign in again."</span><button class="btn small" on:click=move |_| { let _ = window().location().reload(); }>"Open it"</button></p>
            })}
            {move || match data.get() {
                None => loading(),
                Some(d) if !d.set_up => view! { <div class="panel"><Empty title="Deployment is not set up on this server" hint="It needs a one-time setup on the ClinicFlow server: deploy/README.md, Deployment."/></div> }.into_any(),
                Some(d) => view! {
                    {running(&d)}
                    <div class="two-up">
                        <div class="panel"><div class="section">
                            <div class="spread"><span class="section-title">"New on GitHub"</span>
                                <button class="btn" disabled=stop on:click=move |_| ask("/platform/deploy/check", json!({}))>"Check GitHub"</button></div>
                            {github(&d)}
                            {d.github.as_ref().map(|g| view! { <p class="muted small">{format!("Last checked: {}", at(g.checked))}</p> })}
                        </div></div>
                        <div class="panel"><div class="section">
                            <span class="section-title">"Live now"</span>
                            <dl class="facts"><dt>"Version"</dt><dd class="mono">{short(&d.live)}</dd><dt>"Release"</dt><dd>{d.live.clone()}</dd>
                                {d.started.map(|t| view! { <dt>"Running for"</dt><dd>{since(t)}</dd> })}</dl>
                        </div></div>
                        {back(&d)}
                    </div>
                    {past(&d)}
                }.into_any(),
            }}
        </div>
    }
}

//! Cloud sync (admins; mock-up docs/mockups/cloud-sync.html). On a clinic PC: is it in step with ClinicFlow online,
//! its PC code, patient numbers left, and rows that need a person. Online: the PCs connected to the company.

use crate::api;
use crate::util::ago_text;
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, Icon};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Default, Deserialize)]
struct Issue {
    id: String,
    table_name: String,
    row_key: String,
    problem: String,
    at: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Status {
    connected: bool,
    cloud: Option<String>,
    code: Option<String>,
    last_ok_at: Option<i64>,
    error: Option<String>,
    error_at: Option<i64>,
    mrn_left: Option<i64>,
    every_seconds: i64,
    #[serde(default)]
    issues: Vec<Issue>,
    #[serde(default)]
    removed: bool,
}

#[derive(Clone, Debug, Deserialize)]
struct Pc {
    id: String,
    code: String,
    name: String,
    status: String,
    last_seen_at: Option<i64>,
}

#[derive(Deserialize)]
struct Data<T> {
    data: T,
}

#[component]
pub fn CloudSync() -> impl IntoView {
    let status = RwSignal::new(None::<Status>);
    let error = RwSignal::new(None::<String>);
    let load = move || {
        spawn_local(async move {
            match api::get::<Status>("/sync/status").await {
                Ok(s) => status.set(Some(s)),
                Err(e) => error.set(Some(e)),
            }
        })
    };
    load();
    let tick = set_interval_with_handle(load, std::time::Duration::from_secs(10)).ok();
    on_cleanup(move || {
        if let Some(t) = tick {
            t.clear();
        }
    });
    view! {
        <div class="page">
            <ErrorNote error=error/>
            {move || match status.get() {
                None => view! { <p class="muted">"Loading…"</p> }.into_any(),
                Some(s) if s.connected => view! { <OnThisPc s=s status=status/> }.into_any(),
                Some(_) => view! { <ConnectedPcs/> }.into_any(),
            }}
        </div>
    }
}

#[component]
fn OnThisPc(s: Status, status: RwSignal<Option<Status>>) -> impl IntoView {
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let sync_now = move |_| {
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::post::<Status>("/sync/now", json!({})).await {
                Ok(s) => status.set(Some(s)),
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };
    // In step: the last good round is newer than the last failure.
    let failing = s.error.is_some() && s.error_at.unwrap_or(0) >= s.last_ok_at.unwrap_or(0);
    let (tone, word) = if failing { ("warn", "Not in step") } else { ("ok", "In step") };
    let last = s.last_ok_at.map(|t| format!("Last synced {}", ago_text(t))).unwrap_or_else(|| "Not synced yet".into());
    let code = s.code.clone().unwrap_or_default();
    let mrn = match s.mrn_left {
        Some(0) => "None left. New patients get numbers with this PC's code until it is back online.".to_owned(),
        Some(n) => format!("{n} reserved for this PC"),
        None => String::new(),
    };
    let issues = s.issues.clone();
    view! {
        <div class="panel">
            <div class="section">
                <div class="spread">
                    <span><Badge tone=tone>{word}</Badge>" "<span class="muted">{format!("{last}, checks every {} seconds", s.every_seconds)}</span></span>
                    <button class="btn primary" on:click=sync_now disabled=move || busy.get()>
                        <Icon name="activity"/>{move || if busy.get() { "Syncing…" } else { "Sync now" }}
                    </button>
                </div>
                {failing.then(|| view! { <p class="note bad">{s.error.clone().unwrap_or_default()}</p> })}
                <ErrorNote error=error/>
            </div>
            <div class="section">
                <dl class="facts">
                    <dt>"ClinicFlow online"</dt><dd>{s.cloud.clone().unwrap_or_default()}</dd>
                    <dt>"This PC"</dt><dd>{format!("{code} — numbers made here carry it, e.g. bills …/{code}/00042")}</dd>
                    <dt>"Patient numbers"</dt><dd>{mrn}</dd>
                </dl>
            </div>
        </div>
        {s.removed.then(|| view! { <Reconnect status=status/> })}
        <div class="panel">
            <div class="section">
                <div class="section-title">{format!("Needs a person ({})", issues.len())}</div>
                {if issues.is_empty() {
                    view! { <Empty title="Nothing to look at" hint="When the same thing is made here and online while apart, it shows here."/> }.into_any()
                } else {
                    view! {
                        <div class="list">
                            {issues.into_iter().map(|i| {
                                let id = i.id.clone();
                                view! {
                                    <div class="li">
                                        <span class="grow">
                                            <strong>{format!("{} {}", i.table_name.replace('_', " "), i.row_key)}</strong>
                                            <div class="sub">{format!("{}, {}", i.problem, ago_text(i.at))}</div>
                                        </span>
                                        <button class="btn" on:click=move |_| {
                                            let id = id.clone();
                                            spawn_local(async move {
                                                if api::post::<Value>(&format!("/sync/issues/{id}/done"), json!({})).await.is_ok()
                                                    && let Ok(s) = api::get::<Status>("/sync/status").await
                                                {
                                                    status.set(Some(s));
                                                }
                                            });
                                        }>"Done"</button>
                                    </div>
                                }
                            }).collect_view()}
                        </div>
                    }.into_any()
                }}
            </div>
        </div>
    }
}

/// The PC's access was removed online: an admin signs in there again. Nothing on the PC is lost.
#[component]
fn Reconnect(status: RwSignal<Option<Status>>) -> impl IntoView {
    use super::settings::{text, text_with};
    let form = RwSignal::new(json!({}));
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let go = move |_| {
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::post::<Status>("/sync/reconnect", form.get_untracked()).await {
                Ok(s) => status.set(Some(s)),
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };
    view! {
        <div class="panel"><div class="section">
            <div class="section-title">"Connect this PC again"</div>
            <p class="muted">"Sign in as an admin of this clinic in ClinicFlow online. Everything on this PC stays and is sent."</p>
            <ErrorNote error=error/>
            <div class="fields">
                {text("Email", form, "email")}
                {text_with("Password", form, "password", "password", "", Signal::derive(|| false))}
                {text("Code from your app, if you use one", form, "code")}
            </div>
            <button class="btn primary" disabled=move || busy.get() on:click=go>{move || if busy.get() { "Connecting…" } else { "Connect again" }}</button>
        </div></div>
    }
}

#[component]
fn ConnectedPcs() -> impl IntoView {
    let list = RwSignal::new(None::<Vec<Pc>>);
    let error = RwSignal::new(None::<String>);
    let load = move || {
        spawn_local(async move {
            match api::get::<Data<Vec<Pc>>>("/sync/pcs").await {
                Ok(d) => list.set(Some(d.data)),
                Err(e) => error.set(Some(e)),
            }
        })
    };
    load();
    view! {
        <ErrorNote error=error/>
        <div class="panel">
            <div class="section">
                <div class="section-title">"Clinic PCs connected to this account"</div>
                <p class="muted">"A PC with the ClinicFlow app keeps working without internet and syncs with this account by itself. Connect one from the app's first screen."</p>
            </div>
            {move || {
                let Some(pcs) = list.get() else { return view! { <p class="section muted">"Loading…"</p> }.into_any() };
                if pcs.is_empty() {
                    return view! { <Empty title="No PCs connected" hint="Install the ClinicFlow app on the clinic PC and choose Connect to ClinicFlow online."/> }.into_any();
                }
                view! {
                    <div class="list">
                        {pcs.into_iter().map(|pc| {
                            let id = pc.id.clone();
                            let active = pc.status == "active";
                            let seen = pc.last_seen_at.map(|t| format!("Seen {}", ago_text(t))).unwrap_or_else(|| "Not seen yet".into());
                            view! {
                                <div class="li">
                                    <span class="grow">
                                        <strong>{format!("{}, {}", pc.code, pc.name)}</strong>
                                        <div class="sub">{seen}</div>
                                    </span>
                                    {if active {
                                        view! {
                                            <button class="btn danger" on:click=move |_| {
                                                let id = id.clone();
                                                spawn_local(async move {
                                                    if api::post::<Value>(&format!("/sync/pcs/{id}/disconnect"), json!({})).await.is_ok() {
                                                        load();
                                                    }
                                                });
                                            }>"Disconnect"</button>
                                        }.into_any()
                                    } else {
                                        view! { <Badge tone="warn">"Disconnected"</Badge> }.into_any()
                                    }}
                                </div>
                            }
                        }).collect_view()}
                    </div>
                }.into_any()
            }}
        </div>
    }
}

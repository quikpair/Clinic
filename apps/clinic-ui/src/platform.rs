//! Super admin (doc 18), at `/platform`: its own sign-in and navigation. Companies, where their data lives (the
//! common database or their own), moving a company to its own database, and the activity trail.

use crate::api::{self, Data};
use crate::util::ago_text;
use clinicflow_ui_kit::{Badge, CSS, Empty, ErrorNote, Icon, Logo, initials};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize)]
struct Admin {
    id: String,
    name: String,
    email: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
struct Places {
    shared: bool,
    our_server: bool,
}

#[derive(Clone, Debug, Deserialize)]
struct Me {
    admin: Admin,
    places: Places,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
enum Login {
    In { token: String },
    Code { two_step: String },
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Company {
    id: String,
    slug: String,
    name: String,
    modules: String,
    status: String,
    database_kind: String,
    schema_name: Option<String>,
    database_label: Option<String>,
    old_schema_name: Option<String>,
    last_error: Option<String>,
    created_at: i64,
    moved_at: Option<i64>,
}

impl Company {
    fn place(&self) -> &'static str {
        if self.database_kind == "shared" { "Common database" } else { "Own database" }
    }
    fn label(&self) -> String {
        self.database_label.clone().unwrap_or_default()
    }
}

#[derive(Clone, Debug, Deserialize)]
struct Overview {
    #[serde(default)]
    backup_warning: Option<String>,
    companies: i64,
    in_common: i64,
    in_own: i64,
    paused: i64,
    common_database: Option<String>,
    our_server: Option<String>,
    control_database: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Module {
    pub key: String,
    pub label: String,
}

#[derive(Clone, Debug, Deserialize)]
struct AuditRow {
    admin_name: Option<String>,
    action: String,
    detail: Option<String>,
    at: i64,
}

#[derive(Clone, Debug, Deserialize)]
struct CompanyDetail {
    data: Company,
    audit: Vec<AuditRow>,
    subscription: crate::pages::plan::Subscription,
    bills: Vec<crate::pages::plan::Bill>,
    usage: Option<crate::pages::plan::Usage>,
    people: Vec<crate::platform_plans::Person>,
    #[serde(default)]
    pcs: Vec<Pc>,
}

/// A clinic PC of the company.
#[derive(Clone, Debug, Deserialize)]
struct Pc {
    code: String,
    name: String,
    status: String,
    last_seen_at: Option<i64>,
}

#[derive(Clone, Debug, Deserialize)]
struct DbCheck {
    ok: bool,
    message: String,
}

#[derive(Clone, PartialEq)]
enum View {
    Overview,
    Companies,
    New,
    Company(String),
    Plans,
    Storage,
    Deploy,
    Backups,
    Server,
    Logs,
    Activity,
    Admins,
}

#[derive(Clone, Copy)]
struct Pf {
    me: RwSignal<Option<Me>>,
    view: RwSignal<View>,
}

impl Pf {
    fn check(&self, e: &str) {
        if e == api::SIGNED_OUT {
            api::set_token(None);
            self.me.set(None);
        }
    }
}

fn status_badge(status: &str) -> impl IntoView + use<> {
    let (tone, text) = match status {
        "active" => ("ok", "Active"),
        "paused" => ("bad", "Paused"),
        "moving" => ("warn", "Moving"),
        _ => ("warn", "Setting up"),
    };
    view! { <Badge tone=tone>{text}</Badge> }
}

fn action_text(a: &str) -> &'static str {
    match a {
        "login" => "Signed in",
        "admin.add" => "Added a super admin",
        "admin.off" => "Switched a super admin off",
        "admin.on" => "Switched a super admin on",
        "admin.two_step.on" => "Turned two-step sign-in on",
        "admin.two_step.off" => "Turned two-step sign-in off",
        "admin.password" => "Changed the password",
        "company.create" => "Created the company",
        "company.pause" => "Paused",
        "company.resume" => "Resumed",
        "company.modules" => "Changed modules",
        "company.move.start" => "Started moving to its own database",
        "company.move.done" => "Moved to its own database",
        "company.move.failed" => "Move failed",
        "company.remove_old_copy" => "Removed the old copy",
        "company.help" => "Opened the company to help",
        "plan.save" => "Saved a plan",
        "plan.set" => "Put the company on a plan",
        "plan.next" => "Chose the plan for next month",
        "plan.waits" => "Next plan waits: too much in use",
        "plan.change_requested" => "Asked to change plan",
        "addon.save" => "Saved an add-on",
        "addon.add" => "Added an add-on",
        "addon.remove" => "Removed an add-on",
        "backup.now" => "Started a backup",
        "deploy.start" => "Started a deployment",
        "deploy.back" => "Went back to an earlier version",
        "logs.download" => "Downloaded a day of the log",
        "bill.paid" => "Bill paid",
        "bill.cancelled" => "Cancelled a bill",
        "storage.save" => "Saved a storage account",
        "storage.on" => "Switched a storage account on",
        "storage.off" => "Switched a storage account off",
        "storage.remove" => "Removed a storage account",
        _ => "Changed",
    }
}

fn confirm(text: &str) -> bool {
    window().confirm_with_message(text).unwrap_or(false)
}

#[component]
pub fn PlatformApp() -> impl IntoView {
    let pf = Pf { me: RwSignal::new(None), view: RwSignal::new(View::Overview) };
    provide_context(pf);
    let resuming = RwSignal::new(api::resume());
    view! {
        <style>{CSS}</style>
        <div class="app">
            {move || match pf.me.get() {
                None if resuming.get() => view! { <crate::app::Resume path="/platform/me" resuming=resuming signed_in=pf.me/> }.into_any(),
                None => view! { <SignIn/> }.into_any(),
                Some(me) => view! { <Shell me=me/> }.into_any(),
            }}
        </div>
    }
}

#[component]
fn SignIn() -> impl IntoView {
    let pf = expect_context::<Pf>();
    let email = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    // Set once the password was right and a code from the phone is needed.
    let ticket = RwSignal::new(None::<String>);
    let code = RwSignal::new(String::new());
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get() {
            return;
        }
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let (path, body) = match ticket.get_untracked() {
                Some(t) => ("/platform/login/code", json!({"ticket": t, "code": code.get_untracked()})),
                None => ("/platform/login", json!({"email": email.get_untracked(), "password": password.get_untracked()})),
            };
            match api::post::<Login>(path, body).await {
                Ok(Login::Code { two_step }) => ticket.set(Some(two_step)),
                Ok(Login::In { token }) => {
                    api::set_token(Some(token));
                    match api::get::<Me>("/platform/me").await {
                        Ok(me) => pf.me.set(Some(me)),
                        Err(e) => error.set(Some(e)),
                    }
                }
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };
    view! {
        <div class="signin">
            <div class="signin-art">
                <div class="brand"><Logo/>"ClinicFlow"</div>
                <div>
                    <h2>"Super admin"</h2>
                    <p>"Companies, where their data lives, and moving a company to its own database."</p>
                </div>
            </div>
            <div class="signin-form">
                <Show when=move || ticket.get().is_some()>
                    <form on:submit=submit>
                        <h1>"Enter the code"</h1>
                        <div class="field">
                            <label for="pf-code">"Code from your authenticator app"</label>
                            <input id="pf-code" class="input" autocomplete="one-time-code" inputmode="numeric" autofocus required prop:value=move || code.get() on:input=move |ev| code.set(event_target_value(&ev))/>
                            <span class="hint">"Lost your phone? Use one of your saved codes, or ask another super admin."</span>
                        </div>
                        <ErrorNote error=error/>
                        <button class="btn primary wide" type="submit" disabled=move || busy.get()>"Sign in"</button>
                        <button class="btn ghost small" type="button" on:click=move |_| { error.set(None); code.set(String::new()); ticket.set(None) }>"Back"</button>
                    </form>
                </Show>
                <form on:submit=submit hidden=move || ticket.get().is_some()>
                    <h1>"Super admin sign in"</h1>
                    <div class="field">
                        <label for="pf-email">"Email"</label>
                        <input id="pf-email" class="input" type="email" autocomplete="username" required prop:value=move || email.get() on:input=move |ev| email.set(event_target_value(&ev))/>
                    </div>
                    <div class="field">
                        <label for="pf-password">"Password"</label>
                        <input id="pf-password" class="input" type="password" autocomplete="current-password" required prop:value=move || password.get() on:input=move |ev| password.set(event_target_value(&ev))/>
                    </div>
                    <ErrorNote error=error/>
                    <button class="btn primary wide" type="submit" disabled=move || busy.get()>
                        {move || if busy.get() { "Signing in…" } else { "Sign in" }}
                    </button>
                    <a class="btn ghost small" href="/">"Clinic staff sign in"</a>
                </form>
            </div>
        </div>
    }
}

#[component]
fn Shell(me: Me) -> impl IntoView {
    let pf = expect_context::<Pf>();
    let view = pf.view;
    let places = me.places;
    let sign_out = move |_| {
        spawn_local(async move {
            let _ = api::post::<Value>("/platform/logout", json!({})).await;
            api::set_token(None);
            pf.me.set(None);
        })
    };
    let tabs: [(View, &'static str, &'static str); 10] = [
        (View::Overview, "Overview", "overview"),
        (View::Companies, "Companies", "companies"),
        (View::Plans, "Plans", "billing"),
        (View::Storage, "File storage", "stock"),
        (View::Deploy, "Deployment", "deploy"),
        (View::Backups, "Backups", "database"),
        (View::Server, "Server", "server"),
        (View::Logs, "Logs", "log"),
        (View::Activity, "Activity", "activity"),
        (View::Admins, "Super admins", "user"),
    ];
    // A refresh comes back to the same page; an open company goes back to the list.
    if let Some(l) = api::last_page()
        && let Some((v, ..)) = tabs.iter().find(|(_, label, _)| *label == l)
    {
        view.set(v.clone());
    }
    {
        let tabs = tabs.clone();
        Effect::new(move |_| {
            let cur = match view.get() {
                View::New | View::Company(_) => View::Companies,
                v => v,
            };
            if let Some((_, label, _)) = tabs.iter().find(|(v, ..)| *v == cur) {
                api::keep_page(label);
            }
        });
    }
    let nav = move || {
        tabs.iter()
            .cloned()
            .map(|(v, label, icon)| {
                let on = {
                    let v = v.clone();
                    move || {
                        let cur = view.get();
                        cur == v || (v == View::Companies && matches!(cur, View::New | View::Company(_)))
                    }
                };
                let on2 = on.clone();
                view! {
                    <button class="nav" class:on=on aria-current=move || on2().then_some("page") on:click=move |_| view.set(v.clone())>
                        <Icon name=icon/>
                        <span>{label}</span>
                    </button>
                }
            })
            .collect_view()
    };
    let title = move || match view.get() {
        View::Overview => "Overview",
        View::Companies => "Companies",
        View::New => "New company",
        View::Company(_) => "Company",
        View::Plans => "Plans and bills",
        View::Storage => "File storage",
        View::Deploy => "Deployment",
        View::Backups => "Backups",
        View::Server => "Server",
        View::Logs => "Logs",
        View::Activity => "Activity",
        View::Admins => "Super admins",
    };
    let who = format!("{} ({})", me.admin.name, me.admin.email);
    let my_id = me.admin.id.clone();
    view! {
        <div class="shell pf">
            <nav class="rail" aria-label="Super admin">
                <div class="rail-brand"><Logo/><span>"ClinicFlow"</span></div>
                <div class="rail-list">{nav()}</div>
                <div class="rail-end">
                    <span class="me" title=who><span class="avatar">{initials(&me.admin.name)}</span>
                        <span class="me-who"><b class="clip">{me.admin.name.clone()}</b><span class="clip">"Super admin"</span></span></span>
                    <button class="nav" on:click=sign_out>
                        <Icon name="logout"/>
                        <span>"Sign out"</span>
                    </button>
                </div>
            </nav>
            <header class="top">
                <div class="top-title">
                    <h1>{title}</h1>
                    <div class="top-sub"><span>"Super admin"</span></div>
                </div>
                <button class="btn icon signout" aria-label="Sign out" on:click=sign_out><Icon name="logout"/></button>
            </header>
            <main class="content">
                {move || match view.get() {
                    View::Overview => view! { <OverviewPage/> }.into_any(),
                    View::Companies => view! { <Companies/> }.into_any(),
                    View::New => view! { <NewCompany places=places/> }.into_any(),
                    View::Company(id) => view! { <CompanyPage id=id places=places/> }.into_any(),
                    View::Plans => view! { <crate::platform_plans::PlansPage on_error=Callback::new(move |e: String| pf.check(&e))/> }.into_any(),
                    View::Storage => view! { <crate::platform_storage::StoragePage on_error=Callback::new(move |e: String| pf.check(&e))/> }.into_any(),
                    View::Deploy => view! { <crate::platform_deploy::DeployPage on_error=Callback::new(move |e: String| pf.check(&e))/> }.into_any(),
                    View::Backups => view! { <crate::platform_ops::BackupsPage on_error=Callback::new(move |e: String| pf.check(&e))/> }.into_any(),
                    View::Server => view! { <crate::platform_ops::ServerPage on_error=Callback::new(move |e: String| pf.check(&e))/> }.into_any(),
                    View::Logs => view! { <crate::platform_ops::LogsPage on_error=Callback::new(move |e: String| pf.check(&e))/> }.into_any(),
                    View::Activity => view! { <Activity/> }.into_any(),
                    View::Admins => view! { <Admins me=my_id.clone()/> }.into_any(),
                }}
            </main>
            <nav class="tabs-bottom" aria-label="Super admin">{nav()}</nav>
        </div>
    }
}

#[component]
fn OverviewPage() -> impl IntoView {
    let pf = expect_context::<Pf>();
    let data = RwSignal::new(None::<Overview>);
    let error = RwSignal::new(None::<String>);
    spawn_local(async move {
        match api::get::<Data<Overview>>("/platform/overview").await {
            Ok(d) => data.set(Some(d.data)),
            Err(e) => {
                pf.check(&e);
                error.set(Some(e));
            }
        }
    });
    view! {
        <div class="page">
            <ErrorNote error=error/>
            {move || data.get().map(|o| {
                let common = o.common_database.clone().unwrap_or_else(|| "Not set up on this server (SHARED_DATABASE_URL)".into());
                let ours = o.our_server.clone().unwrap_or_else(|| "Not set up on this server (TENANT_DATABASE_SERVER)".into());
                view! {
                    {o.backup_warning.clone().map(|w| view! { <div class="note bad spread" role="alert"><span>{w}</span><button class="btn small" on:click=move |_| pf.view.set(View::Backups)>"See backups"</button></div> })}
                    <dl class="kpis">
                        <div class="kpi"><dt>"Companies"</dt><dd>{o.companies}</dd></div>
                        <div class="kpi"><dt>"In the common database"</dt><dd>{o.in_common}</dd></div>
                        <div class="kpi"><dt>"Own database"</dt><dd>{o.in_own}</dd></div>
                        <div class="kpi"><dt>"Paused"</dt><dd>{o.paused}</dd></div>
                    </dl>
                    <div class="panel">
                        <div class="section">
                            <div class="section-title">"Databases"</div>
                            <dl class="facts">
                                <dt>"Super admin"</dt><dd>{o.control_database.clone()}</dd>
                                <dt>"Common database"</dt><dd>{common}</dd>
                                <dt>"Own databases"</dt><dd>{ours}</dd>
                            </dl>
                        </div>
                        <div class="section">
                            <button class="btn primary" on:click=move |_| pf.view.set(View::New)><Icon name="plus"/>"New company"</button>
                        </div>
                    </div>
                }
            })}
        </div>
    }
}

#[component]
fn Companies() -> impl IntoView {
    let pf = expect_context::<Pf>();
    let list = RwSignal::new(None::<Vec<Company>>);
    let error = RwSignal::new(None::<String>);
    let search = RwSignal::new(String::new());
    spawn_local(async move {
        match api::get::<Data<Vec<Company>>>("/platform/companies").await {
            Ok(d) => list.set(Some(d.data)),
            Err(e) => {
                pf.check(&e);
                error.set(Some(e));
            }
        }
    });
    view! {
        <div class="page">
            <div class="toolbar">
                <input class="input grow" type="search" placeholder="Search companies" aria-label="Search companies" prop:value=move || search.get() on:input=move |ev| search.set(event_target_value(&ev))/>
                <button class="btn primary" on:click=move |_| pf.view.set(View::New)><Icon name="plus"/>"New company"</button>
            </div>
            <ErrorNote error=error/>
            <div class="panel" style="--cols:minmax(240px,1.6fr) minmax(200px,2fr) minmax(150px,1fr) 120px">
                {move || {
                    let Some(all) = list.get() else { return view! { <p class="section muted">"Loading…"</p> }.into_any() };
                    let q = search.get().to_lowercase();
                    let rows: Vec<Company> = all.into_iter().filter(|c| q.is_empty() || c.name.to_lowercase().contains(&q) || c.slug.contains(&q)).collect();
                    if rows.is_empty() {
                        return view! { <Empty title="No companies yet" hint="Add the first company with New company."/> }.into_any();
                    }
                    view! {
                        <div class="thead" aria-hidden="true"><span>"Company"</span><span>"Plan and use"</span><span>"Data kept in"</span><span>"Status"</span></div>
                        <div class="list">
                            {rows.into_iter().map(|c| {
                                let id = c.id.clone();
                                let place_tone = if c.database_kind == "shared" { "info" } else { "wa" };
                                let (place, status, label) = (c.place(), c.status.clone(), c.label());
                                view! {
                                    <button class="li trow" on:click=move |_| pf.view.set(View::Company(id.clone()))>
                                        <span class="who-cell grow"><span class="avatar" aria-hidden="true">{initials(&c.name)}</span>
                                            <span class="grow"><strong>{c.name.clone()}</strong>
                                                <div class="sub">{c.slug.clone()}</div>
                                                <div class="sub side">{label.clone()}</div></span></span>
                                        <span class="x">{label}</span>
                                        <span class="x"><Badge tone=place_tone>{place}</Badge></span>
                                        {status_badge(&status)}
                                    </button>
                                }
                            }).collect_view()}
                        </div>
                    }.into_any()
                }}
            </div>
        </div>
    }
}

/// Where the data goes: common database, own database on our server, or a connection address (with Check).
#[component]
fn PlaceChoice(places: Places, kind: RwSignal<String>, url: RwSignal<String>, #[prop(default = true)] offer_shared: bool) -> impl IntoView {
    let check = RwSignal::new(None::<DbCheck>);
    let checking = RwSignal::new(false);
    let run_check = move |_| {
        checking.set(true);
        check.set(None);
        spawn_local(async move {
            let r = api::post::<Data<DbCheck>>("/platform/databases/check", json!({"url": url.get_untracked()})).await;
            check.set(Some(match r {
                Ok(d) => d.data,
                Err(e) => DbCheck { ok: false, message: e },
            }));
            checking.set(false);
        });
    };
    let option = move |key: &'static str, title: &'static str, hint: &'static str, enabled: bool| {
        view! {
            <button type="button" class="place" role="radio" class:on=move || kind.get() == key aria-checked=move || (kind.get() == key).to_string() disabled=!enabled on:click=move |_| kind.set(key.into())>
                <Icon name="database"/>
                <span><strong>{title}</strong><span class="muted">{if enabled { hint } else { "Not set up on this server" }}</span></span>
            </button>
        }
    };
    view! {
        <div class="places" role="radiogroup" aria-label="Where the data lives">
            {offer_shared.then(|| option("shared", "Common database", "With other companies, each in a schema of its own. Can be moved to its own database later.", places.shared))}
            {option("our_server", "Own database on our server", "A database just for this company, on the ClinicFlow server.", places.our_server)}
            {option("url", "Own database (Postgres or Supabase)", "The company's own PostgreSQL 15+ database. Paste its connection address.", true)}
        </div>
        <Show when=move || kind.get() == "url">
            <div class="field">
                <label for="pf-url">"Connection address"</label>
                <div class="row">
                    <input id="pf-url" class="input grow" type="password" autocomplete="off" placeholder="postgresql://user:password@host:5432/postgres" prop:value=move || url.get() on:input=move |ev| { url.set(event_target_value(&ev)); check.set(None); }/>
                    <button type="button" class="btn" disabled=move || checking.get() || url.get().trim().is_empty() on:click=run_check>{move || if checking.get() { "Checking…" } else { "Check" }}</button>
                </div>
                <span class="hint">"Supabase: use the direct connection or the session pooler (port 5432), not the transaction pooler (6543)."</span>
                {move || check.get().map(|c| view! { <p class="note" class:ok=c.ok class:bad=!c.ok role="status">{c.message}</p> })}
            </div>
        </Show>
    }
}

fn place_body(kind: &str, url: &str) -> Value {
    match kind {
        "url" => json!({"kind": "url", "url": url.trim()}),
        "our_server" => json!({"kind": "our_server"}),
        _ => json!({"kind": "shared"}),
    }
}

pub fn load_modules(into: RwSignal<Vec<Module>>) {
    spawn_local(async move {
        if let Ok(d) = api::get::<Data<Vec<Module>>>("/platform/modules").await {
            into.set(d.data);
        }
    });
}

#[component]
pub fn ModulePicker(all: RwSignal<Vec<Module>>, chosen: RwSignal<Vec<String>>) -> impl IntoView {
    view! {
        <div class="mods" role="group" aria-label="Modules">
            {move || all.get().into_iter().map(|m| {
                let (k1, k2) = (m.key.clone(), m.key.clone());
                view! {
                    <label class="check">
                        <input type="checkbox" prop:checked=move || chosen.get().contains(&k1) on:change=move |ev| {
                            let on = event_target_checked(&ev);
                            let k = k2.clone();
                            chosen.update(|c| if on { if !c.contains(&k) { c.push(k) } } else { c.retain(|x| *x != k) });
                        }/>
                        {m.label}
                    </label>
                }
            }).collect_view()}
        </div>
    }
}

#[component]
fn NewCompany(places: Places) -> impl IntoView {
    let pf = expect_context::<Pf>();
    let f = |s: &str| RwSignal::new(s.to_owned());
    let (slug, name, code, clinic_name, clinic_code) = (f(""), f(""), f(""), f(""), f(""));
    let (owner_name, owner_email, owner_password) = (f(""), f(""), f(""));
    let kind = RwSignal::new(if places.shared {
        "shared".to_owned()
    } else if places.our_server {
        "our_server".into()
    } else {
        "url".into()
    });
    let url = RwSignal::new(String::new());
    let all = RwSignal::new(Vec::<Module>::new());
    load_modules(all);
    let chosen = RwSignal::new(["booking", "reception", "billing", "pharmacy"].map(String::from).to_vec());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);

    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get() {
            return;
        }
        busy.set(true);
        error.set(None);
        let body = json!({
            "slug": slug.get_untracked().trim().to_lowercase(),
            "modules": chosen.get_untracked(),
            "place": place_body(&kind.get_untracked(), &url.get_untracked()),
            "company": {
                "name": name.get_untracked(), "code": code.get_untracked().trim().to_uppercase(),
                "clinic_name": clinic_name.get_untracked(), "clinic_code": clinic_code.get_untracked().trim().to_uppercase(),
                "owner_name": owner_name.get_untracked(), "owner_email": owner_email.get_untracked().trim(), "owner_password": owner_password.get_untracked(),
            },
        });
        spawn_local(async move {
            match api::post::<Data<Company>>("/platform/companies", body).await {
                Ok(d) => pf.view.set(View::Company(d.data.id)),
                Err(e) => {
                    pf.check(&e);
                    error.set(Some(e));
                }
            }
            busy.set(false);
        });
    };

    let input = move |id: &'static str, label: &'static str, sig: RwSignal<String>, ty: &'static str, hint: &'static str| {
        view! {
            <div class="field">
                <label for=id>{label}</label>
                <input id=id class="input" type=ty required autocomplete="off" prop:value=move || sig.get() on:input=move |ev| sig.set(event_target_value(&ev))/>
                {(!hint.is_empty()).then(|| view! { <span class="hint">{hint}</span> })}
            </div>
        }
    };

    view! {
        <form class="page narrow" on:submit=submit>
            <button type="button" class="btn ghost small" style="justify-self:start" on:click=move |_| pf.view.set(View::Companies)><Icon name="back"/>"Companies"</button>
            <div class="panel">
                <div class="section">
                    <div class="section-title">"Company"</div>
                    <div class="form2">
                        {input("pf-name", "Company name", name, "text", "")}
                        {input("pf-slug", "Account name", slug, "text", "Staff type this to sign in, e.g. alshifa")}
                        {input("pf-code", "Company code", code, "text", "2–6 capitals, used in MRNs (ASC)")}
                    </div>
                </div>
                <div class="section">
                    <div class="section-title">"First clinic"</div>
                    <div class="form2">
                        {input("pf-clinic", "Clinic name", clinic_name, "text", "")}
                        {input("pf-ccode", "Clinic code", clinic_code, "text", "2–6 capitals, used in bill numbers (PMN)")}
                    </div>
                </div>
                <div class="section">
                    <div class="section-title">"Owner login (company admin)"</div>
                    <div class="form2">
                        {input("pf-oname", "Name", owner_name, "text", "")}
                        {input("pf-oemail", "Email", owner_email, "email", "")}
                        {input("pf-opass", "Password", owner_password, "password", "At least 8 characters")}
                    </div>
                </div>
                <div class="section">
                    <div class="section-title">"Modules"</div>
                    <ModulePicker all=all chosen=chosen/>
                </div>
                <div class="section">
                    <div class="section-title">"Where its data lives"</div>
                    <PlaceChoice places=places kind=kind url=url/>
                </div>
                <div class="section">
                    <ErrorNote error=error/>
                    <button class="btn primary" type="submit" disabled=move || busy.get()>{move || if busy.get() { "Creating…" } else { "Create company" }}</button>
                </div>
            </div>
        </form>
    }
}

#[component]
fn CompanyPage(id: String, places: Places) -> impl IntoView {
    let pf = expect_context::<Pf>();
    let detail = RwSignal::new(None::<CompanyDetail>);
    let error = RwSignal::new(None::<String>);
    let done = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let all = RwSignal::new(Vec::<Module>::new());
    load_modules(all);
    let chosen = RwSignal::new(Vec::<String>::new());
    let kind = RwSignal::new(if places.our_server { "our_server".to_owned() } else { "url".into() });
    let url = RwSignal::new(String::new());
    let id = StoredValue::new(id);

    let load = move || {
        spawn_local(async move {
            match api::get::<CompanyDetail>(&format!("/platform/companies/{}", id.get_value())).await {
                Ok(d) => {
                    chosen.set(d.data.modules.split(',').filter(|m| !m.is_empty()).map(String::from).collect());
                    detail.set(Some(d));
                }
                Err(e) => {
                    pf.check(&e);
                    error.set(Some(e));
                }
            }
        })
    };
    load();

    let said = Callback::new(move |m: String| {
        done.set(Some(m));
        load();
    });
    // One action at a time; the page reloads after it.
    let act = move |path: &'static str, body: Value, ok: &'static str| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(None);
        done.set(None);
        spawn_local(async move {
            match api::post::<Data<Company>>(&format!("/platform/companies/{}/{path}", id.get_value()), body).await {
                Ok(_) => done.set(Some(ok.into())),
                Err(e) => {
                    pf.check(&e);
                    error.set(Some(e));
                }
            }
            busy.set(false);
            load();
        });
    };

    view! {
        <div class="page">
            <button class="btn ghost small" style="justify-self:start" on:click=move |_| pf.view.set(View::Companies)><Icon name="back"/>"Companies"</button>
            <ErrorNote error=error/>
            {move || done.get().map(|m| view! { <p class="note ok" role="status">{m}</p> })}
            {move || detail.get().map(|d| {
                let c = d.data.clone();
                let shared = c.database_kind == "shared";
                let paused = c.status == "paused";
                let has_old = c.old_schema_name.clone();
                let where_text = match (&c.schema_name, shared) {
                    (Some(s), true) => format!("Common database, schema {s}"),
                    _ => c.label(),
                };
                view! {
                    <div class="two-up">
                    <div class="panel">
                        <div class="section">
                            <div class="spread">
                                <div>
                                    <h2 style="margin:0">{c.name.clone()}</h2>
                                    <span class="muted">{format!("Account name: {}", c.slug)}</span>
                                </div>
                                {status_badge(&c.status)}
                            </div>
                            <dl class="facts">
                                <dt>"Data"</dt><dd>{c.place()}</dd>
                                <dt>"Where"</dt><dd>{where_text}</dd>
                                <dt>"Created"</dt><dd>{ago_text(c.created_at)}</dd>
                                {c.moved_at.map(|m| view! { <dt>"Moved"</dt><dd>{ago_text(m)}</dd> })}
                            </dl>
                            {c.last_error.clone().map(|e| view! { <p class="note bad">{format!("Last move failed: {e}")}</p> })}
                        </div>
                        <div class="section">
                            <div class="section-title">"Modules"</div>
                            <ModulePicker all=all chosen=chosen/>
                            <button class="btn" disabled=move || busy.get() on:click=move |_| act("modules", json!({"modules": chosen.get_untracked()}), "Modules saved")>"Save modules"</button>
                        </div>
                        <div class="section">
                            <div class="section-title">{if paused { "Paused: staff cannot sign in" } else { "Staff can sign in" }}</div>
                            {if paused {
                                view! { <button class="btn primary" disabled=move || busy.get() on:click=move |_| act("status", json!({"status": "active"}), "Resumed")>"Resume"</button> }.into_any()
                            } else {
                                view! { <button class="btn danger" disabled=move || busy.get() on:click=move |_| if confirm("Pause this company? Its staff will not be able to sign in.") { act("status", json!({"status": "paused"}), "Paused") }>"Pause"</button> }.into_any()
                            }}
                        </div>
                        {shared.then(|| view! {
                            <div class="section">
                                <div class="section-title">"Move to its own database"</div>
                                <p class="muted" style="margin:0">"Staff are paused for the move (usually under a minute). Every table is copied and the row counts are checked before the company switches. The copy in the common database stays until you remove it."</p>
                                <PlaceChoice places=places kind=kind url=url offer_shared=false/>
                                <button class="btn primary" disabled=move || busy.get() on:click=move |_| {
                                    if confirm("Move this company to its own database now?") {
                                        act("move", json!({"place": place_body(&kind.get_untracked(), &url.get_untracked())}), "Moved to its own database")
                                    }
                                }>{move || if busy.get() { "Moving…" } else { "Move to its own database" }}</button>
                            </div>
                        })}
                        {has_old.map(|s| view! {
                            <div class="section">
                                <div class="section-title">"Old copy in the common database"</div>
                                <p class="muted" style="margin:0">{format!("Schema {s} still holds the data from before the move. Remove it once the company works in its own database.")}</p>
                                <button class="btn danger" disabled=move || busy.get() on:click=move |_| {
                                    if confirm("Remove the old copy from the common database? This cannot be undone.") { act("remove-old-copy", json!({}), "Old copy removed") }
                                }>"Remove old copy"</button>
                            </div>
                        })}
                    </div>
                    <crate::platform_plans::CompanyPlan company=c.id.clone() sub=d.subscription.clone() modules=c.modules.clone() bills=d.bills.clone() usage=d.usage.clone() changed=said/>
                    {(!d.people.is_empty() && !paused).then(|| view! { <crate::platform_plans::OpenToHelp company=c.id.clone() people=d.people.clone() changed=said/> })}
                    {(!d.pcs.is_empty()).then(|| view! {
                        <div class="panel">
                            <div class="section"><div class="section-title">"Clinic PCs"</div></div>
                            <div class="list">{d.pcs.iter().map(|p| {
                                let quiet = p.last_seen_at.is_none_or(|t| js_sys::Date::now() as i64 - t > 86_400_000);
                                let (tone, word) = if p.status != "active" { ("", "Disconnected") } else if quiet { ("warn", "Not syncing") } else { ("ok", "Syncing") };
                                view! { <div class="li"><span class="grow"><strong>{format!("{}, {}", p.code, p.name)}</strong>
                                    <div class="sub">{p.last_seen_at.map(|t| format!("Seen {}", crate::util::ago_text(t))).unwrap_or_else(|| "Not seen yet".into())}</div></span><Badge tone=tone>{word}</Badge></div> }
                            }).collect_view()}</div>
                        </div>
                    })}
                    <div class="panel">
                        <div class="section"><div class="section-title">"Activity"</div></div>
                        <AuditList rows=d.audit.clone()/>
                    </div>
                    </div>
                }
            })}
        </div>
    }
}

#[component]
fn AuditList(rows: Vec<AuditRow>) -> impl IntoView {
    if rows.is_empty() {
        return view! { <Empty title="Nothing yet"/> }.into_any();
    }
    view! {
        <div class="list">
            {rows.into_iter().map(|a| {
                view! {
                    <div class="li">
                        <span class="grow">
                            <strong>{action_text(&a.action)}</strong>
                            <div class="sub">{a.detail.clone().filter(|d| !d.is_empty()).unwrap_or_default()}</div>
                        </span>
                        <span class="muted small">{format!("{}, {}", a.admin_name.clone().unwrap_or_else(|| "System".into()), ago_text(a.at))}</span>
                    </div>
                }
            }).collect_view()}
        </div>
    }
    .into_any()
}

#[component]
fn Activity() -> impl IntoView {
    let pf = expect_context::<Pf>();
    let rows = RwSignal::new(None::<Vec<AuditRow>>);
    let error = RwSignal::new(None::<String>);
    spawn_local(async move {
        match api::get::<Data<Vec<AuditRow>>>("/platform/audit").await {
            Ok(d) => rows.set(Some(d.data)),
            Err(e) => {
                pf.check(&e);
                error.set(Some(e));
            }
        }
    });
    view! {
        <div class="page">
            <ErrorNote error=error/>
            <div class="panel">{move || rows.get().map(|r| view! { <AuditList rows=r/> })}</div>
        </div>
    }
}

#[derive(Clone, Debug, Deserialize)]
struct AdminRow {
    id: String,
    email: String,
    name: String,
    status: String,
    last_login_at: Option<i64>,
    two_step: i64,
}

/// Who may open super admin, and one's own password.
#[component]
fn Admins(me: String) -> impl IntoView {
    use crate::pages::settings::{get_str, save, text, text_with};
    let me = StoredValue::new(me);
    let list = RwSignal::new(None::<Vec<AdminRow>>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let said = RwSignal::new(None::<&'static str>);
    let (person, pass) = (RwSignal::new(json!({})), RwSignal::new(json!({})));
    let secret = |label, form, key, hint| text_with(label, form, key, "password", hint, Signal::derive(|| false));
    let load = move || crate::pages::settings::load("/platform/admins", list, error);
    load();
    let mine_two = Memo::new(move |_| list.get().and_then(|l| l.into_iter().find(|a| me.with_value(|m| *m == a.id))).map(|a| a.two_step == 1));
    view! {
        <div class="page">
            <ErrorNote error=error/>
            {move || said.get().map(|s| view! { <p class="note ok" role="status">{s}</p> })}
            <div class="panel">
                <div class="list">{move || list.get().unwrap_or_default().into_iter().map(|a| {
                    let (mine, on, id) = (me.with_value(|m| *m == a.id), a.status == "active", a.id.clone());
                    let (two, lost) = (a.two_step == 1, a.id.clone());
                    view! { <div class="li"><span class="grow"><strong>{if mine { format!("{} (you)", a.name) } else { a.name.clone() }}</strong>
                        <div class="sub">{format!("{}, {}", a.email, a.last_login_at.map(|t| format!("signed in {}", crate::util::ago_text(t))).unwrap_or_else(|| "never signed in".into()))}</div></span>
                        {two.then(|| view! { <Badge tone="ok">"Two-step"</Badge> })}
                        {(!on).then(|| view! { <Badge tone="">"Switched off"</Badge> })}
                        {(!mine && two).then(|| view! { <button class="btn small" disabled=move || busy.get() on:click=move |_| {
                            if confirm("Turn off their two-step sign-in? Do this only when they lost their phone and you are sure it is them.") {
                                save(format!("/platform/admins/{lost}/two-step-off"), json!({}), busy, error, move |_| load());
                            }
                        }>"Lost phone"</button> })}
                        {(!mine).then(|| view! { <button class="btn small" disabled=move || busy.get() on:click=move |_| {
                            if !on || confirm("Switch this super admin off? They are signed out at once.") {
                                save(format!("/platform/admins/{id}/{}", if on { "off" } else { "on" }), json!({}), busy, error, move |_| load());
                            }
                        }>{if on { "Switch off" } else { "Switch on" }}</button> })}</div> }
                }).collect_view()}</div>
            </div>
            // Drawn again only when it was switched: the codes for a lost phone must stay on screen until they are kept.
            {move || mine_two.get().map(|on| view! { <crate::pages::account::TwoStep at="/platform/two-step" on=on changed=Callback::new(move |_| load())/> })}
            <div class="panel"><div class="section">
                <div class="section-title">"Add a super admin"</div>
                <div class="fields">{text("Name", person, "name")}{text("Email", person, "email")}{secret("First password", person, "password", "At least 10 characters")}</div>
                <button class="btn primary" disabled=move || busy.get() on:click=move |_| {
                    save("/platform/admins".into(), json!({"name": get_str(person, "name"), "email": get_str(person, "email"), "password": get_str(person, "password")}), busy, error, move |_| {
                        person.set(json!({}));
                        said.set(Some("Added. Give them the password in person."));
                        load();
                    });
                }>"Add"</button>
            </div></div>
            <div class="panel"><div class="section">
                <div class="section-title">"Change your password"</div>
                <div class="fields">{secret("Present password", pass, "old", "")}{secret("New password", pass, "new", "At least 10 characters")}</div>
                <button class="btn" disabled=move || busy.get() on:click=move |_| {
                    save("/platform/password".into(), json!({"old": get_str(pass, "old"), "new": get_str(pass, "new")}), busy, error, move |_| {
                        pass.set(json!({}));
                        said.set(Some("Password changed. Your other sign-ins have ended."));
                    });
                }>"Change password"</button>
            </div></div>
        </div>
    }
}

//! Super admin › File storage (mock-up docs/mockups/file-storage.html, port step 9d): the S3-compatible accounts patient
//! documents go to, in order, with a limit each. Secrets are never shown again.

use crate::api::{self, Data};
use crate::pages::settings::{Sheet, get_str, opts, select, text, text_with};
use clinicflow_ui_kit::{Badge, ErrorNote, Icon};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Account {
    id: String,
    tenant_id: Option<String>,
    tenant_name: Option<String>,
    label: String,
    endpoint: String,
    region: String,
    bucket: String,
    prefix: String,
    key_id: String,
    priority: i64,
    cap_bytes: Option<i64>,
    used_bytes: i64,
    is_on: i64,
    last_error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Company {
    id: String,
    name: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Page {
    accounts: Vec<Account>,
    companies: Vec<Company>,
}

const GB: i64 = 1_000_000_000;

fn size(b: i64) -> String {
    if b >= GB / 10 { format!("{}.{} GB", b / GB, b % GB / (GB / 10)) } else { format!("{} MB", (b + 999_999) / 1_000_000) }
}

/// "9.5" → bytes; empty is no limit; None when it cannot be read.
fn gigabytes(s: &str) -> Option<Option<i64>> {
    let t = s.trim();
    if t.is_empty() {
        return Some(None);
    }
    let (whole, frac) = t.split_once('.').unwrap_or((t, "0"));
    let f = frac.get(..1)?.parse::<i64>().ok()?;
    Some(Some(whole.parse::<i64>().ok()? * GB + f * (GB / 10)))
}

#[component]
pub fn StoragePage(on_error: Callback<String>) -> impl IntoView {
    let data = RwSignal::new(None::<Page>);
    let error = RwSignal::new(None::<String>);
    let note = RwSignal::new(None::<(bool, String)>);
    let busy = RwSignal::new(None::<String>);
    let editing = RwSignal::new(None::<Option<Account>>);
    let load = move || {
        spawn_local(async move {
            match api::get::<Data<Page>>("/platform/storage").await {
                Ok(d) => data.set(Some(d.data)),
                Err(e) => {
                    on_error.run(e.clone());
                    error.set(Some(e));
                }
            }
        })
    };
    load();
    let act = move |id: String, what: &'static str, body: Value, label: String| {
        busy.set(Some(id.clone()));
        error.set(None);
        note.set(None);
        spawn_local(async move {
            let r = api::post::<Data<Value>>(&format!("/platform/storage/{id}/{what}"), body).await;
            busy.set(None);
            match r {
                Ok(d) if what == "test" => note.set(Some(match d.data["problem"].as_str() {
                    None => (true, format!("{label} works: a test file was saved, read back and deleted.")),
                    Some(p) => (false, format!("{label}: {p}.")),
                })),
                Ok(_) => {}
                Err(e) => error.set(Some(e)),
            }
            load();
        });
    };
    view! {
        <div class="page">
            <ErrorNote error=error/>
            {move || note.get().map(|(ok, t)| view! { <p class=if ok { "note-ok" } else { "note-bad" }>{t}</p> })}
            <div class="panel">
                <div class="section spread">
                    <div><span class="section-title">"File storage"</span>
                        <p class="muted">"Patient documents go to the first account that takes them: a company's own first, then the shared ones in order. Full, failing or switched-off accounts are passed over. Works with Cloudflare R2, Amazon S3, Supabase, Backblaze B2 and others that speak S3."</p></div>
                    <button class="btn primary" on:click=move |_| editing.set(Some(None))><Icon name="plus"/>"Add account"</button>
                </div>
                <div class="list" role="list">
                    {move || data.get().map(|p| p.accounts.into_iter().map(|a| {
                        let (a1, a2) = (a.clone(), a.clone());
                        let (id1, id2, id3) = (a.id.clone(), a.id.clone(), a.id.clone());
                        let (l1, l2, l3) = (a.label.clone(), a.label.clone(), a.label.clone());
                        let on = a.is_on == 1;
                        let is_busy = { let id = a.id.clone(); move || busy.get().as_ref() == Some(&id) };
                        let is_busy2 = is_busy.clone();
                        let room = match a.cap_bytes { Some(c) => format!("{} of {}", size(a.used_bytes), size(c)), None => format!("{} used, no limit", size(a.used_bytes)) };
                        view! {
                            <div class="li store" role="listitem">
                                <span class="token">{a.priority}</span>
                                <span class="grow"><strong>{a.label.clone()}</strong>
                                    <div class="sub">{format!("{}, bucket {}, {room}", a.tenant_name.clone().unwrap_or_else(|| "Every company".into()), a.bucket)}</div>
                                    {a.last_error.clone().map(|e| view! { <div class="sub">{format!("{e}.")}</div> })}</span>
                                {if !on { view! { <Badge tone="">"Off"</Badge> }.into_any() } else if a.last_error.is_some() { view! { <Badge tone="bad">"Failing"</Badge> }.into_any() } else { view! { <Badge tone="ok">"In use"</Badge> }.into_any() }}
                                <span class="row">
                                    <button class="btn small" disabled=is_busy on:click=move |_| act(id1.clone(), "test", json!({}), l1.clone())>{move || if is_busy2() { "Trying…" } else { "Test" }}</button>
                                    <button class="btn small" on:click=move |_| editing.set(Some(Some(a1.clone())))>"Change"</button>
                                    <button class="btn small" on:click=move |_| act(id2.clone(), "switch", json!({"on": !on}), l2.clone())>{if on { "Switch off" } else { "Switch on" }}</button>
                                    {(a2.used_bytes == 0 && !on).then(|| view! { <button class="btn small danger" on:click=move |_| act(id3.clone(), "remove", json!({}), l3.clone())>"Remove"</button> })}
                                </span>
                            </div>
                        }
                    }).collect_view())}
                    <div class="li" role="listitem"><span class="token">"Last"</span><span class="grow"><strong>"This server's disk"</strong><div class="sub">"Used when no account takes a file, so an upload is never lost. In the nightly backup."</div></span></div>
                </div>
            </div>
            {move || editing.get().map(|a| view! { <Edit account=a companies=data.get_untracked().map(|d| d.companies).unwrap_or_default()
                on_close=Callback::new(move |saved: Option<(bool, String)>| { editing.set(None); if saved.is_some() { note.set(saved); load(); } })/> })}
        </div>
    }
}

#[component]
fn Edit(account: Option<Account>, companies: Vec<Company>, on_close: Callback<Option<(bool, String)>>) -> impl IntoView {
    let new = account.is_none();
    let id = StoredValue::new(account.as_ref().map(|a| a.id.clone()));
    let has_files = account.as_ref().is_some_and(|a| a.used_bytes > 0);
    let form = RwSignal::new(match &account {
        Some(a) => json!({
            "tenant_id": a.tenant_id.clone().unwrap_or_default(), "label": a.label, "endpoint": a.endpoint, "region": a.region, "bucket": a.bucket, "prefix": a.prefix,
            "key_id": a.key_id, "secret": "", "priority": a.priority.to_string(), "cap": a.cap_bytes.map(|c| format!("{}.{}", c / GB, c % GB / (GB / 10))).unwrap_or_default(),
        }),
        None => {
            json!({"tenant_id": "", "label": "", "endpoint": "", "region": "auto", "bucket": "", "prefix": "", "key_id": "", "secret": "", "priority": "1", "cap": ""})
        }
    });
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let locked = Signal::derive(move || has_files);
    let mut who = opts(&[("", "Every company")]);
    who.extend(companies.into_iter().map(|c| (c.id, format!("Only {}", c.name))));
    let go = move |_| {
        let Some(cap) = gigabytes(&get_str(form, "cap")) else {
            error.set(Some("Write the limit in GB, like 9.5, or leave it empty".into()));
            return;
        };
        let mut body = form.get_untracked();
        body["cap_bytes"] = json!(cap);
        body["priority"] = json!(get_str(form, "priority").trim().parse::<i64>().unwrap_or(1));
        let label = get_str(form, "label");
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let path = match id.get_value() {
                Some(id) => format!("/platform/storage/{id}"),
                None => "/platform/storage".into(),
            };
            let r = api::post::<Data<Value>>(&path, body).await;
            busy.set(false);
            match r {
                Ok(d) => on_close.run(Some(match d.data["problem"].as_str() {
                    None => (true, format!("{label} is saved and works.")),
                    Some(p) => (false, format!("{label} is saved, but the test failed: {p}. Files go to the next place until it works.")),
                })),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    view! {
        <Sheet title=if new { "Add storage account" } else { "Change storage account" } on_close=Callback::new(move |_| on_close.run(None))>
            <div class="sheet-body">
                <ErrorNote error=error/>
                {has_files.then(|| view! { <p class="muted">"Files are kept here already, so its address, bucket and folder stay as they are."</p> })}
                {text("Name", form, "label")}
                {(!has_files).then(|| select("For", form, "tenant_id", who))}
                {text_with("Address (endpoint)", form, "endpoint", "url", "Cloudflare R2: https://<account id>.r2.cloudflarestorage.com", locked)}
                <div class="form2">
                    {text_with("Bucket", form, "bucket", "text", "", locked)}
                    {text_with("Folder in the bucket", form, "prefix", "text", "Leave empty for the top", locked)}
                    {text_with("Region", form, "region", "text", "auto for R2; like ap-south-1 for Amazon", Signal::derive(|| false))}
                    {text_with("Limit in GB", form, "cap", "text", "Empty: no limit", Signal::derive(|| false))}
                    {text_with("Order", form, "priority", "number", "1 is tried first", Signal::derive(|| false))}
                </div>
                {text("Access key ID", form, "key_id")}
                {text_with("Secret access key", form, "secret", "password", if new { "Kept encrypted and never shown again" } else { "Leave empty to keep the saved one" }, Signal::derive(|| false))}
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(None)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=go>{move || if busy.get() { "Saving and testing…" } else { "Save and test" }}</button>
            </div>
        </Sheet>
    }
}

//! Settings › This PC, only in the desktop app (mock-up docs/mockups/cloud-sync.html): the backup of a PC that keeps
//! its clinic by itself, and whether other devices in the clinic may use this PC.

use super::settings::{get_str, text_with, tick};
use crate::api;
use crate::util::ago_text;
use clinicflow_ui_kit::{Badge, ErrorNote};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Default, Deserialize)]
struct Plan {
    folder: String,
    daily: bool,
    has_password: bool,
    last_at: Option<i64>,
    last_file: Option<String>,
    error: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct ThisPc {
    connected: bool,
    backup: Plan,
    own_folder: String,
    network: bool,
    address: Option<String>,
}

#[component]
pub fn ThisPcPart() -> impl IntoView {
    let pc = RwSignal::new(None::<ThisPc>);
    let error = RwSignal::new(None::<String>);
    spawn_local(async move {
        match api::get::<ThisPc>("/this-pc").await {
            Ok(p) => pc.set(Some(p)),
            Err(e) => error.set(Some(e)),
        }
    });
    view! {
        <div class="page">
            <ErrorNote error=error/>
            {move || pc.get().map(|p| view! {
                {if p.connected {
                    view! { <div class="panel"><div class="section">
                        <div class="section-title">"Backup"</div>
                        <p class="muted">"This PC is connected to ClinicFlow online. Everything on it is copied there, and ClinicFlow online is backed up every night. If this PC breaks, connect another one."</p>
                    </div></div> }.into_any()
                } else {
                    view! { <Backup plan=p.backup.clone() own=p.own_folder.clone()/> }.into_any()
                }}
                <Network on=p.network address=p.address.clone()/>
            })}
        </div>
    }
}

#[component]
fn Backup(plan: Plan, own: String) -> impl IntoView {
    let fresh = plan.folder.is_empty();
    let form = RwSignal::new(json!({"folder": if fresh { own.clone() } else { plan.folder.clone() }, "daily": fresh || plan.daily, "password": ""}));
    let plan = RwSignal::new(plan);
    let (busy, error, saved) = (RwSignal::new(false), RwSignal::new(None::<String>), RwSignal::new(false));
    let own = StoredValue::new(own);
    let go = move |now: bool| {
        busy.set(true);
        error.set(None);
        saved.set(false);
        spawn_local(async move {
            let done = async {
                let p = api::post::<Plan>("/this-pc/backup", form.get_untracked()).await?;
                if now { api::post::<Plan>("/this-pc/backup/now", json!({})).await } else { Ok(p) }
            };
            match done.await {
                Ok(p) => {
                    plan.set(p);
                    form.update(|f| f["password"] = json!(""));
                    saved.set(!now);
                }
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };
    let state = move || {
        let p = plan.get();
        match (p.error, p.last_at) {
            (Some(_), _) => ("warn", "Not made", p.last_at.map(|t| format!("Last good one {}", ago_text(t))).unwrap_or_default()),
            (None, Some(t)) => ("ok", "Backed up", format!("{}, {}", ago_text(t), p.last_file.unwrap_or_default())),
            (None, None) => ("warn", "No backup yet", String::new()),
        }
    };
    view! {
        <div class="panel">
            <div class="section">
                <div class="spread">
                    <span class="section-title">"Backup"</span>
                    {move || { let (tone, word, _) = state(); view! { <Badge tone=tone>{word}</Badge> } }}
                </div>
                <p class="muted">{move || state().2}</p>
                {move || plan.get().error.map(|e| view! { <p class="note bad">{e}</p> })}
                <p class="muted">"This clinic is kept only on this PC. A backup holds everything, patient documents too, in one locked file."</p>
            </div>
            <div class="section">
                {text_with("Folder", form, "folder", "text", "Best is a USB disk or a Google Drive folder, so a broken PC does not take the backup with it.", Signal::derive(|| false))}
                {move || (get_str(form, "folder") == own.get_value()).then(|| view! { <p class="note warn">"This folder is on this PC. If the PC breaks or is stolen, the backup goes too."</p> })}
                {text_with("Backup password", form, "password", "password", "At least 8 characters. Write it down somewhere safe: without it nobody can open the backup, not even ClinicFlow.", Signal::derive(|| false))}
                {move || plan.get().has_password.then(|| view! { <p class="muted small">"A password is set. Leave this empty to keep it."</p> })}
                {tick("Every day by itself, while ClinicFlow is open", form, "daily")}
                <p class="muted small">"The last 14 daily ones are kept."</p>
                <ErrorNote error=error/>
                {move || saved.get().then(|| view! { <p class="note ok" role="status">"Saved"</p> })}
                <div class="toolbar">
                    <button class="btn" disabled=move || busy.get() on:click=move |_| go(false)>"Save"</button>
                    <button class="btn primary" disabled=move || busy.get() on:click=move |_| go(true)>{move || if busy.get() { "Working…" } else { "Back up now" }}</button>
                </div>
            </div>
            <div class="section">
                <p class="muted small">"To bring it back: install ClinicFlow on a computer without a clinic and choose Restore backup on its first screen."</p>
            </div>
        </div>
    }
}

#[component]
fn Network(on: bool, address: Option<String>) -> impl IntoView {
    let started = on;
    let on = RwSignal::new(on);
    let error = RwSignal::new(None::<String>);
    let set = move |_| {
        let want = !on.get_untracked();
        error.set(None);
        spawn_local(async move {
            match api::post::<Value>("/this-pc/network", json!({"on": want})).await {
                Ok(_) => on.set(want),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    view! {
        <div class="panel"><div class="section">
            <div class="spread">
                <span class="section-title">"Other devices in the clinic"</span>
                <button class="btn" on:click=set>{move || if on.get() { "Turn off" } else { "Let them use this PC" }}</button>
            </div>
            <p class="muted">{move || if on.get() {
                "PCs, tablets and phones on the clinic's Wi-Fi can use this PC. On their sign-in screen: Change server, Find in this clinic."
            } else {
                "Only this PC. Turn it on to use this clinic from other PCs, tablets and phones on the clinic's Wi-Fi."
            }}</p>
            {move || on.get().then(|| address.clone()).flatten().map(|a| view! { <p>"Address: "<strong class="mono">{a}</strong></p> })}
            {move || (on.get() != started).then(|| view! { <p class="note warn" role="status">"Close ClinicFlow and open it again for this to start."</p> })}
            <ErrorNote error=error/>
        </div></div>
    }
}

use crate::api;
use crate::model::{Notification, Session};
use crate::pages;
use crate::util::ago;
use clinicflow_ui_kit::CSS;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::json;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Today,
    Billing,
    Pharmacy,
    WhatsApp,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Page::Today => "Today",
            Page::Billing => "Billing",
            Page::Pharmacy => "Pharmacy",
            Page::WhatsApp => "WhatsApp",
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Page::Today => "☰",
            Page::Billing => "₹",
            Page::Pharmacy => "✚",
            Page::WhatsApp => "✆",
        }
    }
}

/// Pages this person may open (role and the clinic's plan).
pub fn pages_for(s: &Session) -> Vec<Page> {
    let mut v = Vec::new();
    if s.is(&["admin", "reception", "nurse", "doctor"]) {
        v.push(Page::Today);
    }
    if s.has("billing") && s.is(&["admin", "reception"]) {
        v.push(Page::Billing);
    }
    if s.has("pharmacy") && s.is(&["admin", "pharmacist"]) {
        v.push(Page::Pharmacy);
    }
    if s.has("whatsapp") && s.is(&["admin", "reception"]) {
        v.push(Page::WhatsApp);
    }
    v
}

/// Signed-in state shared by every page.
#[derive(Clone, Copy)]
pub struct Ctx {
    pub session: RwSignal<Option<Session>>,
}

impl Ctx {
    /// Call when the API says the sign-in ended.
    pub fn check(&self, err: &str) {
        if err == api::SIGNED_OUT {
            api::set_token(None);
            self.session.set(None);
        }
    }
}

#[component]
pub fn App() -> impl IntoView {
    let session = RwSignal::new(None::<Session>);
    provide_context(Ctx { session });
    view! {
        <style>{CSS}</style>
        <div class="app">
            {move || match session.get() {
                None => view! { <pages::login::Login/> }.into_any(),
                Some(s) => view! { <Shell session=s/> }.into_any(),
            }}
        </div>
    }
}

#[derive(Deserialize)]
struct NotifList {
    data: Vec<Notification>,
    unread: usize,
}

#[component]
fn Shell(session: Session) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let allowed = pages_for(&session);
    let first = allowed.first().copied().unwrap_or(Page::Today);
    let page = RwSignal::new(first);
    let notes = RwSignal::new(Vec::<Notification>::new());
    let unread = RwSignal::new(0usize);
    let bell_open = RwSignal::new(false);

    let load_notes = move || {
        spawn_local(async move {
            match api::get::<NotifList>("/notifications").await {
                Ok(n) => {
                    notes.set(n.data);
                    unread.set(n.unread);
                }
                Err(e) => ctx.check(&e),
            }
        })
    };
    load_notes();
    // Hand-overs (doctor finished, pay first, WhatsApp chat waiting) show up within half a minute.
    let interval = set_interval_with_handle(load_notes, std::time::Duration::from_secs(30)).ok();
    on_cleanup(move || {
        if let Some(h) = interval {
            h.clear();
        }
    });

    let sign_out = move |_| {
        spawn_local(async move {
            let _ = api::post::<serde_json::Value>("/auth/logout", json!({})).await;
            api::set_token(None);
            ctx.session.set(None);
        })
    };

    let nav = {
        let allowed = allowed.clone();
        move |extra: &'static str| {
            allowed
                .iter()
                .map(|&p| {
                    view! {
                        <button class=format!("nav {extra}") class:on=move || page.get() == p on:click=move |_| page.set(p) aria-current=move || (page.get() == p).then_some("page")>
                            <span aria-hidden="true">{p.icon()}</span>
                            <span>{p.label()}</span>
                        </button>
                    }
                })
                .collect_view()
        }
    };

    let who = format!("{} · {}", session.user.name, session.user.role);
    let clinic = session.clinic.name.clone();
    let clinic2 = clinic.clone();
    let is_admin = session.user.role == "admin";
    view! {
        <div class="shell">
            <nav class="side" aria-label="Main">
                <div class="brand">"ClinicFlow"</div>
                {nav("")}
                <div class="who">{clinic.clone()}<br/>{who.clone()}</div>
            </nav>
            <div class="main">
                <div class="tabs-top" role="navigation" aria-label="Main">{nav("")}</div>
                <header class="top">
                    <h1>{move || page.get().label()}</h1>
                    <span class="muted">{clinic2}</span>
                    <div class="bell">
                        <button class="btn ghost" aria-label=move || format!("Notifications, {} unread", unread.get()) on:click=move |_| bell_open.update(|o| *o = !*o)>
                            "🔔"
                        </button>
                        {move || (unread.get() > 0).then(|| view! { <span class="dot">{unread.get()}</span> })}
                        <Show when=move || bell_open.get()>
                            <div class="drop" role="dialog" aria-label="Notifications">
                                {move || {
                                    let list = notes.get();
                                    if list.is_empty() {
                                        view! { <clinicflow_ui_kit::Empty title="No notifications" hint="Hand-overs from the doctor, pharmacy and WhatsApp show here."/> }.into_any()
                                    } else {
                                        list.into_iter()
                                            .map(|n| {
                                                let id = n.id.clone();
                                                view! {
                                                    <button class="item" class:unread=n.read_at.is_none() on:click=move |_| {
                                                        let id = id.clone();
                                                        spawn_local(async move {
                                                            let _ = api::post::<serde_json::Value>(&format!("/notifications/{id}/read"), json!({})).await;
                                                            load_notes();
                                                        });
                                                    }>
                                                        <div class="spread"><strong>{n.title.clone()}</strong><span class="muted">{ago(n.created_at)}</span></div>
                                                        <div class="muted">{n.body.clone()}</div>
                                                    </button>
                                                }
                                            })
                                            .collect_view()
                                            .into_any()
                                    }
                                }}
                            </div>
                        </Show>
                    </div>
                    <button class="btn small" on:click=sign_out>"Sign out"</button>
                </header>
                <main class="content">
                    {move || match page.get() {
                        Page::Today => view! { <pages::today::Today/> }.into_any(),
                        Page::Billing => view! { <pages::billing::Billing/> }.into_any(),
                        Page::Pharmacy => view! { <pages::pharmacy::Pharmacy/> }.into_any(),
                        Page::WhatsApp => view! { <pages::whatsapp::WhatsApp is_admin=is_admin/> }.into_any(),
                    }}
                </main>
            </div>
            <nav class="tabs-bottom" aria-label="Main">{nav("")}</nav>
        </div>
    }
}

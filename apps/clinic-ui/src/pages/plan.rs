//! Settings › Plan and Settings › Export data (mock-up docs/mockups/plans-export-help.html).

use super::settings::{loading, save, tick};
use super::stock::get;
use crate::api;
use crate::util::day_text;
use clinicflow_ui_kit::{Badge, ErrorNote, Icon, rs};
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct ModuleRow {
    label: String,
    on: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Usage {
    pub clinics: i64,
    pub staff: i64,
    pub patients: i64,
    pub whatsapp_numbers: i64,
    pub visits_this_month: i64,
    pub doctors: i64,
    pub screens: i64,
    pub bookings_this_month: i64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Limits {
    pub clinics: Option<i64>,
    pub doctors: Option<i64>,
    pub staff: Option<i64>,
    pub screens: Option<i64>,
    pub whatsapp: Option<i64>,
    pub patients: Option<i64>,
    pub bookings: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Agreed {
    pub plan_id: String,
    pub name: String,
    pub price: i64,
    pub modules: String,
    pub limits: Limits,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Subscription {
    pub plan: Option<Agreed>,
    pub trial_until: Option<String>,
    pub period_end: Option<String>,
    pub next: Option<Agreed>,
    #[serde(default)]
    pub addons: Vec<Extra>,
    /// The plan's limits with the add-ons on top.
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub monthly: i64,
}

/// An add-on the company has.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Extra {
    pub id: String,
    pub name: String,
    pub price: i64,
    pub quantity: i64,
    pub ends_on: Option<String>,
}

impl Extra {
    pub fn words(&self) -> String {
        if self.quantity > 1 { format!("{} × {}", self.name, self.quantity) } else { self.name.clone() }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Bill {
    pub id: String,
    pub company: String,
    pub number: String,
    pub plan_name: String,
    pub period_start: String,
    pub period_end: String,
    pub amount: i64,
    pub status: String,
    pub due_on: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Offered {
    id: String,
    name: String,
    price: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Plan {
    subscription: Subscription,
    offered: Vec<Offered>,
    #[serde(default)]
    extras: Vec<Offered>,
    bills: Vec<Bill>,
    can_pay: bool,
    modules: Vec<ModuleRow>,
    whatsapp_numbers_limit: i64,
    usage: Usage,
}

/// What is used, beside what the plan has: amber from 80 %, red when full.
pub fn use_rows(u: &Usage, l: &Limits) -> impl IntoView + use<> {
    let rows = [
        ("Clinics open", u.clinics, l.clinics),
        ("Doctors", u.doctors, l.doctors),
        ("Staff with access", u.staff, l.staff),
        ("TVs and kiosks", u.screens, l.screens),
        ("WhatsApp numbers", u.whatsapp_numbers, l.whatsapp),
        ("Patients", u.patients, l.patients),
        ("Bookings this month", u.bookings_this_month, l.bookings),
        ("Visits this month", u.visits_this_month, None),
    ];
    view! {
        <dl class="facts tight">
            {rows.into_iter().map(|(what, used, max)| {
                let text = max.map(|m| format!("{used} of {m}")).unwrap_or_else(|| used.to_string());
                let mark = max.filter(|m| used * 10 >= m * 8 && used > 0).map(|m| if used > m { ("bad", "Over") } else if used == m { ("warn", "Full") } else { ("warn", "Nearly full") });
                view! { <dt>{what}</dt><dd>{text}{mark.map(|(tone, w)| view! { " "<Badge tone=tone>{w}</Badge> })}</dd> }
            }).collect_view()}
        </dl>
    }
}

pub fn bill_badge(b: &Bill) -> impl IntoView + use<> {
    let (tone, word) = match b.status.as_str() {
        "paid" => ("ok", "Paid"),
        "cancelled" => ("plain", "Cancelled"),
        _ if b.due_on < crate::util::today_iso() => ("bad", "Late"),
        _ => ("warn", "To pay"),
    };
    view! { <Badge tone=tone>{word}</Badge> }
}

#[component]
pub fn PlanPart() -> impl IntoView {
    let plan = RwSignal::new(None::<Plan>);
    let error = RwSignal::new(None::<String>);
    let note = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let sent = RwSignal::new(false);
    let link = RwSignal::new(None::<String>);
    let reload = move || get("/admin/plan".into(), plan, error);
    reload();
    let ask = move |_| {
        save("/admin/plan/request".into(), json!({"note": note.get_untracked()}), busy, error, move |_| {
            note.set(String::new());
            sent.set(true);
        });
    };
    let pay = move |id: String| {
        save(format!("/admin/plan/bills/{id}/pay"), json!({}), busy, error, move |v: Value| match v["url"].as_str() {
            Some(u) => link.set(Some(u.to_owned())),
            None => reload(),
        });
    };
    view! {
        <ErrorNote error=error/>
        {move || match plan.get() {
            None => loading(),
            Some(p) => {
                let s = p.subscription.clone();
                let limits = s.plan.as_ref().map(|_| s.limits.clone()).unwrap_or(Limits { whatsapp: Some(p.whatsapp_numbers_limit), ..Default::default() });
                let now = s.plan.clone().map(|a| {
                    let when = match (&s.trial_until, &s.period_end) {
                        (Some(t), _) if *t > crate::util::today_iso() => format!("Free until {}", day_text(t)),
                        (_, Some(e)) if s.monthly > 0 => format!("Next bill {}", day_text(e)),
                        _ => String::new(),
                    };
                    let next = s.next.as_ref().zip(s.period_end.as_ref()).map(|(n, e)| format!("Changes to {} on {}", n.name, day_text(e)));
                    view! {
                        <div class="section">
                            <div class="spread"><strong>{a.name}</strong>{(a.price > 0).then(|| view! { <strong>{format!("{} a month", rs(a.price))}</strong> })}</div>
                            {s.addons.iter().map(|x| view! { <div class="spread"><span>{x.words()}{x.ends_on.as_ref().map(|d| view! { <span class="muted">{format!(", ends {}", day_text(d))}</span> })}</span><span>{format!("{} a month", rs(x.price * x.quantity))}</span></div> }).collect_view()}
                            {(!s.addons.is_empty()).then(|| view! { <div class="spread"><strong>"Together"</strong><strong>{format!("{} a month", rs(s.monthly))}</strong></div> })}
                            {(!when.is_empty()).then(|| view! { <p class="muted">{when}</p> })}
                            {next.map(|n| view! { <p class="muted">{n}</p> })}
                        </div>
                    }
                });
                let mine = s.plan.as_ref().map(|a| a.plan_id.clone()).unwrap_or_default();
                let others: Vec<Offered> = p.offered.iter().filter(|o| o.id != mine).cloned().collect();
                let can_pay = p.can_pay;
                view! {
                    <div class="panel">
                        {now}
                        <div class="section">
                            <div class="section-title">"What your plan includes"</div>
                            <div class="mods">
                                {p.modules.into_iter().map(|m| view! {
                                    <span class="mod" class:off=!m.on>{if m.on { view! { <Icon name="check"/> }.into_any() } else { view! { <Icon name="minus"/> }.into_any() }}{m.label}</span>
                                }).collect_view()}
                            </div>
                        </div>
                        <div class="section"><div class="section-title">"Use"</div>{use_rows(&p.usage, &limits)}</div>
                    </div>
                    {(!p.bills.is_empty()).then(|| view! {
                        <div class="panel">
                            <div class="section"><div class="section-title">"Bills from ClinicFlow"</div>
                                {move || link.get().map(|u| view! { <p class="note ok">"Pay on Razorpay's page: "<a href=u.clone() target="_blank" rel="noopener">"Open it"</a>". Come back here after paying."</p> })}
                            </div>
                            <div class="list">{p.bills.into_iter().map(|b| {
                                let id = b.id.clone();
                                view! {
                                    <div class="li">
                                        <span class="grow"><strong>{b.number.clone()}</strong><div class="sub">{format!("{} to {}, due {}", day_text(&b.period_start), day_text(&b.period_end), day_text(&b.due_on))}</div></span>
                                        {bill_badge(&b)}
                                        {if b.status == "open" && can_pay {
                                            view! { <button class="btn primary small" disabled=move || busy.get() on:click=move |_| pay(id.clone())>{format!("Pay {}", rs(b.amount))}</button> }.into_any()
                                        } else {
                                            view! { <strong>{rs(b.amount)}</strong> }.into_any()
                                        }}
                                    </div>
                                }
                            }).collect_view()}</div>
                        </div>
                    })}
                    {(!others.is_empty()).then(|| view! {
                        <div class="panel">
                            <div class="section"><div class="section-title">"Other plans"</div></div>
                            <div class="list">{others.into_iter().map(|o| {
                                let want = format!("Please move us to the {} plan.", o.name);
                                view! {
                                    <div class="li"><span class="grow"><strong>{o.name}</strong><div class="sub">{format!("{} a month", rs(o.price))}</div></span>
                                        <button class="btn small" on:click=move |_| { sent.set(false); note.set(want.clone()); }>"Ask for this"</button></div>
                                }
                            }).collect_view()}</div>
                        </div>
                    })}
                    {(!p.extras.is_empty()).then(|| view! {
                        <div class="panel">
                            <div class="section"><div class="section-title">"Add-ons"</div></div>
                            <div class="list">{p.extras.into_iter().map(|o| {
                                let want = format!("Please add {} to our plan.", o.name);
                                view! {
                                    <div class="li"><span class="grow"><strong>{o.name}</strong><div class="sub">{format!("{} a month", rs(o.price))}</div></span>
                                        <button class="btn small" on:click=move |_| { sent.set(false); note.set(want.clone()); }>"Ask for this"</button></div>
                                }
                            }).collect_view()}</div>
                        </div>
                    })}
                }.into_any()
            }
        }}
        <div class="panel">
            <div class="section">
                <div class="section-title">"Ask to change plan"</div>
                <p class="muted">"Tell us what to add or remove. Our team will call you to set it up."</p>
                <textarea class="input area" rows="3" aria-label="What would you like to change" placeholder="E.g. add Laboratory for the Kottakkal clinic"
                    prop:value=move || note.get() on:input=move |ev| { sent.set(false); note.set(event_target_value(&ev)) }></textarea>
                <div class="row-end">
                    {move || sent.get().then(|| view! { <span class="muted">"Sent. We'll be in touch."</span> })}
                    <button class="btn primary" disabled=move || busy.get() || note.get().trim().is_empty() on:click=ask>"Send request"</button>
                </div>
            </div>
        </div>
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct DataSet {
    key: String,
    label: String,
}

#[component]
pub fn ExportPart() -> impl IntoView {
    let sets = RwSignal::new(None::<Vec<DataSet>>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let done = RwSignal::new(false);
    let form = RwSignal::new(json!({}));
    get("/admin/export".into(), sets, error);
    Effect::new(move |_| {
        if let Some(s) = sets.get() {
            form.set(Value::Object(s.into_iter().map(|s| (s.key, json!(true))).collect()));
        }
    });
    let chosen =
        move || form.with(|f| f.as_object().map(|o| o.iter().filter(|(_, v)| **v == true).map(|(k, _)| k.clone()).collect::<Vec<_>>()).unwrap_or_default());
    let make = move |_| {
        done.set(false);
        save("/admin/export".into(), json!({"sets": untrack(chosen)}), busy, error, move |v: Value| {
            if let Some(u) = v["url"].as_str() {
                api::fetch_file(u);
                done.set(true);
            }
        });
    };
    view! {
        <div class="panel"><div class="section">
            <div class="section-title">"Take a copy of your data"</div>
            <p class="muted">"A zip of CSV files that open in Excel."</p>
            <ErrorNote error=error/>
            {move || match sets.get() {
                None => loading(),
                Some(v) => view! { <div class="mods">{v.into_iter().map(|s| tick(Box::leak(s.label.into_boxed_str()), form, Box::leak(s.key.into_boxed_str()))).collect_view()}</div> }.into_any(),
            }}
            <p class="note warn">"The file has patients' details. Keep it somewhere safe, and delete it when you no longer need it."</p>
            {move || done.get().then(|| view! { <p class="note ok" role="status">"The file is in your downloads. No copy stays here."</p> })}
            <div class="row-end"><button class="btn primary" disabled=move || busy.get() || chosen().is_empty() on:click=make>{move || if busy.get() { "Making the file…" } else { "Make the file" }}</button></div>
        </div></div>
    }
}

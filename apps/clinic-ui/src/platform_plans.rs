//! Super admin › Plans, a company's plan and bills, and opening a company to help (mock-up plans-export-help.html).

use crate::api::{self, Data};
use crate::pages::lists::rupees;
use crate::pages::plan::{Agreed, Bill, Limits, Subscription, Usage, bill_badge, use_rows};
use crate::pages::settings::{Sheet, get_str, text, text_with, tick};
use crate::platform::{Module, ModulePicker, load_modules};
use crate::util::day_text;
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, Icon, parse_rupees, rs};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Plan {
    id: String,
    name: String,
    price: i64,
    modules: String,
    limits: Limits,
    trial_days: i64,
    is_public: bool,
    is_active: bool,
}

const LIMITS: [(&str, &str); 7] = [
    ("clinics", "Clinics"),
    ("doctors", "Doctors"),
    ("staff", "Staff with access"),
    ("screens", "TVs and kiosks"),
    ("whatsapp", "WhatsApp numbers"),
    ("patients", "Patients (only warns)"),
    ("bookings", "Bookings a month (only warns)"),
];

fn limits_form(l: &Limits) -> Value {
    let n = |v: Option<i64>| v.map(|v| v.to_string()).unwrap_or_default();
    json!({
        "clinics": n(l.clinics), "doctors": n(l.doctors), "staff": n(l.staff), "screens": n(l.screens), "whatsapp": n(l.whatsapp),
        "patients": n(l.patients), "bookings": n(l.bookings),
    })
}

/// Empty: no limit.
fn limits_body(form: RwSignal<Value>) -> Result<Value, String> {
    let mut out = serde_json::Map::new();
    for (k, label) in LIMITS {
        let t = get_str(form, k);
        let t = t.trim().replace(',', "");
        let v = if t.is_empty() { None } else { Some(t.parse::<i64>().map_err(|_| format!("{label}: type a number, or leave it empty for no limit"))?) };
        out.insert(k.into(), json!(v));
    }
    Ok(Value::Object(out))
}

fn limit_fields(form: RwSignal<Value>) -> impl IntoView {
    view! {
        <div>
            <span class="label">"Limits (empty: no limit)"</span>
            <div class="two">{LIMITS.into_iter().map(|(k, label)| text(label, form, k)).collect_view()}</div>
        </div>
    }
}

fn split(m: &str) -> Vec<String> {
    m.split(',').filter(|m| !m.is_empty()).map(String::from).collect()
}

fn send(path: String, body: Value, busy: RwSignal<bool>, error: RwSignal<Option<String>>, then: impl Fn(Value) + 'static) {
    if busy.get_untracked() {
        return;
    }
    busy.set(true);
    error.set(None);
    spawn_local(async move {
        match api::post::<Data<Value>>(&path, body).await {
            Ok(d) => then(d.data),
            Err(e) => error.set(Some(e)),
        }
        busy.set(false);
    });
}

#[component]
pub fn PlansPage(on_error: Callback<String>) -> impl IntoView {
    let plans = RwSignal::new(None::<Vec<Plan>>);
    let bills = RwSignal::new(None::<Vec<Bill>>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let open = RwSignal::new(None::<Option<Plan>>);
    let load = move || {
        spawn_local(async move {
            match api::get::<Data<Vec<Plan>>>("/platform/plans").await {
                Ok(d) => plans.set(Some(d.data)),
                Err(e) => {
                    on_error.run(e.clone());
                    error.set(Some(e));
                }
            }
            if let Ok(d) = api::get::<Data<Vec<Bill>>>("/platform/bills").await {
                bills.set(Some(d.data));
            }
        })
    };
    load();
    let close = Callback::new(move |changed: bool| {
        set_timeout(move || open.set(None), std::time::Duration::ZERO);
        if changed {
            load();
        }
    });
    view! {
        <div class="page">
            <ErrorNote error=error/>
            <div class="panel">
                <div class="section spread"><span class="section-title">"Plans"</span>
                    <button class="btn primary" on:click=move |_| open.set(Some(None))><Icon name="plus"/>"New plan"</button></div>
                <div class="list">{move || plans.get().unwrap_or_default().into_iter().map(|p| {
                    let p2 = p.clone();
                    let n = |v: Option<i64>, one: &str, many: &str| v.map(|v| format!("{v} {}", if v == 1 { one } else { many })).unwrap_or_else(|| format!("no limit on {many}"));
                    let mut sub = vec![n(p.limits.clinics, "clinic", "clinics"), n(p.limits.doctors, "doctor", "doctors"), n(p.limits.staff, "staff", "staff")];
                    if p.trial_days > 0 {
                        sub.push(format!("{} days free", p.trial_days));
                    }
                    view! {
                        <button class="li" on:click=move |_| open.set(Some(Some(p2.clone())))>
                            <span class="grow"><strong>{p.name}</strong><div class="sub">{sub.join(", ")}</div></span>
                            {(!p.is_active).then(|| view! { <Badge tone="plain">"Not in use"</Badge> })}
                            {(p.is_active && !p.is_public).then(|| view! { <Badge tone="plain">"Not shown"</Badge> })}
                            <strong>{if p.price > 0 { rs(p.price) } else { "Agreed price".into() }}</strong>
                        </button>
                    }
                }).collect_view()}</div>
            </div>
            <div class="panel">
                <div class="section"><span class="section-title">"Bills to companies"</span></div>
                <BillList bills=Signal::derive(move || bills.get().unwrap_or_default()) named=true busy=busy error=error changed=Callback::new(move |()| load())/>
            </div>
        </div>
        {move || open.get().map(|p| view! { <PlanSheet plan=p on_close=close/> })}
    }
}

#[component]
fn PlanSheet(plan: Option<Plan>, on_close: Callback<bool>) -> impl IntoView {
    let all = RwSignal::new(Vec::<Module>::new());
    load_modules(all);
    let chosen = RwSignal::new(plan.as_ref().map(|p| split(&p.modules)).unwrap_or_else(|| split("booking,reception,billing")));
    let form = RwSignal::new(match &plan {
        Some(p) => json!({"name": p.name, "price": rupees(Some(p.price)), "trial": p.trial_days.to_string(), "public": p.is_public, "active": p.is_active}),
        None => json!({"name": "", "price": "", "trial": "14", "public": true, "active": true}),
    });
    let limits = RwSignal::new(limits_form(&plan.as_ref().map(|p| p.limits.clone()).unwrap_or_default()));
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let title = plan.as_ref().map(|p| p.name.clone()).unwrap_or_else(|| "New plan".into());
    let path = plan.as_ref().map(|p| format!("/platform/plans/{}", p.id)).unwrap_or_else(|| "/platform/plans".into());
    let keep = move |_| {
        let (Some(price), Ok(trial)) = (parse_rupees(&get_str(form, "price")), get_str(form, "trial").trim().parse::<i64>()) else {
            error.set(Some("Type the price and the free days as numbers".into()));
            return;
        };
        let l = match limits_body(limits) {
            Ok(l) => l,
            Err(e) => return error.set(Some(e)),
        };
        let f = form.get_untracked();
        let body = json!({
            "name": f["name"], "price": price, "modules": chosen.get_untracked().join(","), "limits": l, "trial_days": trial, "is_public": f["public"], "is_active": f["active"],
        });
        send(path.clone(), body, busy, error, move |_| on_close.run(true));
    };
    view! {
        <Sheet title=title on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body">
                <div>
                    {text("Name", form, "name")}
                    {text_with("Price a month ₹", form, "price", "text", "0: agreed with each company", Signal::derive(|| false))}
                    {text("Free days for a new company", form, "trial")}
                    {tick("Shown to companies", form, "public")}
                    {tick("In use", form, "active")}
                </div>
                <div><span class="label">"Modules"</span><ModulePicker all=all chosen=chosen/></div>
                {limit_fields(limits)}
                <p class="muted small">"Companies already on this plan keep what they agreed to."</p>
                <ErrorNote error=error/>
            </div>
            <div class="sheet-foot"><button class="btn primary" disabled=move || busy.get() on:click=keep>"Save plan"</button></div>
        </Sheet>
    }
}

#[component]
fn BillList(
    #[prop(into)] bills: Signal<Vec<Bill>>,
    named: bool,
    busy: RwSignal<bool>,
    error: RwSignal<Option<String>>,
    changed: Callback<()>,
) -> impl IntoView {
    let act = move |id: String, what: &'static str, ask: &str| {
        let Ok(Some(reference)) = window().prompt_with_message(ask) else { return };
        send(format!("/platform/bills/{id}/{what}"), json!({"reference": reference}), busy, error, move |_| changed.run(()));
    };
    view! {
        {move || {
            let v = bills.get();
            if v.is_empty() {
                return view! { <Empty title="No bills yet" hint="A bill is made when a month ends."/> }.into_any();
            }
            view! { <div class="list">{v.into_iter().map(|b| {
                let (id1, id2) = (b.id.clone(), b.id.clone());
                let title = if named { b.company.clone() } else { b.number.clone() };
                let sub = format!("{}, {}, due {}", if named { &b.number } else { &b.plan_name }, day_text(&b.period_end), day_text(&b.due_on));
                view! {
                    <div class="li">
                        <span class="grow"><strong>{title}</strong><div class="sub">{sub}</div></span>
                        {bill_badge(&b)}
                        <strong>{rs(b.amount)}</strong>
                        {(b.status == "open").then(|| view! {
                            <button class="btn small" disabled=move || busy.get() on:click=move |_| act(id1.clone(), "paid", "How was it paid? (bank reference, cash)")>"Mark paid"</button>
                            <button class="btn small ghost" disabled=move || busy.get() on:click=move |_| act(id2.clone(), "cancel", "Why is it cancelled?")>"Cancel"</button>
                        })}
                    </div>
                }
            }).collect_view()}</div> }.into_any()
        }}
    }
}

/// Super admin › Company: its plan, what it uses and its bills.
#[component]
pub fn CompanyPlan(company: String, sub: Subscription, modules: String, bills: Vec<Bill>, usage: Option<Usage>, changed: Callback<String>) -> impl IntoView {
    let id = StoredValue::new(company);
    let plans = RwSignal::new(Vec::<Plan>::new());
    let all = RwSignal::new(Vec::<Module>::new());
    load_modules(all);
    spawn_local(async move {
        if let Ok(d) = api::get::<Data<Vec<Plan>>>("/platform/plans").await {
            plans.set(d.data);
        }
    });
    let editing = RwSignal::new(false);
    let has = sub.plan.is_some();
    let (now, base) = (sub.plan.clone(), sub.next.clone().or(sub.plan.clone()));
    let chosen = RwSignal::new(split(base.as_ref().map(|a| a.modules.as_str()).unwrap_or(&modules)));
    let form = RwSignal::new(json!({"plan_id": base.as_ref().map(|a| a.plan_id.clone()), "price": rupees(base.as_ref().map(|a| a.price)), "later": false}));
    let limits = RwSignal::new(limits_form(&base.as_ref().map(|a| a.limits.clone()).unwrap_or_default()));
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let pick = move |ev| {
        let v = event_target_value(&ev);
        if let Some(p) = plans.get_untracked().into_iter().find(|p| p.id == v) {
            form.update(|f| {
                f["plan_id"] = json!(p.id);
                f["price"] = json!(rupees(Some(p.price)));
            });
            limits.set(limits_form(&p.limits));
            chosen.set(split(&p.modules));
        }
    };
    let keep = move |_| {
        let Some(price) = parse_rupees(&get_str(form, "price")) else { return error.set(Some("Type the price in rupees".into())) };
        let l = match limits_body(limits) {
            Ok(l) => l,
            Err(e) => return error.set(Some(e)),
        };
        let f = form.get_untracked();
        if f["plan_id"].is_null() {
            return error.set(Some("Choose a plan".into()));
        }
        let body = json!({"plan_id": f["plan_id"], "price": price, "limits": l, "modules": chosen.get_untracked(), "later": f["later"]});
        send(format!("/platform/companies/{}/plan", id.get_value()), body, busy, error, move |_| changed.run("Plan saved".into()));
    };
    let line = match &now {
        None => "No plan yet: no limits and no bills.".to_owned(),
        Some(a) => {
            let mut s = format!("{}, {} a month.", a.name, rs(a.price));
            if let Some(t) = &sub.trial_until {
                s += &format!(" Free until {}.", day_text(t));
            }
            if let Some(e) = &sub.period_end {
                s += &format!(" This month ends {}.", day_text(e));
            }
            if let Some(n) = &sub.next {
                s += &format!(" Then {} at {}.", n.name, rs(n.price));
            }
            s
        }
    };
    let now_limits = now.map(|a: Agreed| a.limits).unwrap_or_default();
    view! {
        <div class="panel">
            <div class="section">
                <div class="spread"><span class="section-title">"Plan"</span>
                    {move || (!editing.get()).then(|| view! { <button class="btn small" on:click=move |_| editing.set(true)>"Change plan"</button> })}</div>
                <p class="muted">{line}</p>
                {match usage {
                    Some(u) => use_rows(&u, &now_limits).into_any(),
                    None => view! { <p class="note bad">"Its database cannot be reached, so its use is not known."</p> }.into_any(),
                }}
                <ErrorNote error=error/>
            </div>
            <Show when=move || editing.get()>
                <div class="section">
                    <label class="field"><span>"Plan"</span>
                        <select class="input" on:change=pick>
                            <option value="" selected=move || get_str(form, "plan_id").is_empty()>"Choose"</option>
                            {move || plans.get().into_iter().filter(|p| p.is_active).map(|p| {
                                let i = p.id.clone();
                                view! { <option value=p.id selected=move || get_str(form, "plan_id") == i>{p.name}</option> }
                            }).collect_view()}
                        </select>
                    </label>
                    {text("Price a month ₹", form, "price")}
                    <div><span class="label">"Modules"</span><ModulePicker all=all chosen=chosen/></div>
                    {limit_fields(limits)}
                    {has.then(|| tick("Start when this month ends", form, "later"))}
                    <div class="row-end">
                        <button class="btn" on:click=move |_| editing.set(false)>"Cancel"</button>
                        <button class="btn primary" disabled=move || busy.get() on:click=keep>"Save plan"</button>
                    </div>
                </div>
            </Show>
            {has.then(|| view! { <BillList bills=Signal::derive(move || bills.clone()) named=false busy=busy error=error changed=Callback::new(move |()| changed.run("Bill closed".into()))/> })}
        </div>
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub email: String,
}

#[component]
pub fn OpenToHelp(company: String, people: Vec<Person>, changed: Callback<String>) -> impl IntoView {
    let id = StoredValue::new(company);
    let first = people.iter().find(|p| p.email.starts_with("owner")).or(people.first()).map(|p| p.id.clone()).unwrap_or_default();
    let form = RwSignal::new(json!({"user_id": first, "reason": "", "change": false}));
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let go = move |_| {
        send(format!("/platform/companies/{}/help", id.get_value()), form.get_untracked(), busy, error, move |v| {
            // The code is after the #, which browsers never send to a server.
            if let Some(code) = v["code"].as_str() {
                api::open(&format!("/help#{code}"));
                changed.run("Opened in a new tab".into());
            }
        });
    };
    view! {
        <div class="panel"><div class="section">
            <span class="section-title">"Open to help"</span>
            <p class="muted">"See what one of its staff sees. The company finds your name and reason in Settings, Activity."</p>
            <label class="field"><span>"As"</span>
                <select class="input" on:change=move |ev| form.update(|f| f["user_id"] = json!(event_target_value(&ev)))>
                    {people.into_iter().map(|p| {
                        let i = p.id.clone();
                        view! { <option value=p.id selected=move || get_str(form, "user_id") == i>{format!("{} ({})", p.name, p.email)}</option> }
                    }).collect_view()}
                </select>
            </label>
            {text("Why", form, "reason")}
            {tick("Let me change things (30 minutes)", form, "change")}
            <ErrorNote error=error/>
            <div class="row-end"><button class="btn primary" disabled=move || busy.get() on:click=go>"Open"</button></div>
        </div></div>
    }
}

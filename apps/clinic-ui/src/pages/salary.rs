//! Staff records and salary (doc 13 §3 and §4): what each person is paid, the month's salary from draft to paid, slips.

use super::attendance::{MonthPick, days_text, how_long, month_name, short_day};
use super::bills::today;
use super::leave::{Human, long_day};
use super::settings::{Sheet, get_str, loading, opts, save, select, text, text_with, tick};
use super::stock::get;
use crate::api::{self, Data};
use clinicflow_domain::payroll::{Extra, Pay, Per, Time};
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, Icon, initials, parse_rupees, rs};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

fn no() -> Signal<bool> {
    Signal::derive(|| false)
}

fn plain(paise: i64) -> String {
    if paise % 100 == 0 { (paise / 100).to_string() } else { format!("{}.{:02}", paise / 100, paise % 100) }
}

// ---------------------------------------------------------------- the staff record

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Paper {
    id: String,
    name: String,
    number: Option<String>,
    expires_on: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Record {
    designation: Option<String>,
    joined_on: Option<String>,
    left_on: Option<String>,
    address: Option<String>,
    emergency_contact: Option<String>,
    bank_hint: Option<String>,
    documents: Vec<Paper>,
}

#[component]
pub fn RecordsTab(see_bank: bool) -> impl IntoView {
    let people = RwSignal::new(None::<Vec<Human>>);
    let error = RwSignal::new(None::<String>);
    let open = RwSignal::new(None::<Human>);
    get("/staff-people".into(), people, error);
    view! {
        <ErrorNote error=error/>
        <div class="panel"><div class="list">{move || match people.get() {
            None => loading(),
            Some(v) if v.is_empty() => view! { <Empty title="Nobody yet" hint="Add staff in Settings."/> }.into_any(),
            Some(v) => v.into_iter().map(|p| {
                let to = p.clone();
                view! { <button class="li" on:click=move |_| open.set(Some(to.clone()))><span class="avatar">{initials(&p.name)}</span><span class="grow"><strong>{p.name}</strong><div class="sub">{p.role}</div></span></button> }
            }).collect_view().into_any(),
        }}</div></div>
        {move || open.get().map(|p| view! { <RecordSheet person=p see_bank=see_bank on_close=Callback::new(move |()| open.set(None))/> })}
    }
}

#[component]
fn RecordSheet(person: Human, see_bank: bool, on_close: Callback<()>) -> impl IntoView {
    let id = StoredValue::new(person.id.clone());
    let data = RwSignal::new(None::<Record>);
    let (busy, error) = (RwSignal::new(false), RwSignal::new(None::<String>));
    let form = RwSignal::new(Value::Null);
    let bank = RwSignal::new(json!({"holder": "", "bank": "", "account": "", "ifsc": ""}));
    let change_bank = RwSignal::new(false);
    let shown = RwSignal::new(None::<String>);
    let paper = RwSignal::new(None::<Value>);
    let load = move || get(format!("/staff-records/{}", id.get_value()), data, error);
    load();
    // Filled once: a paper added later must not undo what is being typed.
    Effect::new(move |_| {
        if let Some(r) = data.get().filter(|_| form.with_untracked(Value::is_null)) {
            form.set(json!({"designation": r.designation, "joined_on": r.joined_on, "left_on": r.left_on, "address": r.address, "emergency_contact": r.emergency_contact}));
        }
    });
    let see = move |_| {
        spawn_local(async move {
            match api::get::<Data<Value>>(&format!("/staff-records/{}/bank", id.get_value())).await {
                Ok(d) => {
                    let part = |k: &str| d.data[k].as_str().unwrap_or_default().to_owned();
                    shown.set(Some(format!("{}, {}, account {}, IFSC {}", part("holder"), part("bank"), part("account"), part("ifsc"))));
                }
                Err(e) => error.set(Some(e)),
            }
        })
    };
    view! {
        <Sheet title=person.name.clone() on_close=on_close>
            {move || if form.with(Value::is_null) { view! { <div class="sheet-body"><div>{(error.get().is_none()).then(loading)}<ErrorNote error=error/></div></div> }.into_any() } else { view! {
                <div class="sheet-body"><div>
                    {text("Work title", form, "designation")}
                    <div class="set-two">{text_with("Joined on", form, "joined_on", "date", "", no())}{text_with("Left on", form, "left_on", "date", "Only when they stop working here.", no())}</div>
                    {text("Address", form, "address")}
                    {text("In an emergency, call", form, "emergency_contact")}
                    <span class="label">"Bank account for salary"</span>
                    {move || if change_bank.get() { view! {
                        {text("Name on the account", bank, "holder")}{text("Bank", bank, "bank")}
                        <div class="set-two">{text_with("Account number", bank, "account", "text", "Empty: remove the account.", no())}{text("IFSC code", bank, "ifsc")}</div>
                    }.into_any() } else { view! {
                        <div class="row"><span class="grow">{move || shown.get().or_else(|| data.with(|d| d.as_ref().and_then(|d| d.bank_hint.clone()))).unwrap_or_else(|| "Not given".into())}</span>
                            {move || (see_bank && shown.get().is_none() && data.with(|d| d.as_ref().is_some_and(|d| d.bank_hint.is_some()))).then(|| view! { <button class="btn small" on:click=see>"Show"</button> })}
                            <button class="btn small" on:click=move |_| change_bank.set(true)>"Change"</button></div>
                    }.into_any() }}
                    <span class="label">"Documents"</span>
                    <div class="list">{move || data.get().map(|d| d.documents.into_iter().map(|x| {
                        let v = json!({"id": x.id, "name": x.name, "number": x.number, "expires_on": x.expires_on});
                        let old = x.expires_on.as_ref().is_some_and(|e| *e < today());
                        let until = x.expires_on.as_ref().map(|e| format!("{} {}, {}", if old { "Ran out" } else { "Valid until" }, long_day(e), &e[..4]));
                        view! { <button class="li" on:click=move |_| paper.set(Some(v.clone()))><span class="grow"><strong>{x.name}</strong><div class="sub">{x.number}</div></span>{until.map(|u| view! { <Badge tone=if old { "bad" } else { "muted" }>{u}</Badge> })}</button> }
                    }).collect_view())}</div>
                    <button class="btn small" on:click=move |_| paper.set(Some(json!({"id": "", "name": "", "number": "", "expires_on": ""})))><Icon name="plus"/>"Add document"</button>
                    <ErrorNote error=error/>
                </div></div>
                <div class="sheet-foot"><button class="btn" on:click=move |_| on_close.run(())>"Cancel"</button>
                    <button class="btn primary" disabled=move || busy.get() on:click=move |_| {
                        let mut body = form.get_untracked();
                        if change_bank.get_untracked() { body["bank"] = bank.get_untracked(); }
                        save(format!("/staff-records/{}", id.get_value()), body, busy, error, move |_: Value| on_close.run(()));
                    }>"Save"</button></div>
            }.into_any() }}
        </Sheet>
        {move || paper.get().map(|p| {
            let old = StoredValue::new(p["id"].as_str().unwrap_or_default().to_owned());
            let form = RwSignal::new(p);
            let (busy, error) = (RwSignal::new(false), RwSignal::new(None::<String>));
            view! {
                <Sheet title="Document" on_close=Callback::new(move |_| paper.set(None))>
                    <div class="sheet-body"><div>
                        {text_with("What is it?", form, "name", "text", "For example: Nursing council registration.", no())}
                        {text("Number", form, "number")}
                        {text_with("Valid until", form, "expires_on", "date", "You are reminded 30 days before.", no())}
                        <ErrorNote error=error/>
                    </div></div>
                    <div class="sheet-foot">
                        {(!old.get_value().is_empty()).then(|| view! { <button class="btn danger" disabled=move || busy.get() on:click=move |_| {
                            save(format!("/staff-records/{}/documents/{}/remove", id.get_value(), old.get_value()), json!({}), busy, error, move |_: Value| { paper.set(None); load(); });
                        }>"Remove"</button> })}
                        <button class="btn primary" disabled=move || busy.get() on:click=move |_| {
                            save(format!("/staff-records/{}/documents", id.get_value()), form.get_untracked(), busy, error, move |_: Value| { paper.set(None); load(); });
                        }>"Save"</button></div>
                </Sheet>
            }
        })}
    }
}

// ---------------------------------------------------------------- salary

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct PayFrom {
    from_month: String,
    pay: Pay,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Advance {
    id: String,
    amount: i64,
    monthly: i64,
    given_on: String,
    note: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Person {
    id: String,
    name: String,
    role: String,
    pay: Vec<PayFrom>,
    advances: Vec<Advance>,
    owes: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Run {
    id: String,
    month: String,
    status: String,
    approved_name: Option<String>,
    cancel_reason: Option<String>,
    total: i64,
    people: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Line {
    user_id: String,
    name: String,
    pay: Pay,
    time: Time,
    base: i64,
    overtime: i64,
    allowances: i64,
    deductions: i64,
    advance: i64,
    adjust: i64,
    net: i64,
    adjust_note: Option<String>,
    payout: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct RunPage {
    #[serde(flatten)]
    run: Run,
    lines: Vec<Line>,
    problems: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Named {
    id: String,
    name: String,
}

fn state(s: &str) -> (&'static str, &'static str) {
    match s {
        "draft" => ("warn", "To check"),
        "approved" => ("info", "Approved, to pay"),
        "paid" => ("ok", "Paid"),
        _ => ("muted", "Cancelled"),
    }
}

fn heads(n: i64) -> String {
    if n == 1 { "1 person".into() } else { format!("{n} people") }
}

fn pay_text(p: &Pay) -> String {
    let per = match p.per {
        Per::Month => "a month",
        Per::Day => "a day",
        Per::Hour => "an hour",
    };
    format!("{} {per}", rs(p.amount))
}

fn time_text(l: &Line) -> String {
    let t = &l.time;
    match l.pay.per {
        Per::Month if t.unpaid_halves == 0 && t.employed_days == t.month_days => "Full month".into(),
        Per::Month => {
            let mut v = vec![];
            if t.employed_days < t.month_days {
                v.push(format!("here {} of {} days", t.employed_days, t.month_days));
            }
            if t.unpaid_halves > 0 {
                v.push(format!("{} without pay", days_text(t.unpaid_halves)));
            }
            v.join(", ")
        }
        Per::Day => format!("{} worked, {} leave", days_text(t.worked_halves), days_text(t.leave_halves)),
        Per::Hour => format!("{} worked", how_long(t.worked_min)),
    }
}

#[component]
pub fn SalaryTab() -> impl IntoView {
    let runs = RwSignal::new(None::<Vec<Run>>);
    let people = RwSignal::new(None::<Vec<Person>>);
    let accounts = RwSignal::new(None::<Vec<Named>>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let see = RwSignal::new(None::<String>);
    let person = RwSignal::new(None::<Person>);
    let last = clinicflow_domain::booking::add_days(&format!("{}-01", &today()[..7]), -1).unwrap_or_default();
    let this = today()[..7].to_owned();
    let month = RwSignal::new(last.get(..7).unwrap_or(&this).to_owned());
    let load = move || {
        get("/salary".into(), runs, error);
        get("/salary/people".into(), people, error);
    };
    load();
    get("/salary/accounts".into(), accounts, error);
    view! {
        <ErrorNote error=error/>
        {move || match see.get() {
            Some(id) => view! { <RunView id=id accounts=accounts back=Callback::new(move |()| { see.set(None); load(); })/> }.into_any(),
            None => {
                let this = this.clone();
                view! {
                    <div class="set-two shifts">
                        <div class="panel">
                            <div class="section spread"><span class="section-title">"Each month"</span></div>
                            <div class="section"><div class="row"><MonthPick month=month latest=Signal::derive(move || month.get() >= this)/>
                                <button class="btn primary" disabled=move || busy.get() on:click=move |_| {
                                    save("/salary".into(), json!({"month": month.get_untracked()}), busy, error, move |v: Value| see.set(v["id"].as_str().map(Into::into)));
                                }>"Work out salaries"</button></div></div>
                            <div class="list">{move || match runs.get() {
                                None => if error.get().is_some() { ().into_any() } else { loading() },
                                Some(v) if v.is_empty() => view! { <Empty title="No salaries yet" hint="Set each person's pay, then work out the month when it is over."/> }.into_any(),
                                Some(v) => v.into_iter().map(|r| {
                                    let (tone, label) = state(&r.status);
                                    let id = r.id.clone();
                                    let sub = if r.status == "draft" { String::new() } else { format!("{}, {}", heads(r.people), rs(r.total)) };
                                    view! { <button class="li" on:click=move |_| see.set(Some(id.clone()))><span class="grow"><strong>{month_name(&r.month)}</strong><div class="sub">{sub}</div></span><Badge tone=tone>{label}</Badge></button> }
                                }).collect_view().into_any(),
                            }}</div>
                        </div>
                        <div class="panel">
                            <div class="section"><span class="section-title">"Pay and advances"</span></div>
                            <div class="list">{move || people.get().map(|v| v.into_iter().map(|p| {
                                let now = p.pay.iter().find(|x| x.from_month.as_str() <= &today()[..7]).or(p.pay.first());
                                let pay = now.map(|x| pay_text(&x.pay));
                                let to = p.clone();
                                let sub = if p.owes > 0 { format!("{}, advance {}", p.role, rs(p.owes)) } else { p.role.clone() };
                                view! { <button class="li" on:click=move |_| person.set(Some(to.clone()))><span class="grow"><strong>{p.name}</strong><div class="sub">{sub}</div></span>
                                    {match pay { Some(x) => view! { <span class="num">{x}</span> }.into_any(), None => view! { <span class="muted">"No pay set"</span> }.into_any() }}</button> }
                            }).collect_view())}</div>
                        </div>
                    </div>
                }.into_any()
            }
        }}
        {move || person.get().map(|p| view! { <PaySheet person=p accounts=accounts on_close=Callback::new(move |done: bool| { person.set(None); if done { load(); } })/> })}
    }
}

/// The names and amounts of one list of allowances or deductions.
fn extras(title: &'static str, list: RwSignal<Vec<(String, String)>>) -> impl IntoView {
    view! {
        <span class="label">{title}</span>
        {move || (0..list.with(Vec::len)).map(|i| view! {
            <div class="row">
                <input class="input grow" aria-label=format!("{title}: name") placeholder="Name" prop:value=list.with_untracked(|l| l[i].0.clone()) on:input=move |ev| list.update_untracked(|l| l[i].0 = event_target_value(&ev))/>
                <input class="input" style="width:120px" inputmode="decimal" aria-label=format!("{title}: rupees") placeholder="₹" prop:value=list.with_untracked(|l| l[i].1.clone()) on:input=move |ev| list.update_untracked(|l| l[i].1 = event_target_value(&ev))/>
                <button class="btn icon small" aria-label="Remove" on:click=move |_| list.update(|l| { l.remove(i); })>"×"</button>
            </div>
        }).collect_view()}
        <div><button class="btn small" on:click=move |_| list.update(|l| l.push(Default::default()))><Icon name="plus"/>"Add"</button></div>
    }
}

fn read(list: RwSignal<Vec<(String, String)>>) -> Option<Vec<Extra>> {
    list.get_untracked()
        .into_iter()
        .filter(|(n, a)| !n.trim().is_empty() || !a.trim().is_empty())
        .map(|(n, a)| Some(Extra { name: n.trim().into(), amount: parse_rupees(&a)? }))
        .collect()
}

#[component]
fn PaySheet(person: Person, accounts: RwSignal<Option<Vec<Named>>>, on_close: Callback<bool>) -> impl IntoView {
    let id = StoredValue::new(person.id.clone());
    let now = person.pay.first().map(|p| p.pay.clone()).unwrap_or_default();
    let per = match now.per {
        Per::Month => "month",
        Per::Day => "day",
        Per::Hour => "hour",
    };
    let money = |p: i64| if p == 0 { String::new() } else { plain(p) };
    let form = RwSignal::new(json!({"per": per, "amount": money(now.amount), "overtime": money(now.overtime_hour), "from_month": today()[..7].to_owned()}));
    let list = |v: &[Extra]| RwSignal::new(v.iter().map(|e| (e.name.clone(), plain(e.amount))).collect::<Vec<_>>());
    let (plus, minus) = (list(&now.allowances), list(&now.deductions));
    let (busy, error) = (RwSignal::new(false), RwSignal::new(None::<String>));
    let from: Vec<(String, String)> = accounts.get_untracked().unwrap_or_default().into_iter().map(|a| (a.id, a.name)).collect();
    let adv = RwSignal::new(json!({"amount": "", "monthly": "", "day": today(), "account": from.first().map(|f| f.0.clone()), "note": ""}));
    let giving = RwSignal::new(false);
    let old: Vec<String> = person.pay.iter().map(|p| format!("{} from {}", pay_text(&p.pay), month_name(&p.from_month))).collect();
    let submit = move |_| {
        let (Some(amount), Some(allowances), Some(deductions)) = (parse_rupees(&get_str(form, "amount")), read(plus), read(minus)) else {
            error.set(Some("Write the amounts in rupees".into()));
            return;
        };
        let over = get_str(form, "overtime");
        let Some(overtime) = (if over.trim().is_empty() { Some(0) } else { parse_rupees(&over) }) else {
            error.set(Some("Write the overtime in rupees".into()));
            return;
        };
        let body = json!({"from_month": get_str(form, "from_month"), "pay": {"per": get_str(form, "per"), "amount": amount, "overtime_hour": overtime, "allowances": allowances, "deductions": deductions}});
        save(format!("/salary/people/{}/pay", id.get_value()), body, busy, error, move |_: Value| on_close.run(true));
    };
    let give = move |_| {
        let mut body = adv.get_untracked();
        let (Some(a), Some(m)) = (parse_rupees(&get_str(adv, "amount")), parse_rupees(&get_str(adv, "monthly"))) else {
            error.set(Some("Write the amounts in rupees".into()));
            return;
        };
        (body["amount"], body["monthly"]) = (json!(a), json!(m));
        save(format!("/salary/people/{}/advance", id.get_value()), body, busy, error, move |_: Value| on_close.run(true));
    };
    let advances = StoredValue::new(person.advances.clone());
    let owes = person.owes;
    let from = StoredValue::new(from);
    view! {
        <Sheet title=person.name.clone() on_close=Callback::new(move |_| on_close.run(false))>
            {move || if giving.get() { view! {
                <div class="sheet-body"><div>
                    <div class="set-two">{text("Advance in rupees", adv, "amount")}{text("Take back each month", adv, "monthly")}</div>
                    <div class="set-two">{text_with("Given on", adv, "day", "date", "", no())}{select("Paid from", adv, "account", from.get_value())}</div>
                    {text("Note", adv, "note")}
                    <ErrorNote error=error/>
                </div></div>
                <div class="sheet-foot"><button class="btn" on:click=move |_| { error.set(None); giving.set(false); }>"Back"</button>
                    <button class="btn primary" disabled=move || busy.get() on:click=give>"Give advance"</button></div>
            }.into_any() } else { view! {
                <div class="sheet-body"><div>
                    <div class="set-two">{select("Paid by the", form, "per", opts(&[("month", "Month"), ("day", "Day worked"), ("hour", "Hour worked")]))}{text("Pay in rupees", form, "amount")}</div>
                    <div class="set-two">{text_with("Overtime, for each hour", form, "overtime", "text", "Only overtime you approved in attendance.", no())}{text_with("From", form, "from_month", "month", "Months already approved do not change.", no())}</div>
                    {extras("Allowances each month", plus)}
                    {extras("Deductions each month (PF, ESI, tax)", minus)}
                    {(!old.is_empty()).then(|| view! { <p class="muted small">{old.join(". ")}</p> })}
                    <span class="label">{if owes > 0 { format!("Advances, {} still to take back", rs(owes)) } else { "Advances".into() }}</span>
                    <div class="list">{advances.get_value().into_iter().map(|a| {
                        let aid = StoredValue::new(a.id.clone());
                        view! { <div class="li"><div class="grow"><strong>{rs(a.amount)}</strong><div class="sub">{format!("{} {}, {} each month", long_day(&a.given_on), &a.given_on[..4], rs(a.monthly))}{a.note.clone().map(|n| format!(". {n}"))}</div></div>
                            {(owes > 0).then(|| view! { <button class="btn small" disabled=move || busy.get() on:click=move |_| {
                                save(format!("/salary/advances/{}/cancel", aid.get_value()), json!({}), busy, error, move |_: Value| on_close.run(true));
                            }>"Undo"</button> })}</div> }
                    }).collect_view()}</div>
                    <div><button class="btn small" on:click=move |_| { error.set(None); giving.set(true); }>"Give an advance"</button></div>
                    <ErrorNote error=error/>
                </div></div>
                <div class="sheet-foot"><button class="btn" on:click=move |_| on_close.run(false)>"Cancel"</button>
                    <button class="btn primary" disabled=move || busy.get() on:click=submit>"Save pay"</button></div>
            }.into_any() }}
        </Sheet>
    }
}

#[component]
fn RunView(id: String, accounts: RwSignal<Option<Vec<Named>>>, back: Callback<()>) -> impl IntoView {
    let id = StoredValue::new(id);
    let data = RwSignal::new(None::<RunPage>);
    let (busy, error) = (RwSignal::new(false), RwSignal::new(None::<String>));
    let line = RwSignal::new(None::<Line>);
    let ask = RwSignal::new(None::<&'static str>);
    let load = move || get(format!("/salary/{}", id.get_value()), data, error);
    load();
    view! {
        <div class="toolbar"><button class="btn" on:click=move |_| back.run(())>"‹ All months"</button>
            <strong>{move || data.with(|d| d.as_ref().map(|d| format!("Salaries, {}", month_name(&d.run.month))))}</strong></div>
        <ErrorNote error=error/>
        {move || {
            let Some(p) = data.get() else { return if error.get().is_some() { ().into_any() } else { view! { <div class="panel">{loading()}</div> }.into_any() } };
            let (tone, label) = state(&p.run.status);
            let status = p.run.status.clone();
            let (draft, ready, total) = (status == "draft", p.problems.is_empty(), p.run.total);
            let live = status != "cancelled";
            view! {
                {(!p.problems.is_empty()).then(|| view! { <div class="note warn"><b>"Before you can approve"</b><ul>{p.problems.into_iter().map(|x| view! { <li>{x}</li> }).collect_view()}</ul></div> })}
                {p.run.cancel_reason.clone().filter(|r| !r.is_empty()).map(|r| view! { <div class="note">{format!("Cancelled: {r}")}</div> })}
                <div class="panel">
                    <div class="section spread"><div><Badge tone=tone>{label}</Badge>{p.run.approved_name.clone().map(|n| view! { <span class="muted small">{format!(" by {n}")}</span> })}</div>
                        <div>{format!("{}, ", heads(p.run.people))}<b class="num">{rs(total)}</b></div></div>
                    <div class="list">{p.lines.into_iter().map(|l| {
                        let to = l.clone();
                        view! { <button class="li" on:click=move |_| line.set(Some(to.clone()))><span class="grow"><strong>{l.name.clone()}</strong><div class="sub">{format!("{}. {}", pay_text(&l.pay), time_text(&l))}</div></span><b class="mono">{rs(l.net)}</b></button> }
                    }).collect_view()}</div>
                    {live.then(|| view! { <div class="section"><div class="row">
                        {draft.then(|| view! { <button class="btn primary" disabled=move || busy.get() || !ready on:click=move |_| {
                            save(format!("/salary/{}/approve", id.get_value()), json!({"total": total}), busy, error, move |_: Value| load());
                        }>{format!("Approve {}", rs(total))}</button> })}
                        {(status == "approved").then(|| view! { <button class="btn primary" on:click=move |_| ask.set(Some("pay"))>"Mark as paid"</button> })}
                        <button class="btn" on:click=move |_| ask.set(Some(if draft { "drop" } else { "cancel" }))>{if draft { "Discard" } else { "Cancel this salary" }}</button>
                    </div></div> })}
                </div>
                {draft.then(|| view! { <p class="muted small">"Approving closes the month: attendance and leave in it cannot change any more."</p> })}
            }.into_any()
        }}
        {move || line.get().map(|l| {
            let (draft, slip) = data.with_untracked(|d| d.as_ref().map(|d| (d.run.status == "draft", ["approved", "paid"].contains(&d.run.status.as_str()))).unwrap_or_default());
            view! { <LineSheet run=id.get_value() line=l draft=draft slip=slip on_close=Callback::new(move |done: bool| { line.set(None); if done { load(); } })/> }
        })}
        {move || ask.get().map(|what| {
            let from: Vec<(String, String)> = accounts.get_untracked().unwrap_or_default().into_iter().map(|a| (a.id, a.name)).collect();
            let form = RwSignal::new(json!({"account": from.first().map(|f| f.0.clone()), "day": today(), "reason": ""}));
            let paid = data.with_untracked(|d| d.as_ref().is_some_and(|d| d.run.status == "paid"));
            let (busy, error) = (RwSignal::new(false), RwSignal::new(None::<String>));
            let pay = what == "pay";
            view! {
                <Sheet title=match what { "pay" => "Mark as paid", "drop" => "Discard this draft", _ => "Cancel this salary" } on_close=Callback::new(move |_| ask.set(None))>
                    <div class="sheet-body"><div>
                        {match what {
                            "pay" => view! {
                                <p>"Pay everyone from your bank or in cash first. This only writes it down: one expense for each clinic, and everyone gets their slip."</p>
                                <div class="set-two">{select("Paid from", form, "account", from)}{text_with("Paid on", form, "day", "date", "", no())}</div>
                            }.into_any(),
                            "drop" => view! { <p>"Nothing was paid. Changes you wrote for single people are lost."</p> }.into_any(),
                            _ => view! {
                                <p>{if paid { "The month opens again. The money already paid is kept as an advance for each person, and taken back from their next salary." } else { "The month opens again, so attendance and pay can be corrected." }}</p>
                                {text("Why?", form, "reason")}
                            }.into_any(),
                        }}
                        <ErrorNote error=error/>
                    </div></div>
                    <div class="sheet-foot"><button class="btn" on:click=move |_| ask.set(None)>"Back"</button>
                        <button class="btn primary" disabled=move || busy.get() on:click=move |_| {
                            let path = if pay { "pay" } else { "cancel" };
                            save(format!("/salary/{}/{path}", id.get_value()), form.get_untracked(), busy, error, move |_: Value| { ask.set(None); if what == "drop" { back.run(()) } else { load() } });
                        }>{match what { "pay" => "Paid", "drop" => "Discard", _ => "Cancel this salary" }}</button></div>
                </Sheet>
            }
        })}
    }
}

#[component]
fn LineSheet(run: String, line: Line, draft: bool, slip: bool, on_close: Callback<bool>) -> impl IntoView {
    let path = StoredValue::new((run, line.user_id.clone()));
    let form = RwSignal::new(json!({
        "less": line.adjust < 0, "amount": if line.adjust == 0 { String::new() } else { plain(line.adjust.abs()) }, "note": line.adjust_note.clone().unwrap_or_default(),
    }));
    let (busy, error) = (RwSignal::new(false), RwSignal::new(None::<String>));
    let mut rows = vec![("Salary for the days paid".to_owned(), line.base)];
    if line.overtime != 0 {
        rows.push((format!("Overtime, {}", how_long(line.time.overtime_min)), line.overtime));
    }
    if line.allowances != 0 {
        rows.push(("Allowances".into(), line.allowances));
    }
    if line.adjust != 0 {
        rows.push((line.adjust_note.clone().unwrap_or_else(|| "Change".into()), line.adjust));
    }
    if line.deductions != 0 {
        rows.push(("Deductions".into(), -line.deductions));
    }
    if line.advance != 0 {
        rows.push(("Advance taken back".into(), -line.advance));
    }
    let open = move |_| {
        spawn_local(async move {
            let (run, user) = path.get_value();
            match api::get::<Data<Value>>(&format!("/salary/{run}/slips/{user}")).await {
                Ok(d) => api::open(d.data["url"].as_str().unwrap_or_default()),
                Err(e) => error.set(Some(e)),
            }
        })
    };
    view! {
        <Sheet title=line.name.clone() on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body"><div>
                <p class="muted">{format!("{}. {}", pay_text(&line.pay), time_text(&line))}</p>
                <div class="list">{rows.into_iter().map(|(k, v)| view! { <div class="li"><span class="grow">{k}</span><span class="mono">{rs(v)}</span></div> }).collect_view()}
                    <div class="li"><strong class="grow">"To pay"</strong><b class="mono">{rs(line.net)}</b></div></div>
                {(line.payout > 0).then(|| view! { <p class="muted small">{format!("Also {} waiting in Payouts, not part of this salary.", rs(line.payout))}</p> })}
                {draft.then(|| view! {
                    <span class="label">"Something more or less this month"</span>
                    {text("Rupees", form, "amount")}{tick("Take it off the salary", form, "less")}{text_with("What for?", form, "note", "text", "It is on the salary slip.", no())}
                })}
                <ErrorNote error=error/>
            </div></div>
            <div class="sheet-foot">
                {slip.then(|| view! { <button class="btn primary" on:click=open>"Salary slip"</button> })}
                {draft.then(|| view! { <button class="btn primary" disabled=move || busy.get() on:click=move |_| {
                    let typed = get_str(form, "amount");
                    let Some(n) = (if typed.trim().is_empty() { Some(0) } else { parse_rupees(&typed) }) else { error.set(Some("Write the amount in rupees".into())); return };
                    let less = form.with_untracked(|f| f["less"].as_bool().unwrap_or(false));
                    let (run, user) = path.get_value();
                    save(format!("/salary/{run}/adjust"), json!({"user_id": user, "amount": if less { -n } else { n }, "note": get_str(form, "note")}), busy, error, move |_: Value| on_close.run(true));
                }>"Save"</button> })}
            </div>
        </Sheet>
    }
}

/// For the week ahead on My attendance.
pub(super) fn week_view(week: Vec<(String, String)>) -> impl IntoView {
    // Without a shift there is nothing to say about a day.
    let week: Vec<_> = week.into_iter().filter(|w| !w.1.is_empty()).collect();
    (!week.is_empty()).then(|| {
        view! {
            <div class="panel"><div class="list-head">"The week ahead"</div><div class="list">{week.into_iter().map(|(d, what)| view! {
                <div class="li"><strong class="grow">{short_day(&d)}</strong><span>{what}</span></div>
            }).collect_view()}</div></div>
        }
    })
}

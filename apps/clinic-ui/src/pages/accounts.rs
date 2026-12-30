//! Bank and cash accounts (mock-up docs/mockups/accounts.html, port step 14a): what is in each, a statement with a
//! running balance, and moving money between them.

use super::bills::today;
use super::reports::{download, long_day};
use super::settings::{Sheet, loading, opts, save, select, text, text_with, tick};
use super::stock::get;
use crate::app::Ctx;
use clinicflow_ui_kit::{Empty, ErrorNote, parse_rupees, rs};
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Account {
    id: String,
    name: String,
    kind: String,
    opening_balance: i64,
    is_active: i64,
    #[serde(default)]
    balance: i64,
    #[serde(default)]
    ways: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Entry {
    day: String,
    what: String,
    detail: String,
    amount: i64,
    balance: i64,
    #[serde(default)]
    move_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Statement {
    account: Account,
    from: String,
    to: String,
    before: i64,
    money_in: i64,
    money_out: i64,
    balance: i64,
    entries: Vec<Entry>,
}

const WAYS: [(&str, &str); 5] = [("cash", "Cash"), ("upi", "UPI"), ("card", "Card"), ("bank", "Bank transfer and cheque"), ("online", "Online payment")];

fn plain(paise: i64) -> String {
    format!("{}{}.{:02}", if paise < 0 { "-" } else { "" }, paise.abs() / 100, paise.abs() % 100)
}

fn csv(s: &Statement) -> String {
    let cell = |t: &str| format!("\"{}\"", t.replace('"', "\"\""));
    let mut out = format!("Day,What,Details,In,Out,Balance\n{},Balance before,,,,{}\n", s.from, plain(s.before));
    for e in &s.entries {
        let (i, o) = if e.amount >= 0 { (plain(e.amount), String::new()) } else { (String::new(), plain(-e.amount)) };
        out.push_str(&format!("{},{},{},{i},{o},{}\n", e.day, cell(&e.what), cell(&e.detail), plain(e.balance)));
    }
    out
}

#[derive(Clone, PartialEq)]
enum Open {
    No,
    Move,
    Ways,
    Edit(Option<Account>),
    /// A move that was really an expense.
    Expense(String),
}

#[component]
pub(crate) fn Accounts() -> impl IntoView {
    let admin = expect_context::<Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.is_admin()));
    let spends = expect_context::<Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.has("expenses") && s.can("expenses.approve")));
    let list = RwSignal::new(None::<Vec<Account>>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let shown = RwSignal::new("cash".to_string());
    let from = RwSignal::new(format!("{}-01", today().get(..7).unwrap_or("")));
    let to = RwSignal::new(today());
    let paper = RwSignal::new(None::<Statement>);
    let open = RwSignal::new(Open::No);
    let again = RwSignal::new(0);
    Effect::new(move |_| {
        again.track();
        get("/accounts".into(), list, error);
    });
    Effect::new(move |_| {
        again.track();
        error.set(None);
        get(format!("/accounts/{}/statement?from={}&to={}", shown.get(), from.get(), to.get()), paper, error);
    });
    let done = move || {
        open.set(Open::No);
        again.update(|n| *n += 1);
    };
    view! {
        <ErrorNote error=error/>
        <div class="panel no-print">
            {move || match list.get() {
                None => loading(),
                Some(v) => v.into_iter().filter(|a| a.is_active == 1 || a.balance != 0).map(|a| {
                    let (id, id2, edit) = (a.id.clone(), a.id.clone(), a.clone());
                    let ways = a.ways.iter().filter_map(|w| WAYS.iter().find(|x| x.0 == w)).map(|x| x.1).collect::<Vec<_>>().join(", ");
                    view! {
                        <div class="li" class:picked=move || shown.get() == id>
                            <button class="plink grow" on:click=move |_| shown.set(id2.clone())>
                                <strong>{a.name.clone()}</strong>
                                <div class="sub">{if a.is_active == 0 { "Not in use".into() } else { ways }}</div>
                            </button>
                            <b class="mono" class:neg=a.balance < 0>{rs(a.balance)}</b>
                            {admin.then(|| view! { <button class="btn small" on:click=move |_| open.set(Open::Edit(Some(edit.clone())))>"Edit"</button> })}
                        </div>
                    }
                }).collect_view().into_any(),
            }}
            <div class="section row-end">
                {admin.then(|| view! {
                    <button class="btn" on:click=move |_| open.set(Open::Ways)>"Where payments go"</button>
                    <button class="btn" on:click=move |_| open.set(Open::Edit(None))>"Add account"</button>
                })}
                <button class="btn primary" on:click=move |_| open.set(Open::Move)>"Move money"</button>
            </div>
        </div>
        <div class="bill-filters no-print">
            <label class="inline-field">"From"<input class="input" type="date" prop:value=move || from.get() on:change=move |ev| from.set(event_target_value(&ev))/></label>
            <label class="inline-field">"To"<input class="input" type="date" prop:value=move || to.get() on:change=move |ev| to.set(event_target_value(&ev))/></label>
        </div>
        {move || match paper.get() {
            None => loading(),
            Some(s) => {
                let file = s.clone();
                view! {
                    <div class="panel">
                        <div class="section spread">
                            <div><h2>{s.account.name.clone()}</h2><p class="muted">{format!("{} to {}", long_day(&s.from), long_day(&s.to))}</p></div>
                            <div class="row-end no-print">
                                <button class="btn" on:click=move |_| { if let Some(w) = web_sys::window() { let _ = w.print(); } }>"Print"</button>
                                <button class="btn" on:click=move |_| download(&format!("{} {} to {}.csv", file.account.name, file.from, file.to), &csv(&file))>"Download CSV"</button>
                            </div>
                        </div>
                        <dl class="strip">
                            <div><dt>"Before"</dt><dd class="num">{rs(s.before)}</dd></div>
                            <div><dt>"In"</dt><dd class="num">{rs(s.money_in)}</dd></div>
                            <div><dt>"Out"</dt><dd class="num">{rs(s.money_out)}</dd></div>
                            <div><dt>"At the end"</dt><dd class="num">{rs(s.balance)}</dd></div>
                        </dl>
                        {if s.entries.is_empty() {
                            view! { <Empty title="No money in or out" hint="Try other days."/> }.into_any()
                        } else {
                            view! {
                                <div class="table-wrap"><table class="grid">
                                    <thead><tr><th>"Day"</th><th>"What"</th><th class="num hide-sm">"In"</th><th class="num hide-sm">"Out"</th><th class="num only-sm">"Amount"</th><th class="num">"Balance"</th></tr></thead>
                                    <tbody>{s.entries.into_iter().map(|e| {
                                        let out = e.amount < 0;
                                        view! {
                                            <tr>
                                                <td>{super::bookings::day_text(&e.day)}</td>
                                                <td>{e.what.clone()}<div class="sub">{e.detail}</div>
                                                    {e.move_id.clone().filter(|_| spends && e.what == "Money out").map(|id| view! { <button class="btn link small no-print"
                                                        on:click=move |_| open.set(Open::Expense(id.clone()))>"Make it an expense"</button> })}
                                                    {e.move_id.map(|id| view! { <button class="btn link small no-print" disabled=move || busy.get()
                                                        on:click=move |_| save(format!("/accounts/moves/{id}/cancel"), json!({}), busy, error, move |_| done())>"Cancel this"</button> })}</td>
                                                <td class="num hide-sm">{(!out).then(|| rs(e.amount))}</td>
                                                <td class="num hide-sm">{out.then(|| rs(-e.amount))}</td>
                                                <td class="num only-sm" class:neg=out>{rs(e.amount)}</td>
                                                <td class="num">{rs(e.balance)}</td>
                                            </tr>
                                        }
                                    }).collect_view()}</tbody>
                                </table></div>
                            }.into_any()
                        }}
                        <p class="section muted small">"Card and online payments show what is left after the fee the bank or gateway keeps."</p>
                    </div>
                }.into_any()
            }
        }}
        {move || {
            let accounts = list.get_untracked().unwrap_or_default();
            let close = Callback::new(move |()| open.set(Open::No));
            match open.get() {
                Open::No => ().into_any(),
                Open::Move => view! { <MoveSheet accounts=accounts on_close=close done=Callback::new(move |()| done())/> }.into_any(),
                Open::Expense(id) => view! { <super::expenses::FromMove move_id=id on_close=close done=Callback::new(move |()| done())/> }.into_any(),
                Open::Ways => view! { <WaysSheet accounts=accounts on_close=close done=Callback::new(move |()| done())/> }.into_any(),
                Open::Edit(a) => view! { <EditSheet account=a on_close=close done=Callback::new(move |()| done())/> }.into_any(),
            }
        }}
    }
}

fn in_use(accounts: &[Account]) -> Vec<(String, String)> {
    accounts.iter().filter(|a| a.is_active == 1).map(|a| (a.id.clone(), a.name.clone())).collect()
}

#[component]
fn MoveSheet(accounts: Vec<Account>, on_close: Callback<()>, done: Callback<()>) -> impl IntoView {
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let form = RwSignal::new(json!({"from": "cash", "to": "bank", "amount": "", "day": today(), "note": "", "reference": ""}));
    let with = move |outside: &str| {
        let mut v = in_use(&accounts);
        v.push((String::new(), outside.into()));
        v
    };
    let go = move |_| {
        let mut body: Value = form.get_untracked();
        let Some(paise) = parse_rupees(body["amount"].as_str().unwrap_or("")) else {
            error.set(Some("Give the amount".into()));
            return;
        };
        body["amount"] = json!(paise);
        save("/accounts/moves".into(), body, busy, error, move |_| done.run(()));
    };
    view! {
        <Sheet title="Move money" on_close=on_close>
            <div class="sheet-body">
                <ErrorNote error=error/>
                {select("From", form, "from", with("Money from outside"))}
                {select("To", form, "to", with("Left the clinic"))}
                {text("Amount in rupees", form, "amount")}
                {text_with("Day", form, "day", "date", "", Signal::derive(|| false))}
                {text("What for", form, "note")}
                {text("Slip or reference no. (optional)", form, "reference")}
            </div>
            <div class="sheet-foot"><button class="btn primary" disabled=move || busy.get() on:click=go>"Save"</button></div>
        </Sheet>
    }
}

#[component]
fn WaysSheet(accounts: Vec<Account>, on_close: Callback<()>, done: Callback<()>) -> impl IntoView {
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let now: serde_json::Map<String, Value> =
        WAYS.iter().filter_map(|(w, _)| accounts.iter().find(|a| a.ways.iter().any(|x| x == w)).map(|a| ((*w).to_string(), json!(a.id)))).collect();
    let form = RwSignal::new(Value::Object(now));
    let list = in_use(&accounts);
    view! {
        <Sheet title="Where payments go" on_close=on_close>
            <div class="sheet-body">
                <ErrorNote error=error/>
                {WAYS.iter().map(|(w, label)| select(label, form, w, list.clone())).collect_view()}
                <p class="muted small">"From now on. Money already taken stays in the account it went to."</p>
            </div>
            <div class="sheet-foot"><button class="btn primary" disabled=move || busy.get()
                on:click=move |_| save("/accounts/ways".into(), form.get_untracked(), busy, error, move |_| done.run(()))>"Save"</button></div>
        </Sheet>
    }
}

#[component]
fn EditSheet(account: Option<Account>, on_close: Callback<()>, done: Callback<()>) -> impl IntoView {
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let title = if account.is_some() { "Edit account" } else { "Add account" };
    let form = RwSignal::new(match account {
        Some(a) => json!({"id": a.id, "name": a.name, "kind": a.kind, "opening_balance": plain(a.opening_balance), "is_active": a.is_active == 1}),
        None => json!({"name": "", "kind": "bank", "opening_balance": "0", "is_active": true}),
    });
    let go = move |_| {
        let mut body: Value = form.get_untracked();
        let given = body["opening_balance"].as_str().unwrap_or("").trim().to_owned();
        // An overdrawn account starts below zero.
        let (sign, digits) = given.strip_prefix('-').map_or((1, given.as_str()), |r| (-1, r));
        let Some(paise) = parse_rupees(if digits.is_empty() { "0" } else { digits }) else {
            error.set(Some("Give what was in it at the start".into()));
            return;
        };
        body["opening_balance"] = json!(sign * paise);
        save("/accounts".into(), body, busy, error, move |_| done.run(()));
    };
    view! {
        <Sheet title=title on_close=on_close>
            <div class="sheet-body">
                <ErrorNote error=error/>
                {text("Name", form, "name")}
                {select("Kind", form, "kind", opts(&[("bank", "Bank account"), ("cash", "Cash"), ("wallet", "Wallet")]))}
                {text("In it before ClinicFlow (rupees)", form, "opening_balance")}
                {tick("In use", form, "is_active")}
            </div>
            <div class="sheet-foot"><button class="btn primary" disabled=move || busy.get() on:click=go>"Save"</button></div>
        </Sheet>
    }
}

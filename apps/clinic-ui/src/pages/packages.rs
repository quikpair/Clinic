//! Bills → Packages (mock-up docs/mockups/packages-and-approvals.html, port step 7d): health packages, services
//! billed together at one price. The editor shows how the price is shared on the bill.

use super::reports::Clinic;
use super::settings::save;
use super::stock::get;
use crate::model::Service;
use clinicflow_domain::billing::split_price;
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, Icon, Stepper, parse_rupees, rs};
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::json;

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Item {
    service_id: String,
    name: String,
    list_price: i64,
    quantity: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Package {
    id: String,
    name: String,
    price: i64,
    is_active: bool,
    list_total: i64,
    items: Vec<Item>,
    /// Empty: every clinic.
    #[serde(default)]
    clinic_ids: Vec<String>,
}

#[component]
pub fn PackagesPart() -> impl IntoView {
    let data = RwSignal::new(None::<Vec<Package>>);
    let services = RwSignal::new(None::<Vec<Service>>);
    let error = RwSignal::new(None::<String>);
    // None = list only; Some(None) = new package; Some(Some(p)) = change p.
    let open = RwSignal::new(None::<Option<Package>>);
    let load = move || get("/billing/packages?all=true".into(), data, error);
    load();
    get("/billing/services".into(), services, error);
    let clinics = RwSignal::new(None::<Vec<Clinic>>);
    get("/billing/packages/clinics".into(), clinics, error);
    view! {
        <div class="bill-filters">
            <span class="muted grow">"Services billed together at one price"</span>
            <button class="btn primary" on:click=move |_| open.set(Some(None))>"New package"</button>
        </div>
        <ErrorNote error=error/>
        <div class="lab-split" style="--cols:minmax(180px,1.2fr) minmax(240px,3fr) 120px 120px 100px" class:has-open=move || open.get().is_some()>
            <div class="panel lab-list">
                {move || match data.get() {
                    None => view! { <p class="section muted">"Loading…"</p> }.into_any(),
                    Some(v) if v.is_empty() => view! { <Empty title="No packages yet" hint="A package bills several services at one price, like a health check."/> }.into_any(),
                    Some(v) => view! {
                        <div class="thead" aria-hidden="true"><span>"Package"</span><span>"What is in it"</span><span class="end">"One by one"</span><span class="end">"Price"</span><span></span></div>
                        <div class="list" role="list">
                            {v.into_iter().map(|p| {
                                let inside = p.items.iter().map(|i| i.name.clone()).collect::<Vec<_>>().join(", ");
                                let (pick, id2) = (p.clone(), p.id.clone());
                                view! {
                                    <button class="li trow" role="listitem" class:sel=move || open.get().flatten().is_some_and(|o| o.id == id2) on:click=move |_| open.set(Some(Some(pick.clone())))>
                                        <span class="grow" class:muted=!p.is_active><strong>{p.name.clone()}</strong>
                                            <div class="sub side">{inside.clone()}</div></span>
                                        <span class="x">{inside}</span>
                                        <span class="x end num">{rs(p.list_total)}</span>
                                        <span class="pair"><b class="end num">{rs(p.price)}</b>{(!p.is_active).then(|| view! { <Badge tone="">"Stopped"</Badge> })}</span>
                                    </button>
                                }
                            }).collect_view()}
                        </div>
                    }.into_any(),
                }}
            </div>
            {move || open.get().map(|p| view! {
                <Editor package=p services=services clinics=clinics close=Callback::new(move |_| open.set(None)) saved=Callback::new(move |_| { open.set(None); load(); })/>
            })}
        </div>
    }
}

#[component]
fn Editor(
    package: Option<Package>,
    services: RwSignal<Option<Vec<Service>>>,
    clinics: RwSignal<Option<Vec<Clinic>>>,
    close: Callback<()>,
    saved: Callback<()>,
) -> impl IntoView {
    let id = package.as_ref().map(|p| p.id.clone());
    let name = RwSignal::new(package.as_ref().map(|p| p.name.clone()).unwrap_or_default());
    let price = RwSignal::new(package.as_ref().map(|p| rs(p.price).replace(['₹', ','], "")).unwrap_or_default());
    let active = RwSignal::new(package.as_ref().is_none_or(|p| p.is_active));
    let items = RwSignal::new(package.as_ref().map(|p| p.items.clone()).unwrap_or_default());
    // Ticked clinics; none: every clinic.
    let at = RwSignal::new(package.as_ref().map(|p| p.clinic_ids.clone()).unwrap_or_default());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let pick = RwSignal::new(String::new());
    let title = package.as_ref().map(|p| p.name.clone()).unwrap_or_else(|| "New package".into());
    let add = move |sid: String| {
        if let Some(s) = services.get_untracked().unwrap_or_default().into_iter().find(|s| s.id == sid) {
            items.update(|v| {
                if let Some(i) = v.iter_mut().find(|i| i.service_id == s.id) {
                    i.quantity += 1;
                } else {
                    v.push(Item { service_id: s.id, name: s.name, list_price: s.default_price, quantity: 1 });
                }
            });
        }
        pick.set(String::new());
    };
    let shares = move || {
        let v = items.get();
        let p = parse_rupees(&price.get()).unwrap_or(0);
        split_price(p, &v.iter().map(|i| i.list_price * i.quantity).collect::<Vec<_>>())
    };
    let list_total = move || items.with(|v| v.iter().map(|i| i.list_price * i.quantity).sum::<i64>());
    let id = StoredValue::new(id);
    let go = move |stop: bool| {
        let Some(paise) = parse_rupees(&price.get_untracked()) else {
            error.set(Some("Give the package price".into()));
            return;
        };
        let body = json!({
            "name": name.get_untracked(),
            "price": paise,
            "is_active": active.get_untracked() && !stop,
            "clinic_ids": at.get_untracked(),
            "items": items.get_untracked().iter().map(|i| json!({"service_id": i.service_id, "quantity": i.quantity})).collect::<Vec<_>>(),
        });
        match id.get_value() {
            Some(id) => save(format!("/billing/packages/{id}"), body, busy, error, move |_| saved.run(())),
            None => save("/billing/packages".into(), body, busy, error, move |_| saved.run(())),
        }
    };
    view! {
        <div class="panel lab-order">
            <button class="btn small ghost only-phone" on:click=move |_| close.run(())><Icon name="back"/>"All packages"</button>
            <div class="section"><h2>{title}</h2></div>
            <ErrorNote error=error/>
            <div class="section">
                <div class="fields">
                    <div class="field"><label for="pk-name">"Name"</label>
                        <input id="pk-name" class="input" autocomplete="off" prop:value=move || name.get() on:input=move |ev| name.set(event_target_value(&ev))/></div>
                    <div class="field"><label for="pk-price">"Price (before GST)"</label>
                        <input id="pk-price" class="input" inputmode="decimal" prop:value=move || price.get() on:input=move |ev| price.set(event_target_value(&ev))/></div>
                </div>
                <div class="field"><label for="pk-add">"Add a service"</label>
                    <select id="pk-add" class="input" prop:value=move || pick.get() on:change=move |ev| add(event_target_value(&ev))>
                        <option value="">"Pick one"</option>
                        {move || services.get().unwrap_or_default().into_iter().map(|s| view! { <option value=s.id.clone()>{format!("{}, {}", s.name, rs(s.default_price))}</option> }).collect_view()}
                    </select></div>
                {move || clinics.get().filter(|c| c.len() > 1).map(|list| view! {
                    <fieldset class="field">
                        <legend class="label">"Offered at"</legend>
                        <div class="switch-list">
                            <label class="check"><input type="checkbox" prop:checked=move || at.with(Vec::is_empty) on:change=move |ev| { at.set(vec![]); event_target::<web_sys::HtmlInputElement>(&ev).set_checked(true); }/>"All clinics"</label>
                            {list.into_iter().map(|c| {
                                let (a, b) = (c.id.clone(), c.id);
                                view! {
                                    <label class="check"><input type="checkbox" prop:checked=move || at.with(|v| v.contains(&a)) on:change=move |ev| {
                                        let on = event_target_checked(&ev);
                                        at.update(|v| { v.retain(|x| *x != b); if on { v.push(b.clone()); } });
                                    }/>{c.name}</label>
                                }
                            }).collect_view()}
                        </div>
                    </fieldset>
                })}
            </div>
            {move || {
                let v = items.get();
                if v.is_empty() {
                    return view! { <p class="section muted">"Add the services in the package."</p> }.into_any();
                }
                let sh = shares();
                view! {
                    <div class="table-wrap"><table class="grid">
                        <thead><tr><th>"Service"</th><th>"Qty"</th><th class="num hide-sm">"List"</th><th class="num">"On the bill"</th><th></th></tr></thead>
                        <tbody>
                            {v.into_iter().zip(sh).enumerate().map(|(n, (i, share))| view! {
                                <tr>
                                    <td>{i.name.clone()}</td>
                                    <td><Stepper value=i.quantity min=1 label="Quantity" on_change=Callback::new(move |q| items.update(|v| v[n].quantity = q))/></td>
                                    <td class="num hide-sm">{rs(i.list_price * i.quantity)}</td>
                                    <td class="num">{rs(share)}</td>
                                    <td class="num"><button class="btn small ghost" aria-label=format!("Remove {}", i.name) on:click=move |_| items.update(|v| { v.remove(n); })>"✕"</button></td>
                                </tr>
                            }).collect_view()}
                            <tr class="total-row"><td colspan="2"><b>"Total"</b></td><td class="num hide-sm">{rs(list_total())}</td>
                                <td class="num"><b>{rs(parse_rupees(&price.get()).unwrap_or(0))}</b></td><td></td></tr>
                        </tbody>
                    </table></div>
                }.into_any()
            }}
            <div class="section">
                <p class="muted small">"The price is shared by list price, so reports by service stay right. GST is added per service. When the package is billed, its tests and scans go to Lab and Scans, already on the bill."</p>
                <div class="row-end">
                    {move || id.get_value().is_some().then(|| if active.get() {
                        view! { <button class="btn" disabled=move || busy.get() on:click=move |_| go(true)>"Stop package"</button> }.into_any()
                    } else {
                        view! { <button class="btn" on:click=move |_| active.set(true)>"Offer again"</button> }.into_any()
                    })}
                    <button class="btn primary" disabled=move || busy.get() on:click=move |_| go(false)>"Save"</button>
                </div>
            </div>
        </div>
    }
}

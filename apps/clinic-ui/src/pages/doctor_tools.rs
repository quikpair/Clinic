//! Favourite prescriptions, order sets and extra note forms: the parts of the consultation that use them, and
//! Settings › Doctor's templates (mock-up docs/mockups/doctor-tools.html).

use super::settings::{Sheet, get_str, loading, opts, save, select, text, tick};
use super::stock::get;
use clinicflow_domain::prescription::dose_words;
use clinicflow_ui_kit::{Badge, ErrorNote, Icon};
use leptos::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct FavMed {
    #[serde(default)]
    pub medicine_id: Option<String>,
    pub medicine_name: String,
    #[serde(default)]
    pub morning: i64,
    #[serde(default)]
    pub noon: i64,
    #[serde(default)]
    pub night: i64,
    #[serde(default)]
    pub duration_days: i64,
    #[serde(default)]
    pub instructions: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Favourite {
    id: String,
    name: String,
    items: Vec<FavMed>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Item {
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub morning: i64,
    #[serde(default)]
    pub noon: i64,
    #[serde(default)]
    pub night: i64,
    #[serde(default)]
    pub days: i64,
    #[serde(default)]
    pub instructions: String,
}

impl Item {
    fn words(&self) -> String {
        match self.kind.as_str() {
            "lab" => format!("Lab: {}", self.name),
            "scan" => format!("Scan: {}", self.name),
            "medicine" => {
                let dose = format!("{}-{}-{}", self.morning, self.noon, self.night);
                let days = if self.days > 0 { format!(", {} days", self.days) } else { String::new() };
                format!("Medicine: {}, {}{days}", self.name, dose_words(&dose))
            }
            _ => format!("Advice: {}", self.name),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct OrderSet {
    id: String,
    name: String,
    #[serde(default)]
    speciality: Option<String>,
    items: Vec<Item>,
    is_active: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Field {
    pub label: String,
    pub kind: String,
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub options: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct NoteForm {
    id: String,
    name: String,
    #[serde(default)]
    speciality: Option<String>,
    fields: Vec<Field>,
    is_active: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Tools {
    pub favourites: Vec<Favourite>,
    pub order_sets: Vec<OrderSet>,
    pub forms: Vec<NoteForm>,
}

/// The filled form as kept in the note.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Filled {
    form_id: String,
    name: String,
    answers: Vec<Answer>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
struct Answer {
    label: String,
    #[serde(default)]
    unit: String,
    answer: String,
}

impl Filled {
    pub fn read(json: &Option<String>) -> Option<Filled> {
        serde_json::from_str(json.as_deref()?).ok()
    }
}

/// Rows for a finished note.
pub fn filled_rows(f: Filled) -> impl IntoView {
    let said = f
        .answers
        .into_iter()
        .filter(|a| !a.answer.is_empty())
        .map(|a| format!("{}: {} {}", a.label, a.answer, a.unit).trim_end().to_owned())
        .collect::<Vec<_>>();
    view! { <div><dt>{f.name}</dt><dd><ul class="plain">{said.into_iter().map(|s| view! { <li>{s}</li> }).collect_view()}</ul></dd></div> }
}

/// My favourites and Save as favourite, under the medicines.
#[component]
pub fn Favourites(tools: RwSignal<Option<Tools>>, #[prop(into)] now: Callback<(), Vec<FavMed>>, on_use: Callback<Vec<FavMed>>) -> impl IntoView {
    let open = RwSignal::new(false);
    let naming = RwSignal::new(false);
    let name = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let take = move |v: Value| {
        if let Ok(f) = serde_json::from_value::<Vec<Favourite>>(v) {
            tools.update(|t| {
                if let Some(t) = t {
                    t.favourites = f;
                }
            });
        }
    };
    let keep = move |_| {
        let items = now.run(());
        if items.is_empty() {
            error.set(Some("Write the medicines first".into()));
            return;
        }
        save("/doctor-tools/favourites".into(), json!({"name": name.get_untracked(), "items": items}), busy, error, move |v: Value| {
            take(v);
            naming.set(false);
            name.set(String::new());
            open.set(true);
        });
    };
    let has = move || tools.with(|t| t.as_ref().is_some_and(|t| !t.favourites.is_empty()));
    view! {
        <ErrorNote error=error/>
        <div class="row">
            <Show when=has><button class="btn small ghost" aria-expanded=move || open.get().to_string() on:click=move |_| open.update(|o| *o = !*o)>"My favourites"</button></Show>
            <button class="btn small ghost" aria-expanded=move || naming.get().to_string() on:click=move |_| naming.update(|o| *o = !*o)>"Save as favourite"</button>
        </div>
        <Show when=move || naming.get()>
            <div class="inline-form">
                <input class="input" placeholder="Name, e.g. Viral fever, adult" aria-label="Name of the favourite" prop:value=move || name.get() on:input=move |ev| name.set(event_target_value(&ev))/>
                <button class="btn small primary" disabled=move || busy.get() || name.get().trim().is_empty() on:click=keep>"Save"</button>
            </div>
        </Show>
        <Show when=move || open.get() && has()>
            <div class="list picks">
                {move || tools.get().unwrap_or_default().favourites.into_iter().map(|f| {
                    let id = f.id.clone();
                    let items = f.items.clone();
                    let what = f.items.iter().map(|m| m.medicine_name.clone()).collect::<Vec<_>>().join(", ");
                    view! {
                        <div class="li">
                            <span class="grow"><strong>{f.name.clone()}</strong><div class="sub">{what}</div></span>
                            <button class="btn small" on:click=move |_| { on_use.run(items.clone()); open.set(false); }>"Use"</button>
                            <button class="btn icon ghost" aria-label=format!("Remove {}", f.name) on:click=move |_| save(format!("/doctor-tools/favourites/{id}/remove"), json!({}), busy, error, take)><Icon name="close"/></button>
                        </div>
                    }
                }).collect_view()}
            </div>
        </Show>
    }
}

/// Choose a set, untick what is not needed, add. Nothing is ordered until the visit is completed.
#[component]
pub fn OrderSets(tools: RwSignal<Option<Tools>>, on_add: Callback<Vec<Item>>) -> impl IntoView {
    let chosen = RwSignal::new(String::new());
    let off = RwSignal::new(Vec::<usize>::new());
    let items =
        move || tools.with(|t| t.as_ref().and_then(|t| t.order_sets.iter().find(|s| s.id == chosen.get())).map(|s| s.items.clone())).unwrap_or_default();
    view! {
        <Show when=move || tools.with(|t| t.as_ref().is_some_and(|t| !t.order_sets.is_empty()))>
            <fieldset class="field">
                <legend class="label">"Order set"</legend>
                <select class="input" aria-label="Order set" prop:value=move || chosen.get() on:change=move |ev| { off.set(vec![]); chosen.set(event_target_value(&ev)); }>
                    <option value="">"None"</option>
                    {move || tools.get().unwrap_or_default().order_sets.into_iter().map(|s| view! { <option value=s.id>{s.name}</option> }).collect_view()}
                </select>
                <Show when=move || !chosen.get().is_empty()>
                    <div class="set-items">
                        {move || items().into_iter().enumerate().map(|(i, x)| view! {
                            <label class="check"><input type="checkbox" checked=true on:change=move |ev| { let on = event_target_checked(&ev); off.update(|o| { o.retain(|n| *n != i); if !on { o.push(i); } }); }/>{x.words()}</label>
                        }).collect_view()}
                    </div>
                    <div class="row">
                        <button class="btn small primary" on:click=move |_| {
                            let no = off.get_untracked();
                            on_add.run(untrack(items).into_iter().enumerate().filter(|(i, _)| !no.contains(i)).map(|(_, x)| x).collect());
                            chosen.set(String::new());
                        }>"Add to this visit"</button>
                        <span class="muted small">"Ordered when you complete the visit."</span>
                    </div>
                </Show>
            </fieldset>
        </Show>
    }
}

/// The extra form of the note. `value`: the form's id and the answers in the order of its questions.
#[component]
pub fn ExtraForm(tools: RwSignal<Option<Tools>>, value: RwSignal<Option<(String, Vec<String>)>>, dirty: RwSignal<bool>, was: Option<Filled>) -> impl IntoView {
    // The saved answers, once the forms are here.
    let was = StoredValue::new(was);
    Effect::new(move |_| {
        let (Some(t), Some(w)) = (tools.get(), was.get_value()) else { return };
        was.set_value(None);
        if let Some(f) = t.forms.iter().find(|f| f.id == w.form_id) {
            let a = f.fields.iter().map(|q| w.answers.iter().find(|a| a.label == q.label).map(|a| a.answer.clone()).unwrap_or_default()).collect();
            value.set(Some((w.form_id.clone(), a)));
        }
    });
    let id = Memo::new(move |_| value.with(|v| v.as_ref().map(|v| v.0.clone()).unwrap_or_default()));
    let pick = move |ev| {
        let v = event_target_value(&ev);
        let n = tools.with_untracked(|t| t.as_ref().and_then(|t| t.forms.iter().find(|f| f.id == v)).map(|f| f.fields.len()));
        value.set(n.map(|n| (v, vec![String::new(); n])));
        dirty.set(true);
    };
    let fields = move || tools.with(|t| t.as_ref().and_then(|t| t.forms.iter().find(|f| f.id == id.get())).map(|f| f.fields.clone())).unwrap_or_default();
    view! {
        <Show when=move || tools.with(|t| t.as_ref().is_some_and(|t| !t.forms.is_empty()))>
            <fieldset class="field">
                <legend class="label">"Extra form"</legend>
                <select class="input" aria-label="Extra form" prop:value=move || id.get() on:change=pick>
                    <option value="">"None"</option>
                    {move || tools.get().unwrap_or_default().forms.into_iter().map(|f| { let i = f.id.clone(); view! { <option value=f.id selected=move || id.get() == i>{f.name}</option> } }).collect_view()}
                </select>
                {move || fields().into_iter().enumerate().map(|(i, q)| {
                    let now = value.with_untracked(|v| v.as_ref().and_then(|v| v.1.get(i).cloned())).unwrap_or_default();
                    let set = move |t: String| {
                        value.update(|v| if let Some(a) = v.as_mut().and_then(|v| v.1.get_mut(i)) { *a = t });
                        dirty.set(true);
                    };
                    let label = if q.unit.is_empty() { q.label.clone() } else { format!("{} ({})", q.label, q.unit) };
                    let choices = match q.kind.as_str() { "yes_no" => vec!["Yes".to_owned(), "No".into()], "choice" => q.options.clone(), _ => vec![] };
                    view! {
                        <label class="field"><span>{label}</span>
                            {if choices.is_empty() {
                                let kind = if q.kind == "number" { "number" } else { "text" };
                                view! { <input class="input" type=kind step="any" value=now on:input=move |ev| set(event_target_value(&ev))/> }.into_any()
                            } else {
                                view! {
                                    <select class="input" on:change=move |ev| set(event_target_value(&ev))>
                                        <option value="">"Not asked"</option>
                                        {choices.into_iter().map(|c| { let on = c == now; view! { <option value=c.clone() selected=on>{c.clone()}</option> } }).collect_view()}
                                    </select>
                                }.into_any()
                            }}
                        </label>
                    }
                }).collect_view()}
            </fieldset>
        </Show>
    }
}

// ---------------------------------------------------------------- settings

#[component]
pub fn TemplatesPart() -> impl IntoView {
    let sets = RwSignal::new(None::<Vec<OrderSet>>);
    let forms = RwSignal::new(None::<Vec<NoteForm>>);
    let error = RwSignal::new(None::<String>);
    let set_open = RwSignal::new(None::<Option<OrderSet>>);
    let form_open = RwSignal::new(None::<Option<NoteForm>>);
    let load = move || {
        get("/admin/order-sets".into(), sets, error);
        get("/admin/note-forms".into(), forms, error);
    };
    load();
    let close = Callback::new(move |changed: bool| {
        set_timeout(
            move || {
                set_open.set(None);
                form_open.set(None);
            },
            std::time::Duration::ZERO,
        );
        if changed {
            load();
        }
    });
    let count = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    let line = |speciality: Option<String>, n: String| speciality.map(|s| format!("{s}, {n}")).unwrap_or(n);
    view! {
        <ErrorNote error=error/>
        <div class="panel">
            <div class="section spread"><span class="section-title">"Order sets"</span>
                <button class="btn small" on:click=move |_| set_open.set(Some(None))><Icon name="plus"/>"New order set"</button></div>
            {move || match sets.get() {
                None => loading(),
                Some(v) => view! { <div class="list">{v.into_iter().map(|s| {
                    let s2 = s.clone();
                    view! {
                        <button class="li" on:click=move |_| set_open.set(Some(Some(s2.clone())))>
                            <span class="grow"><strong>{s.name}</strong><div class="sub">{line(s.speciality, count(s.items.len(), "line"))}</div></span>
                            {(!s.is_active).then(|| view! { <Badge tone="plain">"Not in use"</Badge> })}
                        </button>
                    }
                }).collect_view()}</div> }.into_any(),
            }}
        </div>
        <div class="panel">
            <div class="section spread"><span class="section-title">"Extra forms in the note"</span>
                <button class="btn small" on:click=move |_| form_open.set(Some(None))><Icon name="plus"/>"New form"</button></div>
            {move || match forms.get() {
                None => loading(),
                Some(v) => view! { <div class="list">{v.into_iter().map(|f| {
                    let f2 = f.clone();
                    view! {
                        <button class="li" on:click=move |_| form_open.set(Some(Some(f2.clone())))>
                            <span class="grow"><strong>{f.name}</strong><div class="sub">{line(f.speciality, count(f.fields.len(), "question"))}</div></span>
                            {(!f.is_active).then(|| view! { <Badge tone="plain">"Not in use"</Badge> })}
                        </button>
                    }
                }).collect_view()}</div> }.into_any(),
            }}
        </div>
        {move || set_open.get().map(|s| view! { <SetSheet set=s on_close=close/> })}
        {move || form_open.get().map(|f| view! { <FormSheet form=f on_close=close/> })}
    }
}

fn head(name: &str, speciality: &Option<String>, on: bool) -> RwSignal<Value> {
    RwSignal::new(json!({"name": name, "speciality": speciality.clone().unwrap_or_default(), "active": on}))
}

#[component]
fn SetSheet(set: Option<OrderSet>, on_close: Callback<bool>) -> impl IntoView {
    let form = set.as_ref().map(|s| head(&s.name, &s.speciality, s.is_active)).unwrap_or_else(|| head("", &None, true));
    let row = |x: &Item| {
        RwSignal::new(
            json!({"kind": x.kind, "name": x.name, "dose": format!("{}-{}-{}", x.morning, x.noon, x.night), "days": x.days.to_string(), "instructions": x.instructions}),
        )
    };
    let blank = Item { kind: "lab".into(), ..Default::default() };
    let rows = RwSignal::new(set.as_ref().map(|s| s.items.iter().map(row).collect::<Vec<_>>()).unwrap_or_else(|| vec![row(&blank)]));
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let path = set.as_ref().map(|s| format!("/admin/order-sets/{}", s.id)).unwrap_or_else(|| "/admin/order-sets".into());
    let title = if set.is_some() { "Order set" } else { "New order set" };
    let keep = move |_| {
        let mut items = Vec::new();
        for r in rows.get_untracked() {
            let mut x = Item { kind: get_str(r, "kind"), name: get_str(r, "name").trim().to_owned(), ..Default::default() };
            if x.name.is_empty() {
                continue;
            }
            if x.kind == "medicine" {
                let dose: Vec<i64> = get_str(r, "dose").split('-').filter_map(|n| n.trim().parse().ok()).collect();
                let [a, b, c] = dose[..] else {
                    return error.set(Some(format!("{}: write the dose as 1-0-1", x.name)));
                };
                (x.morning, x.noon, x.night) = (a, b, c);
                x.days = get_str(r, "days").trim().parse().unwrap_or(0);
                x.instructions = get_str(r, "instructions");
            }
            items.push(x);
        }
        let f = form.get_untracked();
        save(
            path.clone(),
            json!({"name": f["name"], "speciality": f["speciality"], "items": items, "is_active": f["active"]}),
            busy,
            error,
            move |_: Value| on_close.run(true),
        );
    };
    view! {
        <Sheet title=title on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body">
                <div>{text("Name", form, "name")}{text("Speciality", form, "speciality")}{tick("In use", form, "active")}</div>
                <For each=move || rows.get() key=|r| *r let:r>
                    <div class="tool-row">
                        <div class="two">
                            {select("Kind", r, "kind", opts(&[("lab", "Lab test"), ("scan", "Scan"), ("medicine", "Medicine"), ("advice", "Advice")]))}
                            {text("Name", r, "name")}
                        </div>
                        <Show when=move || get_str(r, "kind") == "medicine">
                            <div class="two">{text("Dose, e.g. 1-0-1", r, "dose")}{text("Days", r, "days")}</div>
                            {text("Instructions", r, "instructions")}
                        </Show>
                        <button class="btn small ghost" on:click=move |_| rows.update(|v| v.retain(|x| *x != r))>"Remove this line"</button>
                    </div>
                </For>
                <button class="btn small" on:click=move |_| rows.update(|v| v.push(row(&Item { kind: "lab".into(), ..Default::default() })))><Icon name="plus"/>"Add a line"</button>
                <p class="muted small">"Use the names from your lab and scan lists, so they can be ordered."</p>
                <ErrorNote error=error/>
            </div>
            <div class="sheet-foot"><button class="btn primary" disabled=move || busy.get() on:click=keep>"Save"</button></div>
        </Sheet>
    }
}

#[component]
fn FormSheet(form: Option<NoteForm>, on_close: Callback<bool>) -> impl IntoView {
    let top = form.as_ref().map(|f| head(&f.name, &f.speciality, f.is_active)).unwrap_or_else(|| head("", &None, true));
    let row = |x: &Field| RwSignal::new(json!({"label": x.label, "kind": x.kind, "unit": x.unit, "options": x.options.join(", ")}));
    let blank = Field { kind: "text".into(), ..Default::default() };
    let rows = RwSignal::new(form.as_ref().map(|f| f.fields.iter().map(row).collect::<Vec<_>>()).unwrap_or_else(|| vec![row(&blank)]));
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let path = form.as_ref().map(|f| format!("/admin/note-forms/{}", f.id)).unwrap_or_else(|| "/admin/note-forms".into());
    let title = if form.is_some() { "Form" } else { "New form" };
    let keep = move |_| {
        let fields: Vec<Field> = rows
            .get_untracked()
            .into_iter()
            .map(|r| Field {
                label: get_str(r, "label"),
                kind: get_str(r, "kind"),
                unit: get_str(r, "unit"),
                options: get_str(r, "options").split(',').map(|o| o.trim().to_owned()).filter(|o| !o.is_empty()).collect(),
            })
            .filter(|f| !f.label.trim().is_empty())
            .collect();
        let f = top.get_untracked();
        save(
            path.clone(),
            json!({"name": f["name"], "speciality": f["speciality"], "fields": fields, "is_active": f["active"]}),
            busy,
            error,
            move |_: Value| on_close.run(true),
        );
    };
    view! {
        <Sheet title=title on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body">
                <div>{text("Name", top, "name")}{text("Speciality", top, "speciality")}{tick("In use", top, "active")}</div>
                <For each=move || rows.get() key=|r| *r let:r>
                    <div class="tool-row">
                        <div class="two">
                            {text("Question", r, "label")}
                            {select("Answer", r, "kind", opts(&[("text", "Words"), ("number", "Number"), ("yes_no", "Yes or no"), ("choice", "One of a list")]))}
                        </div>
                        <Show when=move || get_str(r, "kind") == "number">{text("Unit, e.g. cm", r, "unit")}</Show>
                        <Show when=move || get_str(r, "kind") == "choice">{text("Choices, with commas between", r, "options")}</Show>
                        <button class="btn small ghost" on:click=move |_| rows.update(|v| v.retain(|x| *x != r))>"Remove this question"</button>
                    </div>
                </For>
                <button class="btn small" on:click=move |_| rows.update(|v| v.push(row(&Field { kind: "text".into(), ..Default::default() })))><Icon name="plus"/>"Add a question"</button>
                <p class="muted small">"Notes already written keep their old questions and answers."</p>
                <ErrorNote error=error/>
            </div>
            <div class="sheet-foot"><button class="btn primary" disabled=move || busy.get() on:click=keep>"Save"</button></div>
        </Sheet>
    }
}

//! What patients are asked when they book online or on WhatsApp (mock-up docs/mockups/booking-steps.html, port step
//! 13): the steps, their rules, answers, and the same steps as a WhatsApp form. No I/O.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

fn is_false(b: &bool) -> bool {
    !*b
}

/// One step. Which fields count depends on `kind`:
/// patient | specialty | doctor | date | time | question | consent | payment.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Block {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    /// patient: ask only the name of someone new.
    #[serde(skip_serializing_if = "is_false")]
    pub name_only: bool,
    /// doctor: do not ask when there is only one.
    #[serde(skip_serializing_if = "is_false")]
    pub skip_if_one: bool,
    /// date: how many days ahead can be picked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub days_ahead: Option<i64>,
    /// time: choose | next_available | request.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub mode: String,
    /// question: what is asked. consent: what is agreed to.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// question: text | number | date | yes_no | single_choice | multi_choice.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub answer: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// question: may not be left out. payment: the booking waits for the money.
    #[serde(skip_serializing_if = "is_false")]
    pub required: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub help: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub link: String,
    /// payment: fee | fixed | percent.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub amount: String,
    /// payment: paise for a fixed amount, whole percent for a part of the fee.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hold_minutes: Option<i64>,
}

/// Shown once the visit is booked.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Confirmation {
    pub view_booking: bool,
    pub clinic_details: bool,
    pub note: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Steps {
    pub blocks: Vec<Block>,
    pub confirmation: Confirmation,
}

/// An answer kept with the booking.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub question: String,
    pub answer: String,
}

pub const HOLD_MINUTES: i64 = 15;
pub const MAX_QUESTIONS: usize = 10;

fn block(kind: &str) -> Block {
    Block { id: kind.into(), kind: kind.into(), ..Default::default() }
}

/// A new step as the settings screen adds it.
pub fn fresh(kind: &str, taken: &[Block]) -> Block {
    let mut b = block(kind);
    match kind {
        "date" => b.days_ahead = Some(14),
        "time" => b.mode = "choose".into(),
        "question" => {
            b.answer = "text".into();
            b.required = true;
        }
        "consent" => b.text = "I agree that the clinic may keep and use these details for my care.".into(),
        "payment" => {
            b.amount = "fee".into();
            b.required = true;
            b.hold_minutes = Some(HOLD_MINUTES);
        }
        _ => {}
    }
    if taken.iter().any(|t| t.id == b.id) {
        b.id = (2..).map(|n| format!("{kind}_{n}")).find(|id| taken.iter().all(|t| &t.id != id)).unwrap_or_default();
    }
    b
}

/// What is asked while nothing is published.
pub fn built_in() -> Steps {
    let mut date = block("date");
    date.days_ahead = Some(30);
    let mut time = block("time");
    time.mode = "choose".into();
    Steps {
        blocks: vec![block("patient"), block("doctor"), date, time],
        confirmation: Confirmation { view_booking: true, clinic_details: true, note: String::new() },
    }
}

/// Ready-made steps to start from: simple | detailed | quick.
pub fn preset(name: &str) -> Vec<Block> {
    let mut doctor = block("doctor");
    doctor.skip_if_one = true;
    let date = fresh("date", &[]);
    let time = fresh("time", &[]);
    match name {
        "quick" => vec![doctor, Block { mode: "next_available".into(), ..time }, block("patient")],
        "detailed" => vec![
            block("specialty"),
            doctor,
            date,
            time,
            Block { id: "reason".into(), text: "What is the visit for?".into(), ..fresh("question", &[]) },
            Block { id: "first_visit".into(), text: "Is this your first visit?".into(), answer: "yes_no".into(), ..fresh("question", &[]) },
            block("patient"),
            fresh("consent", &[]),
        ],
        _ => vec![doctor, date, time, block("patient")],
    }
}

fn long(s: &str) -> usize {
    s.trim().chars().count()
}

/// May these steps be used? The message is for the administrator.
pub fn check(steps: &Steps) -> Result<(), String> {
    let b = &steps.blocks;
    let at = |k: &str| b.iter().position(|x| x.kind == k);
    let count = |k: &str| b.iter().filter(|x| x.kind == k).count();
    let no = |m: &str| Err(m.to_owned());
    for (k, name) in [("patient", "Patient"), ("doctor", "Doctor"), ("time", "Time")] {
        if count(k) != 1 {
            return Err(format!("The steps need {name} exactly once"));
        }
    }
    for (k, name) in [("specialty", "Speciality"), ("date", "Day"), ("consent", "Consent"), ("payment", "Payment")] {
        if count(k) > 1 {
            return Err(format!("{name} can be there only once"));
        }
    }
    let (doctor, time) = (at("doctor"), at("time"));
    if at("specialty") > doctor {
        return no("Speciality comes before Doctor");
    }
    if at("date").is_some_and(|d| Some(d) < doctor) {
        return no("Day comes after Doctor");
    }
    if time < doctor || time < at("date") {
        return no("Time comes after Doctor and Day");
    }
    let mode = time.map(|t| b[t].mode.as_str()).unwrap_or_default();
    if !matches!(mode, "choose" | "next_available" | "request") {
        return no("Choose how the time is picked");
    }
    if mode != "next_available" && at("date").is_none() {
        return no("Add Day before Time");
    }
    if let Some(p) = at("payment") {
        if mode == "request" {
            return no("Payment cannot be asked when staff give the time");
        }
        if p + 1 != b.len() {
            return no("Payment is the last step");
        }
    }
    if count("question") > MAX_QUESTIONS {
        return Err(format!("At most {MAX_QUESTIONS} questions"));
    }
    if long(&steps.confirmation.note) > 300 {
        return no("The note to the patient is too long (300 letters)");
    }
    for (i, x) in b.iter().enumerate() {
        if x.id.is_empty()
            || x.id.len() > 40
            || !x.id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            || b[..i].iter().any(|y| y.id == x.id)
        {
            return no("Two steps have the same name. Remove one and add it again.");
        }
        match x.kind.as_str() {
            "patient" | "specialty" | "doctor" | "time" => {}
            "date" if !(1..=30).contains(&x.days_ahead.unwrap_or(0)) => return no("Day: 1 to 30 days ahead"),
            "date" => {}
            "question" => check_question(x)?,
            "consent" if long(&x.text) == 0 || long(&x.text) > 600 => return no("Write what the patient agrees to (at most 600 letters)"),
            "consent" if !x.link.is_empty() && !x.link.starts_with("https://") => return no("The link must start with https://"),
            "consent" => {}
            "payment" => {
                let v = x.value.unwrap_or(0);
                match x.amount.as_str() {
                    "fee" => {}
                    "fixed" if v >= 100 => {}
                    "percent" if (1..=100).contains(&v) => {}
                    _ => return no("Payment: enter how much is asked"),
                }
                if !(15..=120).contains(&x.hold_minutes.unwrap_or(HOLD_MINUTES)) {
                    return no("The time is kept for 15 to 120 minutes");
                }
            }
            _ => return no("Unknown step"),
        }
    }
    Ok(())
}

fn check_question(x: &Block) -> Result<(), String> {
    if long(&x.text) == 0 || long(&x.text) > 200 {
        return Err("Write the question (at most 200 letters)".into());
    }
    if long(&x.help) > 300 {
        return Err("The help text is too long (300 letters)".into());
    }
    match x.answer.as_str() {
        "text" | "number" | "date" | "yes_no" => Ok(()),
        "single_choice" | "multi_choice" => {
            if !(2..=9).contains(&x.options.len()) {
                return Err(format!("“{}” needs 2 to 9 choices", clip(&x.text, 40)));
            }
            if x.options.iter().any(|o| long(o) == 0 || long(o) > 24) {
                return Err(format!("“{}”: each choice has 1 to 24 letters", clip(&x.text, 40)));
            }
            Ok(())
        }
        _ => Err("Choose how the question is answered".into()),
    }
}

pub fn find<'a>(blocks: &'a [Block], kind: &str) -> Option<&'a Block> {
    blocks.iter().find(|b| b.kind == kind)
}

/// Read an answer to a question or consent. Choices may be given as `o0`, `o1`… or by their words; `Ok(None)`: left
/// out, and that is allowed.
pub fn read_answer(b: &Block, raw: &Value) -> Result<Option<String>, String> {
    let ask = || format!("Please answer: {}", clip(&b.text, 60));
    if b.kind == "consent" {
        let yes = raw == &Value::Bool(true) || matches!(raw.as_str(), Some("true" | "yes" | "1"));
        return if yes { Ok(Some("Yes".into())) } else { Err("Please agree to go on".into()) };
    }
    let choice = |s: &str| -> Option<String> {
        let s = s.trim();
        let at = s.strip_prefix('o').and_then(|n| n.parse::<usize>().ok()).and_then(|n| b.options.get(n));
        at.or_else(|| b.options.iter().find(|o| o.trim().eq_ignore_ascii_case(s))).cloned()
    };
    let text = match raw {
        Value::String(s) => s.trim().to_owned(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    };
    let many: Vec<String> = match raw {
        Value::Array(a) => a.iter().filter_map(|v| v.as_str()).map(String::from).collect(),
        _ => text.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect(),
    };
    if if b.answer == "multi_choice" { many.is_empty() } else { text.is_empty() } {
        return if b.required { Err(ask()) } else { Ok(None) };
    }
    let got = match b.answer.as_str() {
        "multi_choice" => many.iter().map(|m| choice(m)).collect::<Option<Vec<_>>>().map(|v| v.join(", ")),
        "single_choice" => choice(&text),
        "yes_no" => match text.to_lowercase().as_str() {
            "yes" | "y" => Some("Yes".into()),
            "no" | "n" => Some("No".into()),
            _ => None,
        },
        "number" => text.parse::<f64>().is_ok_and(f64::is_finite).then_some(text),
        "date" => crate::booking::weekday(&text).map(|_| text),
        _ => Some(text.chars().take(600).collect()),
    };
    got.map(Some).ok_or_else(ask)
}

/// A new patient's details as typed in a chat or form.
pub fn read_name(s: &str) -> Result<String, String> {
    let name = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if !(2..=120).contains(&name.chars().count()) || name.chars().any(|c| c.is_ascii_digit()) {
        return Err("Please type the patient's full name, without numbers".into());
    }
    Ok(name)
}

pub fn read_age(s: &str) -> Result<i64, String> {
    s.trim().parse::<i64>().ok().filter(|a| (0..=130).contains(a)).ok_or_else(|| "Please type the age in years, for example 34".into())
}

pub fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_owned() } else { format!("{}…", s.chars().take(n - 1).collect::<String>().trim_end()) }
}

// ---------------------------------------------------------------- screens (the form, and the order in a chat)

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Screen {
    pub id: String,
    /// clinic | specialty | doctor | date | time | patient | patient_new | info | review
    pub kind: &'static str,
    pub blocks: Vec<Block>,
}

/// The steps as screens in order. The clinic comes first (skipped when it is known); questions next to each other
/// share a screen; Review is last and books.
pub fn screens(blocks: &[Block]) -> Vec<Screen> {
    let mut out = vec![Screen { id: "CLINIC".into(), kind: "clinic", blocks: vec![] }];
    let mut run: Vec<Block> = vec![];
    let mut infos = 0u8;
    let mut flush = |run: &mut Vec<Block>, out: &mut Vec<Screen>| {
        if !run.is_empty() {
            out.push(Screen { id: format!("INFO_{}", char::from(b'A' + infos)), kind: "info", blocks: std::mem::take(run) });
            infos += 1;
        }
    };
    for b in blocks {
        let kind = match b.kind.as_str() {
            "question" | "consent" => {
                run.push(b.clone());
                continue;
            }
            "specialty" => "specialty",
            "doctor" => "doctor",
            "date" => "date",
            "time" => "time",
            "patient" => "patient",
            _ => continue,
        };
        flush(&mut run, &mut out);
        out.push(Screen { id: kind.to_uppercase(), kind, blocks: vec![b.clone()] });
        if kind == "patient" {
            out.push(Screen { id: "PATIENT_NEW".into(), kind: "patient_new", blocks: vec![b.clone()] });
        }
    }
    flush(&mut run, &mut out);
    out.push(Screen { id: "REVIEW".into(), kind: "review", blocks: vec![] });
    out
}

/// The form field an answer arrives in.
pub fn field(block_id: &str) -> String {
    format!("q_{block_id}")
}

/// The form Meta keeps for these steps (Flow JSON 7.3, data API 4.0). Doctors, days and times are never in it: each
/// screen sends its answers to the server and gets the next one with today's choices. Meta's limits: input labels 20
/// letters, radio and tick lists 30, dates 40, footer 35, OptIn 120.
pub fn flow_json(blocks: &[Block]) -> Value {
    let all = screens(blocks);
    let routing: serde_json::Map<String, Value> =
        all.iter().enumerate().map(|(i, s)| (s.id.clone(), json!(all[i + 1..].iter().take(10).map(|n| &n.id).collect::<Vec<_>>()))).collect();
    json!({"version": "7.3", "data_api_version": "4.0", "routing_model": routing, "screens": all.iter().map(flow_screen).collect::<Vec<_>>()})
}

fn list_schema() -> Value {
    json!({
        "type": "array",
        "items": {"type": "object", "properties": {"id": {"type": "string"}, "title": {"type": "string"}, "description": {"type": "string"}}},
        "__example__": [{"id": "example", "title": "Example", "description": "Example"}],
    })
}

fn dropdown(name: &str, list: &str, label: &str, intro: bool) -> (Vec<Value>, Vec<String>, Value) {
    let mut children = vec![];
    let mut data = json!({list: list_schema()});
    if intro {
        children.push(json!({"type": "TextBody", "text": "${data.intro}"}));
        data["intro"] = json!({"type": "string", "__example__": "Dr. Sara Thomas"});
    }
    children.push(json!({"type": "Dropdown", "name": name, "label": label, "required": true, "data-source": format!("${{data.{list}}}")}));
    (children, vec![name.into()], data)
}

fn flow_screen(s: &Screen) -> Value {
    let none = || json!({});
    let (title, (mut children, fields, data)) = match s.kind {
        "clinic" => ("Clinic", dropdown("clinic", "clinics", "Clinic", false)),
        "specialty" => ("Speciality", dropdown("specialty", "specialties", "Speciality", false)),
        "doctor" => ("Doctor", dropdown("doctor", "doctors", "Doctor", false)),
        "date" => ("Day", dropdown("date", "dates", "Day", true)),
        "time" => ("Time", dropdown("time", "times", if s.blocks[0].mode == "request" { "Part of the day" } else { "Time" }, true)),
        "patient" => (
            "Patient",
            (
                vec![
                    json!({"type": "RadioButtonsGroup", "name": "patient", "label": "Who is the visit for?", "required": true, "data-source": "${data.patients}"}),
                ],
                vec!["patient".into()],
                json!({"patients": list_schema()}),
            ),
        ),
        "patient_new" => {
            let mut c = vec![
                json!({"type": "TextInput", "name": "name", "label": "Patient's name", "input-type": "text", "required": true, "min-chars": 2, "max-chars": 120}),
            ];
            let mut f = vec!["name".to_owned()];
            if !s.blocks[0].name_only {
                c.push(json!({"type": "TextInput", "name": "age", "label": "Age in years", "input-type": "number", "required": true, "max-chars": 3}));
                c.push(json!({"type": "RadioButtonsGroup", "name": "gender", "label": "Gender", "required": true, "data-source": [
                    {"id": "female", "title": "Female"}, {"id": "male", "title": "Male"}, {"id": "other", "title": "Other"}]}));
                f.extend(["age".to_owned(), "gender".to_owned()]);
            }
            ("New patient", (c, f, none()))
        }
        "info" => ("A few questions", flow_questions(&s.blocks)),
        _ => (
            "Check and confirm",
            (
                vec![json!({"type": "TextBody", "text": "${data.summary}"})],
                vec![],
                json!({"summary": {"type": "string", "__example__": "Fatima Khan\nDr. Sara Thomas"}}),
            ),
        ),
    };
    let review = s.kind == "review";
    let payload: Value = if fields.is_empty() {
        json!({"confirm": "yes"})
    } else {
        fields.iter().map(|f| (f.clone(), json!(format!("${{form.{f}}}")))).collect::<serde_json::Map<_, _>>().into()
    };
    children.push(
        json!({"type": "Footer", "label": if review { "Confirm" } else { "Continue" }, "on-click-action": {"name": "data_exchange", "payload": payload}}),
    );
    let mut out = json!({"id": s.id, "title": title, "layout": {"type": "SingleColumnLayout", "children": children}});
    if data != none() {
        out["data"] = data;
    }
    if review {
        out["terminal"] = json!(true);
        out["success"] = json!(true);
    }
    out
}

fn flow_questions(blocks: &[Block]) -> (Vec<Value>, Vec<String>, Value) {
    let (mut c, mut f) = (vec![], vec![]);
    for b in blocks {
        let name = field(&b.id);
        f.push(name.clone());
        if b.kind == "consent" {
            c.push(json!({"type": "TextBody", "text": b.text}));
            if !b.link.is_empty() {
                c.push(json!({"type": "EmbeddedLink", "text": "Read more", "on-click-action": {"name": "open_url", "url": b.link}}));
            }
            c.push(json!({"type": "OptIn", "name": name, "label": "I agree", "required": true}));
            continue;
        }
        let pick = matches!(b.answer.as_str(), "yes_no" | "single_choice" | "multi_choice");
        let limit = if pick {
            30
        } else if b.answer == "date" {
            40
        } else {
            20
        };
        let q = b.text.trim();
        let label = if long(q) > limit {
            c.push(json!({"type": "TextSubheading", "text": clip(q, 80)}));
            if pick { "Choose" } else { "Your answer" }
        } else {
            q
        };
        let options: Vec<Value> = if b.answer == "yes_no" {
            vec![json!({"id": "yes", "title": "Yes"}), json!({"id": "no", "title": "No"})]
        } else {
            b.options.iter().enumerate().map(|(i, o)| json!({"id": format!("o{i}"), "title": clip(o, 30)})).collect()
        };
        let mut x = json!({"name": name, "label": label, "required": b.required});
        let kind = match b.answer.as_str() {
            "number" => {
                x["input-type"] = json!("number");
                "TextInput"
            }
            "date" => "DatePicker",
            "yes_no" | "single_choice" => "RadioButtonsGroup",
            "multi_choice" => {
                if b.required {
                    x["min-selected-items"] = json!(1);
                }
                "CheckboxGroup"
            }
            _ => {
                x["max-length"] = json!(600);
                "TextArea"
            }
        };
        x["type"] = json!(kind);
        if pick {
            x["data-source"] = json!(options);
        }
        c.push(x);
    }
    (c, f, json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(name: &str, f: impl Fn(&mut Vec<Block>)) -> Result<(), String> {
        let mut blocks = preset(name);
        f(&mut blocks);
        check(&Steps { blocks, ..Default::default() })
    }

    #[test]
    fn rules() {
        assert_eq!(check(&built_in()), Ok(()));
        for p in ["simple", "detailed", "quick"] {
            assert_eq!(with(p, |_| ()), Ok(()), "{p}");
        }
        assert!(with("simple", |b| b.swap(0, 1)).is_err(), "day before doctor");
        assert!(with("simple", |b| b.swap(1, 2)).is_err(), "time before day");
        assert!(with("simple", |b| drop(b.remove(1))).is_err(), "choose needs a day");
        assert!(with("detailed", |b| b.swap(0, 1)).is_err(), "speciality after doctor");
        assert!(with("simple", |b| b.push(b[0].clone())).is_err(), "two doctors");
        assert!(with("simple", |b| b.push(fresh("payment", b))).is_ok());
        assert!(with("simple", |b| b.insert(0, fresh("payment", b))).is_err(), "payment is last");
        assert!(
            with("simple", |b| {
                b[2].mode = "request".into();
                b.push(fresh("payment", b));
            })
            .is_err()
        );
        let q = |b: &[Block]| Block { answer: "single_choice".into(), text: "Which?".into(), options: vec!["A".into()], ..fresh("question", b) };
        assert!(with("simple", |b| b.push(q(b))).is_err(), "one choice only");
        assert_eq!(fresh("question", &[fresh("question", &[])]).id, "question_2");
    }

    #[test]
    fn answers() {
        let q = |answer: &str, required| Block {
            answer: answer.into(),
            required,
            text: "Which?".into(),
            options: vec!["Skin".into(), "Hair".into()],
            ..block("question")
        };
        let got = |b: &Block, v: Value| read_answer(b, &v);
        assert_eq!(got(&q("single_choice", true), json!("o1")), Ok(Some("Hair".into())));
        assert_eq!(got(&q("multi_choice", true), json!(["o0", "Hair"])), Ok(Some("Skin, Hair".into())));
        assert!(got(&q("multi_choice", true), json!([])).is_err());
        assert_eq!(got(&q("text", false), json!("  ")), Ok(None));
        assert!(got(&q("single_choice", false), json!("Nails")).is_err());
        assert!(got(&q("number", true), json!("abc")).is_err());
        assert_eq!(got(&q("date", true), json!("2026-12-25")), Ok(Some("2026-12-25".into())));
        assert!(got(&block("consent"), json!(false)).is_err());
        assert!(read_name("A1").is_err() && read_age("131").is_err() && read_age("0") == Ok(0));
    }

    #[test]
    fn form() {
        let v = flow_json(&preset("detailed"));
        let ids: Vec<&str> = v["screens"].as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["CLINIC", "SPECIALTY", "DOCTOR", "DATE", "TIME", "INFO_A", "PATIENT", "PATIENT_NEW", "INFO_B", "REVIEW"]);
        assert_eq!(v["routing_model"]["PATIENT"], json!(["PATIENT_NEW", "INFO_B", "REVIEW"]));
        assert_eq!(v["routing_model"]["REVIEW"], json!([]));
        assert_eq!(v["screens"][9]["terminal"], true);
        // "What is the visit for?" is 22 letters: above the box, with a short label.
        let info = &v["screens"][5]["layout"]["children"];
        assert_eq!((info[0]["type"].as_str(), info[1]["label"].as_str()), (Some("TextSubheading"), Some("Your answer")));
        assert_eq!(info[3]["on-click-action"]["payload"]["q_reason"], "${form.q_reason}");
    }
}

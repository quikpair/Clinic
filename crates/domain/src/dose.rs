//! The most of a medicine an adult should have in a day, for the ones where today's app keeps a limit
//! (its `DrugReferenceSeeder`). A reminder for the doctor, who decides; nothing is said when the strength is not clear.

/// Milligrams a day for an adult. Tablets and capsules only: a syrup's or cream's strength is not per dose.
const LIMITS: [(&str, i64); 23] = [
    ("paracetamol", 4000),
    ("acetaminophen", 4000),
    ("ibuprofen", 3200),
    ("diclofenac", 150),
    ("aceclofenac", 200),
    ("tramadol", 400),
    ("cefixime", 400),
    ("ciprofloxacin", 1500),
    ("levofloxacin", 750),
    ("doxycycline", 200),
    ("cetirizine", 10),
    ("levocetirizine", 5),
    ("montelukast", 10),
    ("ondansetron", 24),
    ("domperidone", 30),
    ("metformin", 2550),
    ("glimepiride", 8),
    ("amlodipine", 10),
    ("telmisartan", 80),
    ("losartan", 100),
    ("atenolol", 100),
    ("atorvastatin", 80),
    ("rosuvastatin", 40),
];

/// Younger than this, the dose goes by weight and the adult limits say nothing.
pub const ADULT_FROM: i64 = 12;

/// One prescribed medicine, with what the clinic's list knows about it.
#[derive(Debug, Clone, Default)]
pub struct Taken {
    pub name: String,
    pub generic: Option<String>,
    pub strength: Option<String>,
    /// `tablet`, `capsule`…; `None` when the doctor typed a medicine that is not in the list.
    pub form: Option<String>,
    pub per_day: i64,
}

fn words(s: &str) -> Vec<String> {
    s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

/// A tablet or capsule, as far as the list or the name says.
fn solid(t: &Taken) -> bool {
    const NOT: [&str; 15] =
        ["syrup", "syp", "suspension", "susp", "drops", "drop", "injection", "inj", "gel", "cream", "ointment", "ml", "infusion", "spray", "lotion"];
    let formed = t.form.as_deref().is_none_or(|f| matches!(f, "tablet" | "capsule"));
    let text = [Some(&t.name), t.generic.as_ref(), t.strength.as_ref()].into_iter().flatten().map(String::as_str).collect::<Vec<_>>().join(" ");
    // "5ml" is one word.
    let liquid = words(&text).iter().any(|w| NOT.contains(&w.trim_start_matches(|c: char| c.is_ascii_digit())));
    formed && !liquid && !text.contains('%')
}

/// "Ibuprofen 400 mg + Paracetamol 325 mg" → its two parts.
fn parts(s: &str) -> Vec<String> {
    s.to_lowercase().replace(" and ", "+").replace(" with ", "+").split(['+', '/', '&', ',']).map(|p| p.trim().to_owned()).filter(|p| !p.is_empty()).collect()
}

/// The strength written in a text, in micrograms: "650 mg", "0.5 g", "Dolo 650". `None` when there is none, or more
/// than one number it could be.
fn micrograms(s: &str) -> Option<i64> {
    let c: Vec<char> = s.to_lowercase().chars().collect();
    let (mut with_unit, mut bare) = (vec![], vec![]);
    let mut i = 0;
    while i < c.len() {
        if !c[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let from = i;
        while i < c.len() && (c[i].is_ascii_digit() || (c[i] == '.' && c.get(i + 1).is_some_and(char::is_ascii_digit))) {
            i += 1;
        }
        let number: String = c[from..i].iter().collect();
        // "B12", "D3": part of a name.
        if from > 0 && c[from - 1].is_alphanumeric() {
            continue;
        }
        let mut j = i;
        while j < c.len() && c[j] == ' ' {
            j += 1;
        }
        let unit: String = c[j..].iter().take_while(|x| x.is_alphabetic()).collect();
        let (whole, part) = number.split_once('.').unwrap_or((&number, ""));
        let part = format!("{:0<3}", part.get(..3.min(part.len())).unwrap_or(""));
        let Some(milli) = whole.parse::<i64>().ok().zip(part.parse::<i64>().ok()).and_then(|(w, p)| w.checked_mul(1000)?.checked_add(p)) else { continue };
        match unit.as_str() {
            "mg" => with_unit.push(milli),
            "mcg" | "ug" | "µg" => with_unit.push(milli / 1000),
            "g" | "gm" | "gram" => with_unit.push(milli.saturating_mul(1000)),
            _ => bare.push(milli),
        }
    }
    let found = if with_unit.is_empty() { bare } else { with_unit };
    match found[..] {
        [n] if n > 0 => Some(n),
        _ => None,
    }
}

/// How much of `what` one tablet holds, in micrograms; `None` when it has none or the strength is not clear.
fn holds(t: &Taken, what: &str) -> Option<i64> {
    let has = |s: &str| words(s).iter().any(|w| w == what);
    let generic = t.generic.as_deref().unwrap_or("");
    if !has(&t.name) && !has(generic) {
        return None;
    }
    let named = parts(&t.name).into_iter().chain(parts(generic)).filter(|p| has(p)).find_map(|p| micrograms(&p));
    let single = [t.name.as_str(), generic].into_iter().chain(t.strength.as_deref()).all(|s| parts(s).len() < 2);
    named.or_else(|| if single { t.strength.as_deref().and_then(micrograms).or_else(|| micrograms(&t.name)) } else { None })
}

fn milligrams(micro: i64) -> String {
    match micro % 1000 {
        0 => (micro / 1000).to_string(),
        r => format!("{}.{:03}", micro / 1000, r).trim_end_matches('0').to_owned(),
    }
}

/// What goes over an adult's daily limit, all the medicines counted together. Nothing for a child under twelve.
pub fn over(medicines: &[Taken], age: Option<i64>) -> Vec<String> {
    if age.is_some_and(|a| a < ADULT_FROM) {
        return vec![];
    }
    LIMITS
        .iter()
        .filter_map(|(what, most)| {
            let with: Vec<(&str, i64)> = medicines
                .iter()
                .filter(|t| t.per_day > 0 && solid(t))
                .filter_map(|t| holds(t, what).map(|m| (t.name.trim(), m.saturating_mul(t.per_day))))
                .collect();
            let day: i64 = with.iter().map(|w| w.1).sum();
            (day > most * 1000).then(|| {
                let names = with.iter().map(|w| w.0).collect::<Vec<_>>().join(" and ");
                format!("{names}: {} mg of {what} a day, the most for an adult is {most} mg", milligrams(day))
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(name: &str, generic: Option<&str>, per_day: i64) -> Taken {
        Taken { name: name.into(), generic: generic.map(Into::into), per_day, ..Default::default() }
    }

    #[test]
    fn strengths() {
        assert_eq!(micrograms("Paracetamol 650 mg"), Some(650_000));
        assert_eq!(micrograms("Dolo 650"), Some(650_000));
        assert_eq!(micrograms("Glimepiride 2.5mg SR"), Some(2_500));
        assert_eq!(micrograms("Metformin 1 g"), Some(1_000_000));
        assert_eq!(micrograms("Thyroxine 50 mcg"), Some(50));
        assert_eq!(micrograms("Vitamin B12"), None);
        assert_eq!(micrograms("Telma 40 12.5"), None, "which of the two is not clear");
        assert_eq!(micrograms("Paracetamol"), None);
    }

    #[test]
    fn adult_limits() {
        assert!(over(&[t("Paracetamol 650 mg", None, 6)], Some(30)).is_empty(), "3900 mg");
        let w = over(&[t("Dolo 650", Some("Paracetamol"), 7)], None);
        assert_eq!(w, ["Dolo 650: 4550 mg of paracetamol a day, the most for an adult is 4000 mg"]);
        assert!(over(&[t("Dolo 650", Some("Paracetamol"), 7)], Some(8)).is_empty(), "a child's dose goes by weight");
        // The same thing in two medicines counts together.
        let both = [t("Dolo 1000", Some("Paracetamol"), 3), t("Combiflam", Some("Ibuprofen 400 mg + Paracetamol 325 mg"), 4)];
        assert_eq!(over(&both, Some(40)), ["Dolo 1000 and Combiflam: 4300 mg of paracetamol a day, the most for an adult is 4000 mg"]);
        assert_eq!(over(&[t("Levocetirizine 5 mg", None, 2)], Some(40)).len(), 1, "not taken for cetirizine");
    }

    #[test]
    fn says_nothing_when_not_clear() {
        assert!(over(&[t("Paracetamol syrup 250 mg/5ml", None, 60)], Some(40)).is_empty());
        assert!(over(&[t("Diclofenac gel 1%", None, 9)], Some(40)).is_empty());
        assert!(over(&[t("Combiflam", Some("Ibuprofen + Paracetamol"), 60)], Some(40)).is_empty());
        assert!(over(&[t("Amoxicillin 500 mg", None, 60)], Some(40)).is_empty(), "no limit is kept for it");
        assert!(over(&[Taken { form: Some("injection".into()), ..t("Diclofenac 75 mg", None, 9) }], Some(40)).is_empty());
    }
}

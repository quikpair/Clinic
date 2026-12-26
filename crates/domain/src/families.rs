//! Which family a medicine belongs to, for the ones in today's app (its `DrugReferenceSeeder` and `MedicationSafety`):
//! an allergy to one member warns for the others, penicillins and cephalosporins warn for each other, and two of one
//! family in the same prescription are pointed out. A reminder for the doctor, who decides.

use crate::dose::Taken;

/// The family as staff read it, and its members. Names ending "cillin" and starting "cef" are added by `of`.
const FAMILIES: [(&str, &[&str]); 14] = [
    ("paracetamol", &["paracetamol", "acetaminophen"]),
    ("NSAID painkiller", &["nsaid", "nsaids", "ibuprofen", "diclofenac", "aceclofenac", "aspirin"]),
    ("penicillin", &["penicillin", "penicillins"]),
    ("cephalosporin", &["cephalosporin", "cephalosporins"]),
    ("macrolide", &["macrolide", "macrolides", "azithromycin"]),
    ("quinolone", &["quinolone", "quinolones", "fluoroquinolone", "fluoroquinolones", "ciprofloxacin", "levofloxacin"]),
    ("sulfa", &["sulfa", "sulpha", "sulfonamide", "sulfonamides", "cotrimoxazole", "sulfamethoxazole"]),
    ("antihistamine", &["antihistamine", "antihistamines", "cetirizine", "levocetirizine"]),
    ("medicine for vomiting", &["ondansetron", "domperidone"]),
    ("acid medicine (PPI)", &["ppi", "pantoprazole", "omeprazole"]),
    ("sartan (blood pressure)", &["telmisartan", "losartan"]),
    ("statin", &["statin", "statins", "atorvastatin", "rosuvastatin"]),
    ("steroid", &["steroid", "steroids", "corticosteroid", "corticosteroids", "prednisolone"]),
    ("tetracycline", &["tetracycline", "tetracyclines", "doxycycline"]),
];

/// The families named in a text: a medicine with its generic name, or an allergy as it was typed.
pub fn of(text: &str) -> Vec<&'static str> {
    let text = text.to_lowercase().replace("co-trimoxazole", "cotrimoxazole");
    let words: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    FAMILIES
        .iter()
        .filter(|(family, members)| {
            words.iter().any(|w| {
                members.contains(w)
                    || (*family == "penicillin" && w.ends_with("cillin"))
                    || (*family == "cephalosporin" && w.len() > 5 && (w.starts_with("cef") || w.starts_with("ceph")))
            })
        })
        .map(|f| f.0)
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Risk {
    /// Same family as what the patient is allergic to.
    Same,
    /// Penicillin and cephalosporin: some patients react to both.
    Cross,
}

/// What an allergy means for a medicine, by family.
pub fn risk(allergen: &str, medicine: &str) -> Option<Risk> {
    let (a, m) = (of(allergen), of(medicine));
    if a.iter().any(|f| m.contains(f)) {
        return Some(Risk::Same);
    }
    let both = |x: &str, y: &str| a.contains(&x) && m.contains(&y);
    (both("penicillin", "cephalosporin") || both("cephalosporin", "penicillin")).then_some(Risk::Cross)
}

/// Creams, drops and the like act where they are put, so they do not double a tablet.
fn outside(t: &Taken) -> bool {
    const WORDS: [&str; 10] = ["gel", "cream", "ointment", "drops", "drop", "spray", "lotion", "inhaler", "patch", "shampoo"];
    let text = format!("{} {}", t.name, t.form.as_deref().unwrap_or("")).to_lowercase();
    text.split(|c: char| !c.is_alphanumeric()).any(|w| WORDS.contains(&w))
}

/// Medicines in one prescription that are the same or of one family, each pair once.
pub fn alike(medicines: &[Taken]) -> Vec<String> {
    let list: Vec<(&str, Vec<&str>)> = medicines
        .iter()
        .filter(|t| !t.name.trim().is_empty() && !outside(t))
        .map(|t| (t.name.trim(), of(&format!("{} {}", t.name, t.generic.as_deref().unwrap_or("")))))
        .collect();
    let mut out = vec![];
    for (i, (a, fa)) in list.iter().enumerate() {
        for (b, fb) in &list[i + 1..] {
            if a.eq_ignore_ascii_case(b) {
                out.push(format!("{a} is written twice"));
            } else if let Some(f) = fa.iter().find(|f| fb.contains(f)) {
                out.push(format!("{a} and {b} are both {f}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(name: &str, generic: Option<&str>) -> Taken {
        Taken { name: name.into(), generic: generic.map(Into::into), ..Default::default() }
    }

    #[test]
    fn allergies_by_family() {
        assert_eq!(risk("Penicillin", "Augmentin 625 Amoxicillin + Clavulanic acid"), Some(Risk::Same));
        assert_eq!(risk("penicillins", "Cefixime 200 mg"), Some(Risk::Cross));
        assert_eq!(risk("Cephalexin", "Amoxicillin 500"), Some(Risk::Cross));
        assert_eq!(risk("Cefixime", "Cefuroxime 500"), Some(Risk::Same));
        assert_eq!(risk("Sulfa drugs", "Co-trimoxazole 960"), Some(Risk::Same));
        assert_eq!(risk("NSAIDs", "Brufen Ibuprofen 400 mg"), Some(Risk::Same));
        assert_eq!(risk("Aspirin", "Diclofenac 50"), Some(Risk::Same));
        assert_eq!(risk("Penicillin", "Azithromycin 500"), None);
        assert_eq!(risk("Dust", "Cefixime 200"), None);
    }

    #[test]
    fn two_alike() {
        assert_eq!(
            alike(&[t("Dolo 650", Some("Paracetamol")), t("Pan 40", Some("Pantoprazole")), t("Calpol 500", Some("Paracetamol"))]),
            ["Dolo 650 and Calpol 500 are both paracetamol"]
        );
        assert_eq!(alike(&[t("Ibuprofen 400", None), t("Diclofenac 50", None)]), ["Ibuprofen 400 and Diclofenac 50 are both NSAID painkiller"]);
        assert_eq!(alike(&[t("Shelcal", None), t("shelcal", None)]), ["Shelcal is written twice"]);
        assert!(alike(&[t("Aceclofenac 100", None), t("Diclofenac gel", None)]).is_empty(), "a gel on the skin");
        assert!(alike(&[t("Amlodipine 5", None), t("Telmisartan 40", None)]).is_empty());
        assert!(alike(&[t("Folic acid 5 mg", None), t("Vitamin D3", None)]).is_empty());
    }
}

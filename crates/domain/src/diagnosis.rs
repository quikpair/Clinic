//! Common outpatient diagnoses with their ICD-10 code (WHO edition, not the American ICD-10-CM), for the doctor to
//! pick while typing. A plain list in the app, so it also works offline; anything else can still be typed freely.

pub struct Diagnosis {
    pub code: &'static str,
    pub name: &'static str,
    /// Other words doctors type for it.
    also: &'static str,
}

const fn d(code: &'static str, name: &'static str, also: &'static str) -> Diagnosis {
    Diagnosis { code, name, also }
}

#[rustfmt::skip]
pub const LIST: &[Diagnosis] = &[
    // Fever and infections
    d("R50.9", "Fever", "pyrexia"), d("B34.9", "Viral fever", "viral infection"), d("A97.9", "Dengue fever", ""), d("A92.0", "Chikungunya", ""),
    d("A01.0", "Typhoid fever", "enteric"), d("A27.9", "Leptospirosis", "rat fever"), d("B54", "Malaria", ""), d("B15.9", "Hepatitis A", "jaundice"),
    d("A16.9", "Tuberculosis of the lungs", "tb pulmonary"), d("B01.9", "Chickenpox", "varicella"), d("B02.9", "Herpes zoster", "shingles"),
    d("B05.9", "Measles", ""), d("B26.9", "Mumps", ""), d("B08.4", "Hand, foot and mouth disease", "hfmd"), d("U07.1", "COVID-19", "corona"),
    d("J11.1", "Influenza", "flu"), d("B82.9", "Intestinal worms", "parasites helminth"), d("B37.0", "Oral thrush", "candidiasis"),
    // Nose, throat, chest
    d("J00", "Common cold", "nasopharyngitis coryza"), d("J06.9", "Upper respiratory infection", "urti uri"), d("J02.9", "Acute pharyngitis", "sore throat"),
    d("J03.9", "Acute tonsillitis", ""), d("J01.9", "Acute sinusitis", ""), d("J32.9", "Chronic sinusitis", ""), d("J04.0", "Acute laryngitis", ""),
    d("J30.4", "Allergic rhinitis", ""), d("J20.9", "Acute bronchitis", "lrti"), d("J21.9", "Acute bronchiolitis", ""), d("J45.9", "Asthma", "bronchial wheeze"),
    d("J44.9", "COPD", "chronic obstructive pulmonary"), d("J18.9", "Pneumonia", "lrti"), d("R05", "Cough", ""), d("R06.0", "Breathlessness", "dyspnoea dyspnea"),
    d("R04.0", "Nose bleed", "epistaxis"),
    // Heart and circulation
    d("I10", "Hypertension", "high blood pressure bp htn"), d("I95.9", "Low blood pressure", "hypotension bp"), d("I20.9", "Angina", ""),
    d("I25.9", "Chronic ischaemic heart disease", "ihd cad coronary"), d("I50.9", "Heart failure", "ccf"), d("I48.9", "Atrial fibrillation", "af"),
    d("I63.9", "Stroke", "cva cerebral infarction"), d("I83.9", "Varicose veins", ""), d("R07.4", "Chest pain", ""),
    // Diabetes, thyroid, blood, nutrition
    d("E11.9", "Type 2 diabetes", "dm t2dm sugar mellitus"), d("E10.9", "Type 1 diabetes", "dm t1dm sugar mellitus"), d("E78.5", "High cholesterol", "hyperlipidaemia dyslipidaemia dyslipidemia"),
    d("E03.9", "Hypothyroidism", "thyroid"), d("E05.9", "Hyperthyroidism", "thyrotoxicosis"), d("E66.9", "Obesity", "overweight"), d("D50.9", "Iron deficiency anaemia", "anemia"),
    d("D64.9", "Anaemia", "anemia"), d("E55.9", "Vitamin D deficiency", ""), d("E53.8", "Vitamin B12 deficiency", ""), d("E86", "Dehydration", ""),
    d("M10.9", "Gout", "uric acid"), d("E28.2", "Polycystic ovaries", "pcos pcod"),
    // Stomach and bowel
    d("A09.9", "Gastroenteritis", "loose motion diarrhoea diarrhea food poisoning"), d("K29.7", "Gastritis", "acidity"), d("K21.9", "Acid reflux", "gerd gord heartburn"),
    d("K30", "Dyspepsia", "indigestion"), d("K27.9", "Peptic ulcer", ""), d("K59.0", "Constipation", ""), d("K58.9", "Irritable bowel syndrome", "ibs"),
    d("K80.2", "Gallstones", "cholelithiasis"), d("K76.0", "Fatty liver", ""), d("K35.8", "Acute appendicitis", ""), d("K40.9", "Inguinal hernia", ""),
    d("K64.9", "Haemorrhoids", "piles hemorrhoids"), d("K60.2", "Anal fissure", ""), d("K12.0", "Mouth ulcers", "aphthous"), d("K02.9", "Dental caries", "tooth decay"),
    d("R10.4", "Abdominal pain", "stomach"), d("R11", "Vomiting", "nausea"), d("R17", "Jaundice", ""),
    // Kidney, urine, women's health
    d("N39.0", "Urinary tract infection", "uti"), d("N20.0", "Kidney stone", "renal calculus"), d("N23", "Renal colic", ""), d("N18.9", "Chronic kidney disease", "ckd"),
    d("N40", "Enlarged prostate", "bph prostatic hyperplasia"), d("R30.0", "Painful urination", "dysuria"), d("N76.0", "Vaginitis", ""), d("B37.3", "Vaginal candidiasis", "thrush"),
    d("N92.0", "Heavy periods", "menorrhagia"), d("N94.6", "Painful periods", "dysmenorrhoea dysmenorrhea"), d("N91.2", "Missed periods", "amenorrhoea amenorrhea"),
    d("N95.1", "Menopausal symptoms", ""), d("N97.9", "Infertility, female", ""), d("Z34.9", "Normal pregnancy check", "antenatal anc"), d("O21.0", "Vomiting in pregnancy", "hyperemesis"),
    d("O24.9", "Diabetes in pregnancy", "gestational gdm"),
    // Bones, joints, muscles
    d("M54.5", "Low back pain", "lumbago backache"), d("M54.4", "Sciatica with back pain", "lumbago"), d("M54.2", "Neck pain", "cervicalgia"), d("M47.9", "Spondylosis", "cervical lumbar"),
    d("M25.5", "Joint pain", "arthralgia"), d("M79.1", "Muscle pain", "myalgia"), d("M17.9", "Knee osteoarthritis", "oa"), d("M19.9", "Osteoarthritis", "oa arthrosis"),
    d("M06.9", "Rheumatoid arthritis", "ra"), d("M75.0", "Frozen shoulder", "adhesive capsulitis"), d("M77.1", "Tennis elbow", "lateral epicondylitis"), d("M72.2", "Plantar fasciitis", "heel pain"),
    d("M81.9", "Osteoporosis", ""),
    // Head, nerves, mind
    d("R51", "Headache", ""), d("G43.9", "Migraine", ""), d("G44.2", "Tension headache", ""), d("R42", "Dizziness", "giddiness"), d("H81.1", "Positional vertigo", "bppv"),
    d("G40.9", "Epilepsy", "seizure fits"), d("R56.0", "Febrile convulsion", "fits seizure"), d("R55", "Fainting", "syncope"), d("G51.0", "Bell's palsy", "facial"),
    d("G56.0", "Carpal tunnel syndrome", ""), d("G20", "Parkinson's disease", ""), d("F03", "Dementia", ""), d("G47.0", "Insomnia", "sleep"), d("F41.9", "Anxiety", ""),
    d("F32.9", "Depression", ""), d("R53", "Tiredness", "fatigue malaise weakness"),
    // Eyes and ears
    d("H10.9", "Conjunctivitis", "red eye"), d("H00.0", "Stye", "hordeolum"), d("H25.9", "Cataract", "senile"), d("H52.1", "Short sight", "myopia"),
    d("H66.9", "Middle ear infection", "otitis media asom csom"), d("H60.9", "Outer ear infection", "otitis externa"), d("H61.2", "Ear wax", "impacted cerumen"),
    // Skin
    d("L30.9", "Dermatitis", "eczema"), d("L20.9", "Atopic dermatitis", "eczema"), d("L23.9", "Allergic contact dermatitis", ""), d("L50.9", "Urticaria", "hives"),
    d("B35.4", "Ringworm of the body", "tinea corporis fungal"), d("B36.0", "Pityriasis versicolor", "tinea fungal"), d("B86", "Scabies", ""), d("B85.0", "Head lice", "pediculosis"),
    d("L70.9", "Acne", "pimples"), d("L40.9", "Psoriasis", ""), d("L01.0", "Impetigo", ""), d("L02.9", "Abscess", "boil"), d("L03.9", "Cellulitis", ""), d("L65.9", "Hair loss", "alopecia"),
    d("R21", "Rash", ""),
    // Allergy and injury
    d("T78.4", "Allergy", "allergic reaction"), d("T78.2", "Anaphylaxis", ""), d("T14.1", "Open wound", "cut laceration"), d("T14.0", "Superficial injury", "abrasion bruise"),
    d("S93.4", "Ankle sprain", ""), d("S52.5", "Wrist fracture (lower end of radius)", "colles"), d("T30.0", "Burn", ""), d("T63.0", "Snake bite", "venom"),
    // Visits without illness
    d("Z00.0", "General check-up", "health medical examination"), d("Z48.0", "Dressing or stitch removal", "suture wound"), d("Z30.9", "Family planning", "contraception"),
];

fn words(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase)
}

/// Diagnoses matching what was typed (every word begins a word of the name, another name, or the code), names first.
pub fn search(typed: &str, limit: usize) -> Vec<&'static Diagnosis> {
    let typed = typed.trim().to_lowercase();
    if typed.chars().count() < 2 {
        return vec![];
    }
    let parts: Vec<String> = words(&typed).collect();
    if parts.is_empty() {
        return vec![];
    }
    let mut found: Vec<(u8, &Diagnosis)> = LIST
        .iter()
        .filter_map(|x| {
            let name = x.name.to_lowercase();
            let rank = if name.starts_with(&typed) {
                0
            } else if parts.iter().all(|p| words(x.name).any(|w| w.starts_with(p))) {
                1
            } else if parts.iter().all(|p| words(x.name).chain(words(x.also)).any(|w| w.starts_with(p))) || x.code.to_lowercase().starts_with(&typed) {
                2
            } else {
                return None;
            };
            Some((rank, x))
        })
        .collect();
    found.sort_by_key(|f| f.0);
    found.into_iter().take(limit).map(|f| f.1).collect()
}

/// The code for a name typed in full.
pub fn code_for(name: &str) -> Option<&'static str> {
    let name = name.trim();
    LIST.iter().find(|x| x.name.eq_ignore_ascii_case(name)).map(|x| x.code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn found_by_name_other_words_and_code() {
        let first = |t: &str| search(t, 5).first().map(|x| x.code);
        assert_eq!(first("viral"), Some("B34.9"));
        assert_eq!(first("sugar"), Some("E11.9"));
        assert_eq!(first("high blood"), Some("I10"));
        assert_eq!(first("K21"), Some("K21.9"));
        assert_eq!(first("diabetes 1"), Some("E10.9"));
        assert!(search("f", 5).is_empty() && search("zzz", 5).is_empty() && search("--", 5).len() <= 5);
        assert_eq!((code_for(" viral FEVER "), code_for("Something else")), (Some("B34.9"), None));
    }

    #[test]
    fn the_list_is_clean() {
        for (i, x) in LIST.iter().enumerate() {
            assert!(LIST[..i].iter().all(|y| y.code != x.code && !y.name.eq_ignore_ascii_case(x.name)), "{} twice", x.code);
            let (head, tail) = x.code.split_once('.').unwrap_or((x.code, ""));
            // WHO codes have one digit after the point; more would be ICD-10-CM.
            assert!(head.len() == 3 && tail.len() <= 1 && head.as_bytes()[0].is_ascii_uppercase(), "{}", x.code);
        }
    }
}

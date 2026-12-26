//! Bringing lists in from another system as CSV (port step 9b): reading the file, guessing which column is which, and
//! reading dates, money and numbers the way Indian spreadsheets write them. No I/O: the server saves the rows.

use serde::Serialize;
use std::collections::HashMap;

/// One field a file can bring.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub required: bool,
    /// Other headings that mean the same (lower case, letters and digits only).
    #[serde(skip)]
    pub aliases: &'static [&'static str],
    pub example: &'static str,
}

const fn f(key: &'static str, label: &'static str, required: bool, aliases: &'static [&'static str], example: &'static str) -> Field {
    Field { key, label, required, aliases, example }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct List {
    pub key: &'static str,
    pub label: &'static str,
    /// What happens to rows already here.
    pub hint: &'static str,
    pub fields: &'static [Field],
}

pub const LISTS: &[List] = &[
    List {
        key: "patients",
        label: "Patients",
        hint: "Each row becomes a new patient with a new MRN; the old number stays searchable. People already here are skipped.",
        fields: &[
            f("file_no", "Old patient number", false, &["mrn", "patientid", "uhid", "regno", "opno", "fileno", "filenumber", "oldnumber"], "OP-1043"),
            f("name", "Name", true, &["patientname", "fullname", "firstname", "patient"], "Ahmed"),
            f("family_name", "Last name", false, &["surname", "lastname"], "Khan"),
            f("gender", "Gender", false, &["sex"], "male"),
            f("birth_date", "Date of birth", false, &["dob", "birthdate", "dateofbirth"], "12/05/1990"),
            f("age", "Age (years)", false, &["age", "ageyears"], ""),
            f("phone", "Mobile number", false, &["mobile", "phone", "phonenumber", "contact", "mobileno", "contactnumber"], "9876543210"),
            f("email", "Email", false, &["emailid"], "ahmed@example.com"),
            f("address", "Address", false, &["address1", "addressline1", "street"], "MG Road"),
            f("city", "Place", false, &["city", "town", "place"], "Manjeri"),
        ],
    },
    List {
        key: "services",
        label: "Services and prices",
        hint: "A service already here (same code or name) gets the new price and GST; others are added.",
        fields: &[
            f("code", "Code", false, &["servicecode", "itemcode"], "ECG"),
            f("name", "Service", true, &["servicename", "description", "service"], "ECG"),
            f("price", "Price", true, &["rate", "amount", "fee", "charge", "charges"], "250"),
            f("tax_rate", "GST %", false, &["gst", "tax", "taxrate"], "0"),
        ],
    },
    List {
        key: "departments",
        label: "Departments",
        hint: "Each goes into the clinic chosen here. A department already there (same code or name) is updated.",
        fields: &[
            f("code", "Code", false, &["deptcode", "departmentcode"], "GEN"),
            f("name", "Department", true, &["dept", "departmentname", "name"], "General Medicine"),
        ],
    },
    List {
        key: "doctors",
        label: "Doctors",
        hint: "Each goes into the clinic chosen here, with the fee. A doctor already here (same registration number or name) keeps their details; only this clinic, the department and the fee change.",
        fields: &[
            f("name", "Doctor", true, &["doctorname", "name", "practitioner"], "Dr. Sara Thomas"),
            f("qualification", "Qualification", false, &["degree", "qualifications"], "MBBS, MD"),
            f("speciality", "Speciality", false, &["specialty", "specialisation", "specialization"], "General medicine"),
            f("registration_no", "Registration number", false, &["regno", "registration", "registrationno", "mcino", "tcmcno"], "TCMC-45678"),
            f("phone", "Phone", false, &["mobile", "contact"], "9876500001"),
            f("email", "Email", false, &["emailid"], "sara@example.com"),
            f("department", "Department (code or name)", false, &["department", "dept", "departmentcode"], ""),
            f("fee", "Consultation fee", false, &["fee", "consultation", "charge", "rate"], "300"),
        ],
    },
    List {
        key: "doctor_hours",
        label: "Doctors' hours",
        hint: "Import the doctors first. Each row adds weekly hours in the clinic chosen here; hours that overlap the doctor's other hours are refused.",
        fields: &[
            f("doctor", "Doctor (name or registration number)", true, &["doctor", "doctorname", "name", "regno", "registrationno"], "Dr. Sara Thomas"),
            f("days", "Days", true, &["day", "weekday", "weekdays"], "Mon-Fri"),
            f("start_time", "From", true, &["start", "starttime", "fromtime"], "09:00"),
            f("end_time", "To", true, &["end", "endtime", "totime"], "13:00"),
            f("minutes", "Minutes per patient", false, &["slot", "slotminutes", "duration", "minutes"], "15"),
            f("booking", "Time slots or token", false, &["booking", "mode", "bookingmode", "type"], "time slots"),
            f("max_tokens", "Most tokens", false, &["maxtokens", "tokens", "limit", "maxbookings"], ""),
        ],
    },
    List {
        key: "lab_tests",
        label: "Lab tests",
        hint: "Single tests with their price. A test already here (same code or name) is updated with what the file gives. Panels, and normal values by age or sex, are set in Settings, Lab tests.",
        fields: &[
            f("code", "Code", false, &["testcode"], "FBS"),
            f("name", "Test", true, &["testname", "name", "investigation"], "Fasting blood sugar"),
            f("section", "Section", false, &["category", "department"], "Biochemistry"),
            f("specimen_type", "Sample", false, &["specimen", "sampletype"], "plasma"),
            f("container", "Tube", false, &["container", "tubetype"], "Fluoride"),
            f("unit", "Unit", false, &["units"], "mg/dL"),
            f("low", "Normal from", false, &["low", "min", "lower", "reflow"], "70"),
            f("high", "Normal to", false, &["high", "max", "upper", "refhigh"], "100"),
            f("text", "Normal result in words", false, &["normal", "reference", "normalvalue"], ""),
            f("price", "Price", true, &["rate", "amount", "mrp", "charge", "fee"], "120"),
        ],
    },
    List {
        key: "scans",
        label: "Scans",
        hint: "A scan already here (same code or name) is updated with what the file gives. The report's starting text is set in Settings, Scans and rooms.",
        fields: &[
            f("code", "Code", false, &["scancode"], "US-ABD"),
            f("name", "Scan", true, &["scanname", "name", "study", "investigation"], "Ultrasound whole abdomen"),
            f("modality", "Kind", true, &["modality", "type", "department"], "Ultrasound"),
            f("body_site", "Body part", false, &["bodysite", "region"], "Abdomen"),
            f("minutes", "Minutes", false, &["duration", "time"], "20"),
            f("preparation", "Preparation", false, &["instructions", "prep"], "Fast for 6 hours"),
            f("price", "Price", true, &["rate", "amount", "mrp", "charge", "fee"], "1200"),
        ],
    },
    List {
        key: "medicines",
        label: "Medicines",
        hint: "A medicine already here (same code or name) is updated with what the file gives; others are added.",
        fields: &[
            f("code", "Code", false, &["itemcode", "sku", "medicinecode"], "DOLO650"),
            f("name", "Medicine", true, &["item", "itemname", "brand", "product", "medicinename"], "Dolo 650"),
            f("generic_name", "Generic name", false, &["generic", "composition", "salt"], "Paracetamol"),
            f("form", "Form", false, &["dosageform", "type"], "tablet"),
            f("pack_size", "Units in a pack", true, &["pack", "packsize", "unitsperpack"], "15"),
            f("mrp", "MRP per pack", false, &["mrp", "price"], "30.91"),
            f("tax_rate", "GST %", false, &["gst", "tax", "taxrate"], "12"),
            f("hsn_code", "HSN", false, &["hsn", "hsncode"], "30049099"),
            f("schedule", "Schedule", false, &["schedule"], "otc"),
            f("reorder_level", "Reorder level (units)", false, &["minstock", "reorder", "reorderlevel"], "150"),
            f("barcode", "Barcode", false, &["ean", "upc", "barcodes"], "8901234567890"),
        ],
    },
    List {
        key: "suppliers",
        label: "Suppliers",
        hint: "A supplier already here (same name) is updated; what is owed is only taken for new ones.",
        fields: &[
            f("name", "Supplier", true, &["suppliername", "distributor", "vendor"], "Medplus Distributors"),
            f("gstin", "GSTIN", false, &["gstno", "gstnumber"], "32ABCDE1234F1Z5"),
            f("phone", "Phone", false, &["mobile", "contact"], "9876500000"),
            f("address", "Address", false, &["place", "city"], "Manjeri"),
            f("owed", "We owe them", false, &["openingbalance", "balance", "outstanding"], "12500"),
        ],
    },
    List {
        key: "opening_stock",
        label: "Stock on the shelf",
        hint: "Import the medicines first. Each batch goes on this clinic's shelf once; a batch already there is refused.",
        fields: &[
            f("medicine", "Medicine (code or name)", true, &["medicinecode", "code", "item", "itemname", "name", "itemcode"], "DOLO650"),
            f("batch_no", "Batch", true, &["batch", "lot", "batchnumber"], "DL24051"),
            f("expiry", "Expiry", true, &["exp", "expdate", "expirydate"], "05/2028"),
            f("quantity", "Units (tablets, not strips)", true, &["qty", "quantity", "stock", "units", "closingstock"], "300"),
            f("mrp", "MRP per pack", true, &["mrp"], "30.91"),
            f("cost", "Cost per pack", false, &["cost", "purchaseprice", "ptr", "rate"], "22.10"),
        ],
    },
];

pub fn list(key: &str) -> Option<&'static List> {
    LISTS.iter().find(|l| l.key == key)
}

/// A file to fill in: headings and one example row.
pub fn sample(l: &List) -> String {
    let row = |v: Vec<&str>| v.into_iter().map(crate::report::quote).collect::<Vec<_>>().join(",") + "\r\n";
    row(l.fields.iter().map(|f| f.label).collect()) + &row(l.fields.iter().map(|f| f.example).collect())
}

/// Read a CSV: commas, semicolons or tabs (whichever the first line uses most), quotes, line breaks inside quotes.
/// Blank lines are left out. Each row comes with its line number in the file.
pub fn read(text: &str) -> Vec<(usize, Vec<String>)> {
    let text = text.trim_start_matches('\u{feff}');
    let head = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let sep = [',', ';', '\t'].into_iter().max_by_key(|c| (head.matches(*c).count(), *c == ',')).unwrap_or(',');
    let (mut rows, mut row, mut cell) = (vec![], vec![], String::new());
    let (mut quoted, mut line, mut start) = (false, 1, 1);
    let mut it = text.chars().peekable();
    let mut end = |row: &mut Vec<String>, cell: &mut String, start: usize| {
        row.push(std::mem::take(cell).trim().to_owned());
        let r = std::mem::take(row);
        if r.iter().any(|c| !c.is_empty()) {
            rows.push((start, r));
        }
    };
    while let Some(c) = it.next() {
        match c {
            '"' if quoted && it.peek() == Some(&'"') => {
                it.next();
                cell.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if cell.trim().is_empty() => {
                cell.clear();
                quoted = true;
            }
            '\n' | '\r' if !quoted => {
                if c == '\r' && it.peek() == Some(&'\n') {
                    it.next();
                }
                end(&mut row, &mut cell, start);
                line += 1;
                start = line;
            }
            c if c == sep && !quoted => row.push(std::mem::take(&mut cell).trim().to_owned()),
            c => {
                line += usize::from(c == '\n');
                cell.push(c);
            }
        }
    }
    end(&mut row, &mut cell, start);
    rows
}

fn plain(s: &str) -> String {
    s.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_lowercase()
}

/// Which column of the file each field comes from. Exact names win over other names for the same thing; a column is
/// used once.
pub fn guess(l: &List, headings: &[String]) -> HashMap<String, usize> {
    let heads: Vec<String> = headings.iter().map(|h| plain(h)).collect();
    let mut out: HashMap<String, usize> = HashMap::new();
    for exact in [true, false] {
        for f in l.fields.iter() {
            if out.contains_key(f.key) {
                continue;
            }
            let hit = heads.iter().enumerate().position(|(i, h)| {
                let same = if exact { *h == plain(f.label) || *h == plain(f.key) } else { f.aliases.contains(&h.as_str()) };
                same && !out.values().any(|u| *u == i)
            });
            if let Some(i) = hit {
                out.insert(f.key.into(), i);
            }
        }
    }
    out
}

fn ymd(y: i64, m: u32, d: u32) -> Option<String> {
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let last = match m {
        2 => 28 + u32::from(leap),
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return None,
    };
    ((1900..=2200).contains(&y) && (1..=last).contains(&d)).then(|| format!("{y:04}-{m:02}-{d:02}"))
}

fn month(s: &str) -> Option<u32> {
    if let Ok(n) = s.parse() {
        return Some(n);
    }
    const M: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let s = s.to_lowercase();
    M.iter().position(|m| s.starts_with(m)).map(|i| i as u32 + 1)
}

fn year(s: &str) -> Option<i64> {
    let y: i64 = s.parse().ok()?;
    match s.len() {
        4 => Some(y),
        _ => None,
    }
}

fn parts(s: &str) -> Vec<&str> {
    s.split(['/', '-', '.', ' ']).filter(|p| !p.is_empty()).collect()
}

/// `1990-05-12`, `12/05/1990`, `12-May-1990`: day before month, as written in India. The year needs four digits, so
/// `12/05/90` is refused rather than guessed.
pub fn date(s: &str) -> Option<String> {
    // Spreadsheets add a midnight time to dates.
    let s = s.trim();
    let s = s.split_once('T').map(|x| x.0).unwrap_or(s);
    let s = if s.contains(':') { s.split_once(' ').map(|x| x.0).unwrap_or(s) } else { s };
    match parts(s).as_slice() {
        [a, b, c] if a.len() == 4 => ymd(year(a)?, month(b)?, c.parse().ok()?),
        [a, b, c] => ymd(year(c)?, month(b)?, a.parse().ok()?),
        _ => None,
    }
}

/// An expiry: a full date, or a month (`05/2028`, `2028-05`, `May-28`), which means its last day.
pub fn expiry(s: &str) -> Option<String> {
    if let Some(d) = date(s) {
        return Some(d);
    }
    let (y, m) = match parts(s.trim()).as_slice() {
        [a, b] if a.len() == 4 => (year(a)?, month(b)?),
        [a, b] if b.len() == 4 => (year(b)?, month(a)?),
        // On strips the year is often two digits; stock never expires in the 1900s.
        [a, b] if b.len() == 2 => (2000 + b.parse::<i64>().ok()?, month(a)?),
        _ => return None,
    };
    (28..=31).rev().find_map(|d| ymd(y, m, d))
}

/// Rupees to paise: `1,250.50`, `₹250`, `Rs. 250/-`. More than two decimals are rounded.
pub fn rupees(s: &str) -> Option<i64> {
    let t = s.trim().trim_start_matches("Rs.").trim_start_matches("Rs").trim_end_matches("/-").replace([',', '₹', ' '], "");
    let (neg, t) = t.strip_prefix('-').map(|r| (true, r.to_owned())).unwrap_or((false, t));
    let (whole, frac) = t.split_once('.').unwrap_or((&t, ""));
    if (whole.is_empty() && frac.is_empty()) || !whole.chars().chain(frac.chars()).all(|c| c.is_ascii_digit()) || whole.len() > 11 {
        return None;
    }
    let digit = |i: usize| frac.as_bytes().get(i).map(|b| i64::from(b - b'0')).unwrap_or(0);
    let paise = whole.parse::<i64>().unwrap_or(0) * 100 + digit(0) * 10 + digit(1) + i64::from(digit(2) >= 5);
    Some(if neg { -paise } else { paise })
}

/// A whole number: `1,500`, `12.00`, `12%`.
pub fn whole(s: &str) -> Option<i64> {
    let t = s.trim().trim_end_matches('%').trim().replace(',', "");
    let (n, frac) = t.split_once('.').unwrap_or((&t, ""));
    if !frac.chars().all(|c| c == '0') || n.len() > 12 {
        return None;
    }
    n.parse().ok()
}

/// A clock time as `HH:MM`: `09:00`, `9.30`, `9:00 AM`, `5 pm`. A bare `5` is refused: morning or evening?
pub fn time(s: &str) -> Option<String> {
    let t = s.trim().to_lowercase().replace([' ', '\u{a0}'], "").replace("a.m.", "am").replace("p.m.", "pm");
    let (t, half) = match (t.strip_suffix("am"), t.strip_suffix("pm")) {
        (Some(t), _) => (t.to_owned(), Some(false)),
        (_, Some(t)) => (t.to_owned(), Some(true)),
        _ => (t, None),
    };
    let mut p = t.split([':', '.']);
    let h: u32 = p.next()?.parse().ok()?;
    let m = match p.next() {
        // 9.3 may be 9:30 or 9:03.
        Some(m) if m.len() == 2 => m.parse::<u32>().ok()?,
        None if half.is_some() => 0,
        _ => return None,
    };
    if p.next().is_some_and(|s| s != "00") || p.next().is_some() {
        return None;
    }
    let h = match half {
        Some(_) if !(1..=12).contains(&h) => return None,
        Some(pm) => h % 12 + if pm { 12 } else { 0 },
        None => h,
    };
    (h < 24 && m < 60).then(|| format!("{h:02}:{m:02}"))
}

/// Days of the week, 1 = Monday: `Mon`, `Mon-Fri`, `Mon, Wed & Fri`, `Daily`, `2`. A range may pass Sunday (`Sat-Mon`).
pub fn days(s: &str) -> Option<Vec<i64>> {
    fn one(s: &str) -> Option<i64> {
        const D: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
        let s = s.trim().trim_end_matches('.');
        if let Ok(n) = s.parse::<i64>() {
            return (1..=7).contains(&n).then_some(n);
        }
        // "Tues", "Thurs", "Weds" are written too.
        let s = if s == "weds" { "wed" } else { s };
        (s.len() >= 3).then(|| D.iter().position(|d| d.starts_with(s)).map(|i| i as i64 + 1))?
    }
    let s = s.trim().to_lowercase();
    if matches!(s.as_str(), "daily" | "all" | "all days" | "every day" | "everyday") {
        return Some((1..=7).collect());
    }
    let s = s.replace(" to ", "-").replace(" and ", ",").replace(['–', '—'], "-");
    let mut out = std::collections::BTreeSet::new();
    for part in s.split([',', '&', '/', ';', '+']).filter(|p| !p.trim().is_empty()) {
        match part.split_once('-') {
            None => {
                out.insert(one(part)?);
            }
            Some((a, b)) => {
                let (mut d, last) = (one(a)?, one(b)?);
                out.insert(d);
                while d != last {
                    d = d % 7 + 1;
                    out.insert(d);
                }
            }
        }
    }
    (!out.is_empty()).then(|| out.into_iter().collect())
}

/// The kind of scan as people write it: `X-ray`, `USG`, `CT scan`.
pub fn modality(s: &str) -> Option<&'static str> {
    Some(match plain(s).as_str() {
        "xray" | "xr" | "radiograph" | "dx" | "cr" => "xray",
        "ultrasound" | "ultrasoundscan" | "usg" | "us" | "sonography" | "ultrasonography" | "scan" => "ultrasound",
        "ct" | "ctscan" => "ct",
        "mri" | "mr" | "mriscan" => "mri",
        "mammography" | "mammogram" | "mg" => "mammography",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_files_as_people_save_them() {
        let t = "\u{feff}Name,Address\r\n\"Khan, Ahmed\",\"MG Road\nManjeri\"\r\n\r\n\"Said \"\"Appu\"\"\", X\r\n";
        let r = read(t);
        assert_eq!(r[1], (2, vec!["Khan, Ahmed".into(), "MG Road\nManjeri".into()]));
        assert_eq!(r[2], (5, vec!["Said \"Appu\"".into(), "X".into()]), "line numbers as an editor shows them");
        assert_eq!(read("a;b\n1;2,5")[1].1, ["1", "2,5"]);
        assert_eq!(read("a\tb\n1\t2")[1].1, ["1", "2"]);
        assert!(read("").is_empty());
    }

    #[test]
    fn matches_columns() {
        let h = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let g = guess(list("patients").unwrap(), &h(&["OP No.", "Patient Name", "Sex", "DOB", "Mobile"]));
        assert_eq!((g["file_no"], g["name"], g["gender"], g["birth_date"], g["phone"]), (0, 1, 2, 3, 4));
        // "Name" is the medicine here, and "Code" is not used twice.
        let g = guess(list("opening_stock").unwrap(), &h(&["Item Code", "Batch", "Exp", "Qty", "MRP", "PTR"]));
        assert_eq!((g["medicine"], g["expiry"], g["quantity"], g["cost"]), (0, 2, 3, 5));
        for l in LISTS {
            let rows = read(&sample(l));
            assert_eq!(guess(l, &rows[0].1).len(), l.fields.len(), "{}: its own sample matches fully", l.key);
        }
    }

    #[test]
    fn reads_times_and_days() {
        for (s, t) in
            [("09:00", "09:00"), ("9.30", "09:30"), ("9:00 AM", "09:00"), ("5 pm", "17:00"), ("12 am", "00:00"), ("12:15 p.m.", "12:15"), ("17:00:00", "17:00")]
        {
            assert_eq!(time(s).as_deref(), Some(t), "{s}");
        }
        for s in ["5", "9.3", "25:00", "13 pm", "9:75", "noon", ""] {
            assert_eq!(time(s), None, "{s}");
        }
        assert_eq!(days("Mon-Fri").unwrap(), [1, 2, 3, 4, 5]);
        assert_eq!(days("Mon, Wed & Friday").unwrap(), [1, 3, 5]);
        assert_eq!(days("Sat to Mon").unwrap(), [1, 6, 7]);
        assert_eq!((days("Thurs").unwrap(), days("7").unwrap(), days("Daily").unwrap().len()), (vec![4], vec![7], 7));
        assert!(days("T").is_none() && days("Mon-Xyz").is_none() && days("8").is_none() && days("").is_none());
        assert_eq!((modality("X-Ray"), modality("USG"), modality("PET")), (Some("xray"), Some("ultrasound"), None));
    }

    #[test]
    fn reads_values() {
        for s in ["1990-05-12", "12/05/1990", "12-5-1990", "12-May-1990", "1990-05-12 00:00:00", "12/05/1990 0:00"] {
            assert_eq!(date(s).as_deref(), Some("1990-05-12"), "{s}");
        }
        for s in ["12/05/90", "31/02/1990", "05/13/1990", "x", ""] {
            assert_eq!(date(s), None, "{s}");
        }
        for s in ["05/2028", "2028-05", "May-28", "5/28", "31/05/2028"] {
            assert_eq!(expiry(s).as_deref(), Some("2028-05-31"), "{s}");
        }
        assert_eq!(expiry("02/2028").as_deref(), Some("2028-02-29"));
        assert_eq!((rupees("1,250.50"), rupees("₹250"), rupees("Rs. 250/-"), rupees("22.105")), (Some(125_050), Some(25_000), Some(25_000), Some(2_211)));
        assert_eq!((rupees("-12.5"), rupees("abc"), rupees(""), rupees("1.2.3")), (Some(-1_250), None, None, None));
        assert_eq!((whole("1,500"), whole("12.00"), whole("12%"), whole("12.5")), (Some(1_500), Some(12), Some(12), None));
    }
}

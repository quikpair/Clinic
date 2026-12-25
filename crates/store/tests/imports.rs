//! Port step 9b: importing lists — checking changes nothing, good rows are saved and bad ones listed with their line,
//! the same file twice adds nothing, prices and medicines are updated, stock lands on the shelf, dues on the supplier.
//! SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_domain::import::{guess, list, read};
use clinicflow_store::repo::imports::{self, Input, Outcome};
use clinicflow_store::repo::{catalog, setup, stock};
use clinicflow_store::{Db, Result, today};

struct World {
    db: Db,
    owner: String,
    main: String,
}

impl World {
    async fn go(&self, kind: &str, text: &str, save: bool) -> Result<Outcome> {
        let columns = guess(list(kind).unwrap(), &read(text)[0].1);
        imports::run(&self.db, &Input { kind, text, columns: &columns, clinic_id: &self.main, user_id: &self.owner, save }).await
    }
    async fn count(&self, table: &str) -> i64 {
        sqlx::query_scalar(&format!("SELECT CAST(COUNT(*) AS BIGINT) FROM {table}")).fetch_one(self.db.pool()).await.unwrap()
    }
}

fn numbers(o: &Outcome) -> (usize, usize, usize) {
    (o.added, o.updated, o.problems.len())
}

#[tokio::test]
async fn lists_come_in() {
    let dir = std::env::temp_dir().join(format!("cf-import-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = clinicflow_store::testing::database_url(&dir, "t").await.unwrap();
    let db = Db::connect(&url, "test").await.unwrap();
    db.migrate_tenant().await.unwrap();
    let c = setup::Company {
        name: "Care Clinics".into(),
        code: "CCL".into(),
        clinic_name: "Main".into(),
        clinic_code: "MAIN".into(),
        owner_name: "Owner".into(),
        owner_email: "owner@care.test".into(),
        owner_password: "owner-pass-1".into(),
    };
    let owner = setup::company(&db, &c).await.unwrap();
    let main: String = sqlx::query_scalar("SELECT id FROM clinics").fetch_one(db.pool()).await.unwrap();
    let w = World { db, owner, main };

    // Patients.
    let file = "OP No,Patient Name,Sex,DOB,Age,Mobile\r\n\
        OP-1,Ahmed Khan,M,12/05/1990,,98765 43210\r\n\
        OP-2,Fathima,F,12/05/90,,9876543211\r\n\
        ,Rajan,male,,45,9876543212.0\r\n\
        OP-1,Someone Else,,,,\r\n\
        ,,F,,,\r\n\
        ,Lakshmi,F,,,9.87654E+09\r\n";
    let changes = w.count("change_log").await;
    let o = w.go("patients", file, false).await.unwrap();
    assert_eq!(numbers(&o), (2, 0, 4));
    assert!(!o.saved);
    assert_eq!((w.count("patients").await, w.count("change_log").await), (0, changes), "checking changes nothing");
    assert_eq!(o.problems.iter().map(|p| p.line).collect::<Vec<_>>(), [3, 5, 6, 7]);
    assert!(o.problems[0].reason.contains("12/05/90") && o.problems[1].reason.contains("OP-1") && o.problems[2].reason.contains("Name is missing"));
    assert_eq!(numbers(&w.go("patients", file, true).await.unwrap()), (2, 0, 4), "Import does what Check said");
    let (birth, phone, mrn): (String, String, String) =
        sqlx::query_as("SELECT birth_date, phone_e164, mrn FROM patients WHERE full_name = 'Ahmed Khan'").fetch_one(w.db.pool()).await.unwrap();
    assert_eq!((birth.as_str(), phone.as_str()), ("1990-05-12", "+919876543210"));
    assert!(!mrn.is_empty());
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT phone_e164 FROM patients WHERE full_name = 'Rajan'").fetch_one(w.db.pool()).await.unwrap(),
        "+919876543212"
    );
    let again = w.go("patients", file, true).await.unwrap();
    assert_eq!((again.added, w.count("patients").await), (0, 2), "the same file twice adds nobody");

    // Services: a new one, then a new price for it by name.
    assert_eq!(numbers(&w.go("services", "Code,Service,Rate,GST\nECG,ECG,250,0\nX1,Dressing,abc,0\nX2,Suture,100,7", true).await.unwrap()), (1, 0, 2));
    assert_eq!(numbers(&w.go("services", "Service,Rate\necg,\"1,300\"", true).await.unwrap()), (0, 1, 0));
    let price: i64 = sqlx::query_scalar("SELECT default_price FROM services WHERE code = 'ECG'").fetch_one(w.db.pool()).await.unwrap();
    assert_eq!(price, 130_000);

    // Medicines, then what is on the shelf.
    let meds = "Item Code,Item Name,Pack,MRP,GST,Schedule\ndolo650,Dolo 650,15,30.90,12,\nAMOX,Amoxicillin 500,10,85,12,Schedule H\n,No pack,,10,12,";
    assert_eq!(numbers(&w.go("medicines", meds, true).await.unwrap()), (2, 0, 1));
    let (code, mrp, rx): (String, i64, i64) =
        sqlx::query_as("SELECT code, default_mrp, requires_prescription FROM medicines WHERE name = 'Dolo 650'").fetch_one(w.db.pool()).await.unwrap();
    assert_eq!((code.as_str(), mrp, rx), ("DOLO650", 206, 0));
    assert_eq!(numbers(&w.go("medicines", "Item Name,Pack,Reorder,Barcode\nDOLO 650,15,100,8901111", true).await.unwrap()), (0, 1, 0), "matched by name");
    assert_eq!(
        numbers(&w.go("medicines", "Item Name,Pack,EAN\nDolo 650,15,8902222\nAmoxicillin 500,10,8901111", true).await.unwrap()),
        (0, 1, 1),
        "one barcode, one medicine"
    );
    assert_eq!(w.count("medicine_barcodes").await, 2, "a file adds barcodes, it takes none off");
    let next: i32 = today()[..4].parse::<i32>().unwrap() + 2;
    let shelf = format!(
        "Item,Batch,Exp,Qty,MRP,PTR\nDolo650,dl1,05/{next},300,30.90,22.10\nDolo 650,DL2,01/2020,10,30.90,\nCrocin,C1,05/{next},10,20,\nAMOX,A1,05/{next},50,85,90"
    );
    assert_eq!(numbers(&w.go("opening_stock", &shelf, false).await.unwrap()), (1, 0, 3));
    assert_eq!(numbers(&w.go("opening_stock", &shelf, true).await.unwrap()), (1, 0, 3));
    let again = w.go("opening_stock", &shelf, true).await.unwrap();
    assert!(again.added == 0 && again.problems[0].reason.contains("already on the shelf"));
    let s = stock::shelf(&w.db, &w.main, "dolo", "all").await.unwrap();
    assert_eq!((s.rows[0].on_shelf, s.rows[0].reorder_level, s.rows[0].next_batch.as_deref()), (300, 100, Some("DL1")));

    // Suppliers with what is owed; the balance is taken once.
    let sup = "Supplier,GST No,Balance\nMedplus,32abcde1234f1z5,\"12,500\"\nBad,123,0";
    assert_eq!(numbers(&w.go("suppliers", sup, true).await.unwrap()), (1, 0, 1));
    assert_eq!(numbers(&w.go("suppliers", sup, true).await.unwrap()), (0, 1, 1));
    assert_eq!(stock::suppliers(&w.db).await.unwrap()[0].owed, 1_250_000);

    // Departments, doctors into this clinic, and their hours.
    assert_eq!(numbers(&w.go("departments", "Code,Department\nGEN,General\n,Paediatrics\nTOO-LONG,X", true).await.unwrap()), (2, 0, 1));
    assert_eq!(numbers(&w.go("departments", "Code,Department\ngen,General Medicine", true).await.unwrap()), (0, 1, 0));
    let docs = "Doctor Name,Degree,Reg No,Mobile,Dept,Fee\n\
        Sara Thomas,MBBS,TCMC-1,9876500001,GEN,300\n\
        Dr Sara Thomas,MBBS,TCMC-2,,paediatrics,\"1,000\"\n\
        Ms. Reena,BPT,,,,200\n\
        Anil,,,,Skin,100\n\
        Biju,,,,,abc";
    assert_eq!(numbers(&w.go("doctors", docs, false).await.unwrap()), (3, 0, 2));
    let o = w.go("doctors", docs, true).await.unwrap();
    assert_eq!(numbers(&o), (3, 0, 2), "two doctors of one name have their own registration numbers");
    assert!(o.problems[0].reason.contains("Skin") && o.problems[1].reason.contains("abc"));
    assert_eq!(numbers(&w.go("doctors", docs, true).await.unwrap()), (0, 3, 2), "the same file adds nobody");
    let names: Vec<(String, i64)> = sqlx::query_as(
        "SELECT p.name, c.consultation_fee FROM practitioners p JOIN practitioner_clinics c ON c.practitioner_id = p.id ORDER BY c.consultation_fee",
    )
    .fetch_all(w.db.pool())
    .await
    .unwrap();
    assert_eq!(names, [("Ms. Reena".into(), 20_000), ("Dr. Sara Thomas".into(), 30_000), ("Dr. Sara Thomas".into(), 100_000)]);
    let hours = "Doctor,Days,From,To,Minutes,Booking,Tokens\n\
        TCMC-1,Mon-Fri,9:00 AM,1 pm,15,,\n\
        Reena,\"Sat, Sun\",17:00,20:00,10,Token,30\n\
        TCMC-1,Fri,12:00,14:00,,,\n\
        Dr. Sara Thomas,Mon,17:00,19:00,,,\n\
        Nobody,Mon,17:00,19:00,,,\n\
        Reena,Mon,19:00,17:00,,,\n\
        Reena,Mon,5,7,,,";
    let o = w.go("doctor_hours", hours, true).await.unwrap();
    assert_eq!((numbers(&o), w.count("practitioner_schedules").await), ((2, 0, 5), 7));
    for (p, says) in
        o.problems.iter().zip(["Friday from 09:00 to 13:00", "registration number", "Import the doctors first", "From before To", "cannot be read"])
    {
        assert!(p.reason.contains(says), "{} / {says}", p.reason);
    }
    assert_eq!(w.go("doctor_hours", hours, true).await.unwrap().added, 0, "hours are not added twice");

    // Lab tests: new ones, and one already here keeps what the file does not give.
    let tests = "Test Code,Test Name,Department,Specimen,Units,Min,Max,Normal,Rate\n\
        ZINC,Serum zinc,Trace elements,Serum,ug/dL,66,110,,900\n\
        KETO,Ketone bodies,Clinical pathology,urine,,,,Absent,150\n\
        HB,Haemoglobin,,,,,,,175\n\
        CBC,Complete blood count,,,,,,,300\n\
        BAD,Bad range,,serum,,9,2,,10\n\
        BAD2,Bad sample,,hair,,,,,10";
    let o = w.go("lab_tests", tests, true).await.unwrap();
    assert_eq!(numbers(&o), (2, 1, 3), "{:?}", o.problems);
    assert!(o.problems[0].reason.contains("panel") && o.problems[1].reason.contains("above") && o.problems[2].reason.contains("hair"));
    let all = catalog::tests(&w.db).await.unwrap();
    let t = |c: &str| all.iter().find(|t| t.test.code == c).unwrap();
    let (zinc, keto, hb) = (t("ZINC"), t("KETO"), t("HB"));
    assert_eq!(
        (zinc.test.price, zinc.ranges[0].low, zinc.ranges[0].high, zinc.test.category.as_deref()),
        (Some(90_000), Some(66_000), Some(110_000), Some("Trace elements"))
    );
    assert_eq!((keto.test.result_type.as_str(), keto.ranges[0].text.as_deref()), ("text", Some("Absent")));
    assert!(hb.test.price == Some(17_500) && hb.ranges.len() > 1 && hb.test.unit.is_some());

    // Scans.
    let scans = "Scan Code,Study,Modality,Region,Duration,Prep,Rate\nCT-KNEE,CT knee,CT scan,Knee,25,,3500\nPET1,PET,PET,,,,1";
    let o = w.go("scans", scans, true).await.unwrap();
    assert_eq!(numbers(&o), (1, 0, 1), "{:?}", o.problems);
    assert_eq!(numbers(&w.go("scans", "Scan,Kind,Price\nCT knee,ct,3000", true).await.unwrap()), (0, 1, 0));
    let s = catalog::scans(&w.db).await.unwrap().into_iter().find(|s| s.scan.code == "CT-KNEE").unwrap().scan;
    assert_eq!((s.price, s.duration_minutes, s.body_site.as_deref()), (Some(300_000), 25, Some("Knee")));

    // A needed column left out, an unknown list, no rows.
    assert!(w.go("medicines", "Item Name\nDolo", false).await.is_err());
    assert!(w.go("patients", "Name\n", false).await.is_err());
    let _ = std::fs::remove_dir_all(dir);
}

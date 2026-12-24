//! Favourites, order sets, extra forms, consents, another clinic's record and scan images, through the real routes.
//! SQLite, or Postgres with CF_TEST_POSTGRES.

mod common;

use clinicflow_store::repo::demo;
use common::Web;
use serde_json::{Value, json};

#[tokio::test]
async fn doctor_tools_consents_images() {
    let w = Web::start("tools", "booking,reception,billing,pharmacy,laboratory,radiology,whatsapp").await;
    let owner = w.sign_in("owner@demo", demo::PASSWORD).await;
    let doctor = w.sign_in("doctor@demo", demo::PASSWORD).await;
    let desk = w.sign_in("reception@demo", demo::PASSWORD).await;

    // Starters are made once; favourites are one's own, and the same name replaces.
    let t = w.data(&doctor, "/doctor-tools", None).await;
    assert_eq!((t["order_sets"].as_array().unwrap().len(), t["forms"].as_array().unwrap().len()), (3, 3), "{t}");
    assert_eq!(w.data(&doctor, "/doctor-tools", None).await["forms"].as_array().unwrap().len(), 3);
    assert_eq!(w.call(&desk, "/doctor-tools", None).await.0, 403);
    let line =
        |n: &str| json!({"medicine_id": null, "medicine_name": n, "morning": 1, "noon": 0, "night": 1, "duration_days": 3, "instructions": "After food"});
    w.data(&doctor, "/doctor-tools/favourites", Some(json!({"name": "Fever", "items": [line("Paracetamol 650")]}))).await;
    let f = w.data(&doctor, "/doctor-tools/favourites", Some(json!({"name": "fever", "items": [line("Paracetamol 650"), line("Cetirizine 10")]}))).await;
    assert_eq!((f.as_array().unwrap().len(), f[0]["items"].as_array().unwrap().len()), (1, 2), "{f}");
    assert_ne!(w.call(&doctor, "/doctor-tools/favourites", Some(json!({"name": "Empty", "items": []}))).await.0, 200);

    // Administrators change the sets and forms; a bad one is refused with the reason.
    assert_eq!(w.call(&doctor, "/admin/order-sets", None).await.0, 403);
    let set = json!({"name": "Cough", "speciality": "", "is_active": true, "items": [{"kind": "scan", "name": "X-ray chest PA view"}]});
    assert_eq!(w.data(&owner, "/admin/order-sets", Some(set.clone())).await.as_array().unwrap().len(), 4);
    assert_eq!(w.call(&owner, "/admin/order-sets", Some(set)).await.0, 409, "same name");
    let form = |fields: Value| json!({"name": "Eye", "speciality": "Eye", "is_active": true, "fields": fields});
    let (code, v) = w.call(&owner, "/admin/note-forms", Some(form(json!([{"label": "Side", "kind": "choice", "options": ["Left"]}])))).await;
    assert!(code != 200 && v.to_string().contains("two choices"), "{v}");
    let ask = json!([{"label": "Side", "kind": "choice", "options": ["Left", "Right"]}, {"label": "Pressure", "kind": "number", "unit": "mmHg"}]);
    let forms = w.data(&owner, "/admin/note-forms", Some(form(ask))).await;
    let eye = forms.as_array().unwrap().iter().find(|f| f["name"] == "Eye").unwrap()["id"].clone();

    // In the note: checked, kept with its questions, and unchanged when the form changes later.
    let row: (String, String) =
        sqlx::query_as("SELECT id, patient_id FROM encounters WHERE status IN ('arrived', 'triaged', 'in_progress') ORDER BY id LIMIT 1")
            .fetch_one(w.db.pool())
            .await
            .unwrap();
    let (visit, patient) = row;
    let draft = |a: [&str; 2]| json!({"chief_complaint": "Red eye", "form": {"form_id": eye, "answers": a}});
    let path = format!("/consultations/{visit}/draft");
    assert_ne!(w.call(&doctor, &path, Some(draft(["Middle", "12"]))).await.0, 200);
    assert_ne!(w.call(&doctor, &path, Some(draft(["Left", "high"]))).await.0, 200);
    let n = w.data(&doctor, &path, Some(draft(["Left", "12.5"]))).await;
    assert!(n["form"].as_str().unwrap().contains("12.5"), "{n}");
    let rename = json!({"name": "Eye", "is_active": false, "fields": [{"label": "Other", "kind": "text"}]});
    w.data(&owner, &format!("/admin/note-forms/{}", eye.as_str().unwrap()), Some(rename)).await;
    let c = w.data(&doctor, &format!("/consultations/{visit}"), None).await;
    let kept: Value = serde_json::from_str(c["note"]["form"].as_str().unwrap()).unwrap();
    assert_eq!((kept["answers"][0]["label"].as_str(), kept["answers"][0]["answer"].as_str()), (Some("Side"), Some("Left")));
    assert!(!w.data(&doctor, "/doctor-tools", None).await["forms"].to_string().contains("Eye"), "switched off");

    // Consents: the default, then the decision; a patient who said no gets no messages about visits.
    let consents = format!("/patients/{patient}/consents");
    let list = w.data(&desk, &consents, None).await;
    assert!(list[0]["granted"] == true && list[0]["decided_at"].is_null() && list[1]["granted"] == false, "{list}");
    let list = w.data(&desk, &consents, Some(json!({"kind": "visit_messages", "granted": false}))).await;
    assert!(list[0]["granted"] == false && list[0]["by"].is_string(), "{list}");
    assert_ne!(w.call(&desk, &consents, Some(json!({"kind": "all", "granted": true}))).await.0, 200);
    sqlx::query("UPDATE encounters SET status = 'in_progress' WHERE status <> 'finished'").execute(w.db.pool()).await.unwrap();
    let done = json!({"note": {"chief_complaint": "Red eye"}, "medicines": [], "allergy_ok": true});
    w.data(&doctor, &format!("/consultations/{visit}/complete"), Some(done)).await;
    let q = w.db.sql("SELECT error FROM patient_messages WHERE patient_id = ? AND event = 'consultation.finalized'");
    let why: Option<String> = sqlx::query_scalar(&q).bind(&patient).fetch_one(w.db.pool()).await.unwrap();
    assert_eq!(why.as_deref(), Some("The patient said no to messages"));

    // Another clinic's doctor: closed until a reason is given, and the administrators hear of it.
    let clinic = json!({"code": "KTK", "name": "Kottakkal", "open": true, "call_order": "booked"});
    let (code, v) = w.call(&owner, "/admin/clinics", Some(clinic)).await;
    assert_eq!(code, 200, "{v}");
    let there: String = sqlx::query_scalar("SELECT id FROM clinics WHERE code = 'KTK'").fetch_one(w.db.pool()).await.unwrap();
    let staff = json!({"name": "Dr. Far", "email": "far@x.in", "password": "long-enough-1", "roles": [{"role": "doctor", "clinic_id": there}]});
    let (code, v) = w.call(&owner, "/admin/staff", Some(staff)).await;
    assert_eq!(code, 200, "{v}");
    let far = w.sign_in("far@x.in", "long-enough-1").await;
    let consult = format!("/consultations/{visit}");
    let (code, v) = w.call(&far, &consult, None).await;
    assert_eq!((code, v["error"]["code"].as_str()), (403, Some("other_clinic")), "{v}");
    let r = w.data(&far, &format!("/patients/{patient}/record"), None).await;
    assert!(r["care"]["open"] == false && r["care"]["can_open"] == true, "{}", r["care"]);
    let open = format!("/patients/{patient}/open");
    assert_ne!(w.call(&far, &open, Some(json!({"reason": "need"}))).await.0, 200, "a real reason");
    assert_eq!(w.call(&desk, &open, Some(json!({"reason": "curious about it"}))).await.0, 403);
    let c = w.data(&far, &open, Some(json!({"reason": "Brought in unconscious"}))).await;
    assert!(c["open"] == true && c["until"].is_i64());
    w.data(&far, &consult, None).await;
    let told: i64 =
        sqlx::query_scalar("SELECT CAST(COUNT(*) AS BIGINT) FROM app_notifications WHERE type = 'record.opened'").fetch_one(w.db.pool()).await.unwrap();
    assert!(told >= 1);
    assert!(w.data(&owner, &format!("/patients/{patient}/access"), None).await.to_string().contains("Brought in unconscious"));
    sqlx::query("UPDATE record_access_grants SET expires_at = 1").execute(w.db.pool()).await.unwrap();
    assert_eq!(w.call(&far, &consult, None).await.0, 403, "only for an hour");

    // Images: from the start of the scan until the report is signed.
    let tech = w.sign_in("scan@demo", demo::PASSWORD).await;
    let scan = w.data(&tech, "/radiology/catalog", None).await[0]["id"].clone();
    let order = json!({"patient_id": patient, "scans": [scan], "source": "walk_in"});
    let (code, v) = w.call(&tech, "/radiology/orders", Some(order)).await;
    assert_eq!(code, 200, "{v}");
    let exam: String = sqlx::query_scalar("SELECT id FROM scan_exams ORDER BY id DESC LIMIT 1").fetch_one(w.db.pool()).await.unwrap();
    let send = async |name: &str, mime: &str, body: Vec<u8>| {
        let url = format!("{}/api/radiology/exams/{exam}/images?name={name}", w.at);
        let r = w.http.post(url).bearer_auth(&tech).header("Content-Type", mime).body(body).send().await.unwrap();
        (r.status().as_u16(), r.json::<Value>().await.unwrap())
    };
    assert_eq!(send("a.png", "image/png", vec![1; 10]).await.0, 409, "not started");
    sqlx::query("UPDATE scan_exams SET status = 'in_progress'").execute(w.db.pool()).await.unwrap();
    assert_ne!(send("a.exe", "application/octet-stream", vec![1; 200]).await.0, 200);
    assert_eq!(send("a.png", "image/png", vec![1; 10]).await.0, 200);
    let mut dicom = vec![0; 128];
    dicom.extend_from_slice(b"DICM and the rest");
    let (code, v) = send("series.dcm", "application/octet-stream", dicom.clone()).await;
    let images = v["data"]["images"].as_array().unwrap().clone();
    assert!(code == 200 && images.len() == 2 && images[1]["mime"] == "application/dicom", "{v}");
    let link = w.data(&doctor, &format!("/radiology/images/{}/link", images[1]["id"].as_str().unwrap()), Some(json!({}))).await;
    let got = w.http.get(format!("{}{}", w.at, link["url"].as_str().unwrap())).send().await.unwrap().bytes().await.unwrap();
    assert_eq!(got.to_vec(), dicom);
    assert_ne!(w.call(&far, &format!("/radiology/images/{}/link", images[1]["id"].as_str().unwrap()), Some(json!({}))).await.0, 200);
    let c = w.data(&doctor, &consult, None).await;
    assert_eq!(c["scans"][0]["images"].as_array().unwrap().len(), 2, "{}", c["scans"]);
    let e = w.data(&tech, &format!("/radiology/images/{}/remove", images[0]["id"].as_str().unwrap()), Some(json!({}))).await;
    assert_eq!(e["images"].as_array().unwrap().len(), 1);
    assert_eq!(w.call(&desk, &format!("/radiology/images/{}/remove", images[1]["id"].as_str().unwrap()), Some(json!({}))).await.0, 403);
    let _ = std::fs::remove_dir_all(&w.dir);
}

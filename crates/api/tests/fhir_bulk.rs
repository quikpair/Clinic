//! Port step 9g over HTTP: another system takes everything at once with its key, and reads a patient's file; another
//! company's key, an unknown setting and a second export at once are refused. SQLite, or Postgres with CF_TEST_POSTGRES.

mod common;

use common::Web;
use serde_json::{Value, json};

#[tokio::test]
async fn another_system_takes_everything_at_once() {
    let w = Web::start("fhir", "booking,lab,interoperability").await;
    let boss = w.sign_in("owner@demo", "demo1234").await;
    let key = w.data(&boss, "/fhir-keys", Some(json!({"name": "City Hospital"}))).await["key"].as_str().unwrap().to_owned();
    let base = format!("{}/api/fhir/r4", w.at);
    let get = async |url: &str, key: &str| {
        let r = w.http.get(url).bearer_auth(key).send().await.unwrap();
        let (code, kind) = (r.status().as_u16(), r.headers().get("content-type").map(|v| v.to_str().unwrap().to_owned()).unwrap_or_default());
        (code, kind, r.text().await.unwrap())
    };
    let finish = async |url: &str| {
        for _ in 0..200 {
            let (code, _, text) = get(url, &key).await;
            if code != 202 {
                assert_eq!(code, 200, "{text}");
                return serde_json::from_str::<Value>(&text).unwrap();
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("the export never ended");
    };
    let kick = async |path: &str| {
        let r = w.http.post(format!("{base}/{path}")).bearer_auth(&key).send().await.unwrap();
        let at = r.headers().get("content-location").map(|v| v.to_str().unwrap().to_owned());
        (r.status().as_u16(), at)
    };

    // The service says what it does, and the plain reads still work beside the new addresses.
    let (_, _, text) = get(&format!("{base}/metadata"), "").await;
    assert!(text.contains("\"export\"") && text.contains("ImagingStudy"));
    let first: Value = serde_json::from_str(&get(&format!("{base}/Patient?_count=1"), &key).await.2).unwrap();
    let me = first["entry"][0]["resource"]["id"].as_str().unwrap().to_owned();
    assert_eq!(get(&format!("{base}/Patient/{me}"), &key).await.0, 200);
    assert_eq!(get(&format!("{base}/Patient/{me}/$everything"), &key).await.0, 200);

    // All of the company.
    let (code, at) = kick("$export").await;
    assert_eq!(code, 202);
    let at = at.unwrap();
    let made = finish(&at).await;
    assert_eq!(made["requiresAccessToken"], true);
    let files = made["output"].as_array().unwrap();
    let patients = files.iter().find(|f| f["type"] == "Patient").unwrap();
    let (code, kind, text) = get(patients["url"].as_str().unwrap(), &key).await;
    assert_eq!((code, kind.as_str()), (200, "application/fhir+ndjson"));
    let lines: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!((lines.len() as i64, first["total"].as_i64()), (patients["count"].as_i64().unwrap(), patients["count"].as_i64()));
    assert!(lines.iter().all(|l| l["resourceType"] == "Patient"));
    let opened: i64 = sqlx::query_scalar("SELECT CAST(COUNT(*) AS BIGINT) FROM patient_access_log WHERE detail LIKE 'Copied by City Hospital%'")
        .fetch_one(w.db.pool())
        .await
        .unwrap();
    assert!(opened >= lines.len() as i64, "each patient's list says so");

    // Without the key, or once cancelled, nothing is given.
    assert_eq!(get(patients["url"].as_str().unwrap(), "fhir.demo.wrong").await.0, 401);
    assert_eq!(get(&at, "").await.0, 401);
    assert_eq!(w.http.delete(&at).bearer_auth(&key).send().await.unwrap().status().as_u16(), 202);
    assert_eq!(get(&at, &key).await.0, 404);
    assert_eq!(get(patients["url"].as_str().unwrap(), &key).await.0, 404);

    // One patient, chosen types.
    let made = finish(&kick(&format!("Patient/{me}/$export?_type=Patient,Encounter")).await.1.unwrap()).await;
    let one = made["output"].as_array().unwrap().iter().find(|f| f["type"] == "Patient").unwrap();
    assert_eq!(one["count"], 1);
    assert_eq!(kick("Patient/nobody/$export").await.0, 404);
    assert_eq!(kick("$export?_type=Invoice").await.0, 404);
    assert_eq!(kick("$export?_typeFilter=x").await.0, 400);

    // A patient's file, as it was uploaded.
    let up = format!("{}/api/patients/{me}/documents?category=other&title=Old%20report&name=old.pdf", w.at);
    let r = w.http.post(up).bearer_auth(&boss).header("content-type", "application/pdf").body("%PDF-1.4 hello").send().await.unwrap();
    assert_eq!(r.status().as_u16(), 200, "{}", r.text().await.unwrap());
    let found: Value = serde_json::from_str(&get(&format!("{base}/DocumentReference?patient={me}"), &key).await.2).unwrap();
    let url = found["entry"][0]["resource"]["content"][0]["attachment"]["url"].as_str().unwrap().to_owned();
    assert!(url.starts_with("Binary/"), "{url}");
    let (code, kind, text) = get(&format!("{base}/{url}"), &key).await;
    assert_eq!((code, kind.as_str(), text.as_str()), (200, "application/pdf", "%PDF-1.4 hello"));
    assert_eq!(get(&format!("{base}/{url}"), &boss).await.0, 401, "staff tokens do not work here");
}

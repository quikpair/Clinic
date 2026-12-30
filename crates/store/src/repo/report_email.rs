//! Reports by email (port step 9g): a person who may see reports asks for the summary each evening, each Monday or on
//! the 1st, sent to the address they sign in with. What they may see is looked up again when it is sent.

use super::reports::{self, Period};
use super::{auth, patient_messages::when, reminders::local};
use crate::{Db, Result, StoreError, Tx, day_of, outbox};
use clinicflow_domain::booking::{add_days, weekday};
use clinicflow_domain::report::{Cell, Kind, show};
use clinicflow_domain::roles::Permission;
use serde_json::json;

/// (key, words, heading)
pub const TIMES: [(&str, &str, &str); 3] = [
    ("day", "Every evening at 9, for that day", "Day"),
    ("week", "Every Monday at 8, for the week before", "Week"),
    ("month", "On the 1st at 8, for the month before", "Month"),
];

const KEY: &str = "report_email.";

fn list(v: &str) -> Vec<String> {
    let text = serde_json::from_str::<String>(v).unwrap_or_else(|_| v.to_owned());
    text.split(',').filter(|t| TIMES.iter().any(|x| x.0 == *t)).map(str::to_owned).collect()
}

/// When this person gets the report.
pub async fn of(db: &Db, user_id: &str) -> Result<Vec<String>> {
    let q = db.sql("SELECT value FROM organization_settings WHERE key = ? AND deleted_at IS NULL");
    let v: Option<String> = sqlx::query_scalar(&q).bind(format!("{KEY}{user_id}")).fetch_optional(db.pool()).await?;
    Ok(v.map(|v| list(&v)).unwrap_or_default())
}

pub async fn set(tx: &mut Tx, user_id: &str, on: &[String]) -> Result<()> {
    if on.iter().any(|t| !TIMES.iter().any(|x| x.0 == t)) {
        return Err(StoreError::Invalid("Choose day, week or month".into()));
    }
    let keep: Vec<&str> = TIMES.iter().map(|t| t.0).filter(|t| on.iter().any(|o| o == t)).collect();
    tx.set_setting(&format!("{KEY}{user_id}"), &keep.join(",")).await
}

/// The reports to send now: (time, first day, last day).
fn due(now: i64) -> Vec<(&'static str, String, String)> {
    let (today, at) = (day_of(now), local(now));
    let hour: i64 = at.get(11..13).and_then(|h| h.parse().ok()).unwrap_or(0);
    let back = |d: &str, n: i64| add_days(d, -n).unwrap_or_else(|| d.to_owned());
    let mut out = vec![];
    if hour >= 21 {
        out.push(("day", today.clone(), today.clone()));
    }
    // Monday
    if hour >= 8 && weekday(&today) == weekday("2026-12-21") {
        out.push(("week", back(&today, 7), back(&today, 1)));
    }
    if hour >= 8 && today.ends_with("-01") {
        let last = back(&today, 1);
        out.push(("month", format!("{}-01", last.get(..7).unwrap_or_default()), last));
    }
    out
}

/// Queue the reports that are due, one of each for a person and period. Returns how many.
pub async fn sweep(db: &Db, now: i64) -> Result<usize> {
    let due = due(now);
    if due.is_empty() {
        return Ok(0);
    }
    let wanted: Vec<(String, String)> =
        sqlx::query_as("SELECT key, value FROM organization_settings WHERE key LIKE 'report_email.%' AND deleted_at IS NULL").fetch_all(db.pool()).await?;
    let mut n = 0;
    for (key, value) in wanted {
        let (user, on) = (key.trim_start_matches(KEY), list(&value));
        for (time, from, to) in due.iter().filter(|d| on.iter().any(|o| o == d.0)) {
            let once = format!("report:{user}:{time}:{from}");
            let seen: i64 =
                sqlx::query_scalar(&db.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM outbox WHERE dedupe_key = ?")).bind(&once).fetch_one(db.pool()).await?;
            if seen == 0 {
                let mut tx = db.begin().await?;
                outbox::enqueue(&mut tx, "mail.report", &once, &json!({"user": user, "time": time, "from": from, "to": to})).await?;
                tx.commit().await?;
                n += 1;
            }
        }
    }
    Ok(n)
}

#[derive(Debug, Clone)]
pub struct Letter {
    pub to: String,
    pub subject: String,
    pub body: String,
}

/// The email, or None when there is nothing to tell (a closed day) or the person may not see reports any more.
pub async fn letter(db: &Db, user_id: &str, time: &str, from: &str, to: &str) -> Result<Option<Letter>> {
    let active: i64 =
        sqlx::query_scalar(&db.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM users WHERE id = ? AND status = 'active' AND can_sign_in = 1 AND deleted_at IS NULL"))
            .bind(user_id)
            .fetch_one(db.pool())
            .await?;
    if active == 0 {
        return Ok(None);
    }
    let user = auth::user_by_id(db, user_id).await?;
    if !user.may(Permission::ReportsView) {
        return Ok(None);
    }
    let allowed = reports::clinics_of(db, user_id).await?;
    let choice = reports::clinics(db, &allowed).await?;
    let mut parts = vec![];
    // Every clinic together first, then each one.
    let mut places: Vec<(Option<&str>, &str)> = choice.clinics.iter().map(|c| (Some(c.id.as_str()), c.name.as_str())).collect();
    if choice.all && places.len() > 1 {
        places.insert(0, (None, "All clinics"));
    }
    for (clinic, name) in &places {
        let s = reports::summary(db, &Period::new(from, to, *clinic, &allowed)?).await?;
        let moved = s.figures.iter().any(|f| matches!(f.kind, Kind::Number | Kind::Money) && f.value.unwrap_or(0) != 0);
        if !moved {
            continue;
        }
        let text = |v: Option<i64>, k: Kind| v.map_or_else(|| "-".to_owned(), |n| show(&Cell::Number(n), k));
        let lines: Vec<String> = s.figures.iter().map(|f| format!("{}: {} ({} before)", f.label, text(f.value, f.kind), text(f.before, f.kind))).collect();
        parts.push(format!("{name}\n{}", lines.join("\n")));
    }
    if parts.is_empty() {
        return Ok(None);
    }
    let days = if from == to { when(from) } else { format!("{} to {}", when(from), when(to)) };
    let heading = TIMES.iter().find(|t| t.0 == time).map_or("Report", |t| t.2);
    let place = if places.len() == 1 { format!("{}, ", places[0].1) } else { String::new() };
    Ok(Some(Letter {
        to: user.email,
        subject: format!("{heading} report: {place}{days}"),
        body: format!(
            "Hello {},\n\n{days}\n\n{}\n\n\"Before\" is the same number of days just before.\nTo stop these emails, open Reports in ClinicFlow and untick them.\n",
            user.name,
            parts.join("\n\n")
        ),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evenings_mondays_and_the_first() {
        let at = |day: &str, hour: i64| crate::db::day_ms(day) + hour * 3_600_000;
        let names = |ms: i64| due(ms).into_iter().map(|d| format!("{} {} {}", d.0, d.1, d.2)).collect::<Vec<_>>();
        assert!(names(at("2026-12-24", 20)).is_empty());
        assert_eq!(names(at("2026-12-24", 21)), ["day 2026-12-24 2026-12-24"]);
        assert!(names(at("2026-12-28", 7)).is_empty());
        assert_eq!(names(at("2026-12-28", 8)), ["week 2026-12-21 2026-12-27"]);
        assert_eq!(names(at("2027-01-01", 9)), ["month 2026-12-01 2026-12-31"]);
        // Monday the 1st, in the evening: all three.
        assert_eq!(names(at("2027-02-01", 22)).len(), 3);
    }

    #[test]
    fn settings_read_back() {
        assert_eq!(list("\"day,month\""), ["day", "month"]);
        assert!(list("\"\"").is_empty() && list("nonsense").is_empty());
    }
}

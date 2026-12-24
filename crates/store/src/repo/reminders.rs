//! Reminders on a timer (today's appointments:tick, port step 8b): bookings a day and about 2 hours before, planned
//! return visits 2 days before they are due. The worker calls [`sweep`] every few minutes; each reminder is a patient
//! message with its own once-only key, so running it often is harmless. Also asks for feedback after a visit (step 9e).

use super::bookings::{self, Appointment};
use super::patient_messages::{Tell, tell, when};
use crate::{Db, Result, day_of};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// Clinic time (IST) as `YYYY-MM-DDTHH:MM`, the form bookings are stored in.
pub(crate) fn local(ms: i64) -> String {
    let minute = (ms + 19_800_000).div_euclid(MINUTE).rem_euclid(24 * 60);
    format!("{}T{:02}:{:02}", day_of(ms), minute / 60, minute % 60)
}

/// Not at night: the day-before and follow-up reminders go out between 09:00 and 19:00.
fn daytime(ms: i64) -> bool {
    let hour = local(ms)[11..13].parse::<u32>().unwrap_or(0);
    (9..19).contains(&hour)
}

/// Which reminder a booking is due for now: about 2 hours before, or the day before.
fn due(starts_at: &str, created_at: i64, now: i64) -> Option<&'static str> {
    // Just booked: the booking message said it already.
    if starts_at <= local(now).as_str() || now - created_at < 30 * MINUTE {
        None
    } else if starts_at <= local(now + 2 * HOUR + 15 * MINUTE).as_str() {
        Some("soon")
    } else if daytime(now) && starts_at > local(now + 3 * HOUR).as_str() && starts_at <= local(now + DAY).as_str() {
        Some("day")
    } else {
        None
    }
}

/// Queue every reminder due at `now`. Returns how many bookings and follow-ups were looked at as due.
pub async fn sweep(db: &Db, now: i64) -> Result<usize> {
    let mut list: Vec<(Appointment, &'static str)> = vec![];
    for day in [day_of(now), day_of(now + DAY)] {
        for a in bookings::day_list(db, None, &day, None).await? {
            if matches!(a.status.as_str(), "booked" | "confirmed")
                && let Some(which) = due(&a.starts_at, a.created_at, now)
            {
                list.push((a, which));
            }
        }
    }
    let mut follow_ups: Vec<(String, String, String, String, Option<String>)> = vec![];
    if daytime(now) {
        follow_ups = sqlx::query_as(&db.sql(
            "SELECT f.id, f.patient_id, f.clinic_id, f.due_date, d.name FROM follow_ups f LEFT JOIN practitioners d ON d.id = f.practitioner_id \
             WHERE f.status = 'pending' AND f.deleted_at IS NULL AND f.due_date >= ? AND f.due_date <= ? \
             AND NOT EXISTS (SELECT 1 FROM appointments a WHERE a.patient_id = f.patient_id AND a.clinic_id = f.clinic_id \
                AND a.status IN ('booked', 'confirmed') AND a.starts_at >= ? AND a.deleted_at IS NULL)",
        ))
        .bind(day_of(now))
        .bind(day_of(now + 2 * DAY))
        .bind(local(now))
        .fetch_all(db.pool())
        .await?;
    }
    let n = list.len() + follow_ups.len();
    if n == 0 {
        return Ok(0);
    }
    let mut tx = db.begin().await?;
    for (a, which) in &list {
        let t = Tell {
            event: "appointment.reminder",
            patient_id: &a.patient_id,
            clinic_id: Some(&a.clinic_id),
            detail: bookings::detail(a),
            key: format!("{}:{which}", a.id),
        };
        tell(&mut tx, t).await?;
    }
    for (id, patient, clinic, due_date, doctor) in &follow_ups {
        let with = doctor.as_ref().map(|d| format!(" with {d}")).unwrap_or_default();
        let t = Tell { event: "followup.reminder", patient_id: patient, clinic_id: Some(clinic), detail: format!("{}{with}", when(due_date)), key: id.clone() };
        tell(&mut tx, t).await?;
    }
    tx.commit().await?;
    Ok(n)
}

/// Ask how the visit was, 2 hours after it ended (in the daytime, within a day), once per visit.
pub async fn ask_feedback(db: &Db, now: i64) -> Result<usize> {
    if !daytime(now) {
        return Ok(0);
    }
    let visits: Vec<(String, String, String, String, Option<String>)> = sqlx::query_as(&db.sql(
        "SELECT e.id, e.patient_id, e.clinic_id, e.visit_date, d.name FROM encounters e JOIN practitioners d ON d.id = e.practitioner_id \
         WHERE e.status = 'finished' AND e.deleted_at IS NULL AND e.ended_at <= ? AND e.ended_at > ? \
         AND NOT EXISTS (SELECT 1 FROM visit_feedback f WHERE f.encounter_id = e.id) \
         AND NOT EXISTS (SELECT 1 FROM patient_messages m WHERE m.dedupe_key = 'visit.feedback_request:' || e.id)",
    ))
    .bind(now - 2 * HOUR)
    .bind(now - 26 * HOUR)
    .fetch_all(db.pool())
    .await?;
    if visits.is_empty() {
        return Ok(0);
    }
    let mut tx = db.begin().await?;
    for (id, patient, clinic, day, doctor) in &visits {
        let with = doctor.as_ref().map(|d| format!(" with {d}")).unwrap_or_default();
        let t = Tell { event: "visit.feedback_request", patient_id: patient, clinic_id: Some(clinic), detail: format!("{}{with}", when(day)), key: id.clone() };
        tell(&mut tx, t).await?;
    }
    tx.commit().await?;
    Ok(visits.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_and_two_hours_before() {
        // 23 Dec 2026, 10:00 IST.
        let now = crate::db::day_ms("2026-12-23") + 10 * HOUR;
        assert_eq!(local(now), "2026-12-23T10:00");
        let old = now - 3 * DAY;
        assert_eq!(due("2026-12-24T09:30", old, now), Some("day"));
        assert_eq!(due("2026-12-24T10:30", old, now), None, "more than a day away");
        assert_eq!(due("2026-12-23T12:00", old, now), Some("soon"));
        assert_eq!(due("2026-12-23T12:40", old, now), None, "between the two");
        assert_eq!(due("2026-12-23T09:00", old, now), None, "already started");
        assert_eq!(due("2026-12-23T12:00", now - 5 * MINUTE, now), None, "just booked");
        // At night only the 2-hour reminder goes out.
        let late = now + 11 * HOUR;
        assert_eq!(due("2026-12-24T09:30", old, late), None);
        assert_eq!(due("2026-12-23T22:30", old, late), Some("soon"));
    }
}

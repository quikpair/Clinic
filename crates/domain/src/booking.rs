//! Free booking times for one doctor at one clinic on one day (mock-up docs/mockups/bookings.html).
//! Times are clinic time `HH:MM`. Callers pass the doctor's weekly sessions for that weekday, the day's time off and
//! extra sessions, what is already booked, and — for today — the time now, so past times are not offered.

use serde::{Deserialize, Serialize};

/// A weekly session (practitioner_schedules) or an extra session from time off (schedule_exceptions type extra).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub start: String,
    pub end: String,
    /// slot | token
    pub mode: String,
    pub minutes: i64,
    /// Token sessions: most tokens.
    pub max: Option<i64>,
}

/// Leave or blocked time on that day, already cut to the day: `HH:MM`–`HH:MM` (leave: 00:00–23:59).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub start: String,
    pub end: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slot {
    pub time: String,
    pub end: String,
    pub free: bool,
    /// morning | afternoon | evening
    pub part: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenSession {
    pub start: String,
    pub end: String,
    pub part: String,
    /// M or E (today's rule: sessions starting before noon give M1, M2…).
    pub marker: String,
    pub booked: i64,
    /// None: no limit.
    pub left: Option<i64>,
    /// The token the next booking gets.
    pub next: i64,
    /// Closed: time off, past, or full.
    pub open: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Day {
    pub slots: Vec<Slot>,
    pub tokens: Vec<TokenSession>,
    pub free: usize,
    /// Why the clinic is closed on this day, or for a part of it.
    #[serde(default)]
    pub closed: Option<String>,
}

pub fn minutes(t: &str) -> i64 {
    let (h, m) = t.split_once(':').unwrap_or(("0", "0"));
    h.parse::<i64>().unwrap_or(0) * 60 + m.parse::<i64>().unwrap_or(0)
}

pub fn hhmm(m: i64) -> String {
    format!("{:02}:{:02}", m / 60, m % 60)
}

/// Before 12:00 morning, before 16:00 afternoon, then evening (today's day parts).
pub fn part(t: &str) -> &'static str {
    match minutes(t) {
        m if m < 12 * 60 => "morning",
        m if m < 16 * 60 => "afternoon",
        _ => "evening",
    }
}

fn overlaps(a: i64, b: i64, blocks: &[Block]) -> bool {
    blocks.iter().any(|x| a < minutes(&x.end).max(minutes(&x.start) + 1) && minutes(&x.start) < b)
}

/// `booked_slots`: start times already taken (not cancelled). `booked_tokens`: (session start, tokens given, highest
/// token number). `now`: the time now when the day is today, else None (a past day passes "24:00").
pub fn day(sessions: &[Session], blocks: &[Block], booked_slots: &[String], booked_tokens: &[(String, i64, i64)], now: Option<&str>) -> Day {
    let now = now.map(minutes).unwrap_or(-1);
    let mut out = Day::default();
    let mut sessions = sessions.to_vec();
    sessions.sort_by(|a, b| a.start.cmp(&b.start));
    for s in &sessions {
        let (a, b) = (minutes(&s.start), minutes(&s.end));
        if s.mode == "token" {
            let (booked, high) = booked_tokens.iter().find(|(st, _, _)| *st == s.start).map(|(_, n, h)| (*n, *h)).unwrap_or((0, 0));
            let left = s.max.map(|m| (m - booked).max(0));
            let open = !overlaps(a, b, blocks) && now < b && left != Some(0);
            out.tokens.push(TokenSession {
                start: s.start.clone(),
                end: s.end.clone(),
                part: part(&s.start).into(),
                marker: if a < 12 * 60 { "M".into() } else { "E".into() },
                booked,
                left,
                next: high + 1,
                open,
            });
            if open {
                out.free += 1;
            }
            continue;
        }
        let step = s.minutes.max(1);
        let mut t = a;
        while t + step <= b {
            let time = hhmm(t);
            let free = t > now && !overlaps(t, t + step, blocks) && !booked_slots.contains(&time);
            if !out.slots.iter().any(|x| x.time == time) {
                out.free += free as usize;
                out.slots.push(Slot { time: time.clone(), end: hhmm(t + step), free, part: part(&time).into() });
            }
            t += step;
        }
    }
    out.slots.sort_by(|a, b| a.time.cmp(&b.time));
    out
}

/// ISO weekday (1 = Monday) of `YYYY-MM-DD`, without a calendar library (Sakamoto).
pub fn weekday(date: &str) -> Option<i64> {
    let y: i64 = date.get(..4)?.parse().ok()?;
    let m: i64 = date.get(5..7)?.parse().ok()?;
    let d: i64 = date.get(8..10)?.parse().ok()?;
    if !(1..=12).contains(&m) {
        return None;
    }
    const T: [i64; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y2 = if m < 3 { y - 1 } else { y };
    let w = (y2 + y2 / 4 - y2 / 100 + y2 / 400 + T[(m - 1) as usize] + d) % 7; // 0 = Sunday
    Some(if w == 0 { 7 } else { w })
}

/// The day after `YYYY-MM-DD` (or `n` days later).
pub fn add_days(date: &str, n: i64) -> Option<String> {
    let (y, m, d): (i64, i64, i64) = (date.get(..4)?.parse().ok()?, date.get(5..7)?.parse().ok()?, date.get(8..10)?.parse().ok()?);
    // Days from civil (Howard Hinnant).
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let z = era * 146_097 + doe - 719_468 + n + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    Some(format!("{y:04}-{m:02}-{d:02}"))
}

/// Statuses an appointment can move to from `from` (today's lifecycle).
pub fn can_move(from: &str, to: &str) -> bool {
    match to {
        // Paid in advance.
        "booked" => from == "pending_payment",
        // Staff may keep a booking that still waits for its payment.
        "confirmed" => matches!(from, "booked" | "pending_payment"),
        // A no-show who turns up late the same day is still checked in.
        "checked_in" => matches!(from, "booked" | "confirmed" | "no_show"),
        "no_show" => matches!(from, "booked" | "confirmed"),
        "cancelled" => matches!(from, "booked" | "confirmed" | "pending_payment"),
        "rescheduled" => matches!(from, "booked" | "confirmed"),
        "completed" => matches!(from, "checked_in" | "waiting" | "in_consultation"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(start: &str, end: &str, mode: &str, minutes: i64, max: Option<i64>) -> Session {
        Session { start: start.into(), end: end.into(), mode: mode.into(), minutes, max }
    }

    #[test]
    fn slots_tokens_and_blocks() {
        let week = [s("09:00", "10:00", "slot", 15, None), s("17:00", "20:00", "token", 10, Some(3))];
        let d = day(&week, &[], &["09:15".into()], &[("17:00".into(), 2, 2)], None);
        assert_eq!(d.slots.iter().map(|x| x.time.as_str()).collect::<Vec<_>>(), ["09:00", "09:15", "09:30", "09:45"]);
        assert!(!d.slots[1].free);
        assert_eq!(d.tokens[0].left, Some(1));
        assert_eq!(d.tokens[0].next, 3);
        assert_eq!(d.tokens[0].marker, "E");
        assert_eq!(d.free, 4);
        // Blocked 9:20–9:40 takes 9:15 and 9:30; the past (now 9:05) takes 9:00.
        let d = day(&week, &[Block { start: "09:20".into(), end: "09:40".into() }], &[], &[("17:00".into(), 3, 3)], Some("09:05"));
        assert_eq!(d.slots.iter().filter(|x| x.free).map(|x| x.time.as_str()).collect::<Vec<_>>(), ["09:45"]);
        assert!(!d.tokens[0].open, "full");
        // Leave closes everything.
        let d = day(&week, &[Block { start: "00:00".into(), end: "23:59".into() }], &[], &[], None);
        assert_eq!(d.free, 0);
    }

    #[test]
    fn calendar() {
        assert_eq!(weekday("2026-12-23"), Some(3));
        assert_eq!(weekday("2026-12-27"), Some(7));
        assert_eq!(add_days("2026-12-31", 1).as_deref(), Some("2027-01-01"));
        assert_eq!(add_days("2028-02-28", 1).as_deref(), Some("2028-02-29"));
        assert_eq!(add_days("2027-01-01", -1).as_deref(), Some("2026-12-31"));
        assert_eq!(part("11:59"), "morning");
        assert_eq!(part("16:00"), "evening");
        assert!(can_move("booked", "confirmed") && !can_move("cancelled", "confirmed"));
    }
}

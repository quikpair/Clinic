//! Attendance (doc 13): is the person inside the clinic's place, when a forgotten check-out is closed, and what a day
//! becomes. Times are Unix ms; a shift's times are minutes after its day's midnight, which the caller passes in.

use serde::{Deserialize, Serialize};

pub const MINUTE: i64 = 60_000;
pub const HOUR: i64 = 60 * MINUTE;
/// A position less exact than this proves nothing.
pub const WORST_ACCURACY_M: i64 = 100;
/// A position older than this may be from somewhere else.
pub const OLDEST_FIX_S: i64 = 60;
pub const RADIUS_M: (i64, i64) = (50, 1000);
/// Exact points are kept this long; the distance stays.
pub const KEEP_POINTS_DAYS: i64 = 90;

/// A point on earth, in degrees × 10^7.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub lat_e7: i64,
    pub lng_e7: i64,
}

impl Point {
    /// None when it is not a place on earth, or 0,0 (what a broken phone sends).
    pub fn from_degrees(lat: f64, lng: f64) -> Option<Point> {
        let ok = lat.is_finite() && lng.is_finite() && lat.abs() <= 90.0 && lng.abs() <= 180.0 && (lat != 0.0 || lng != 0.0);
        ok.then(|| Point { lat_e7: (lat * 1e7).round() as i64, lng_e7: (lng * 1e7).round() as i64 })
    }
    pub fn degrees(self) -> (f64, f64) {
        (self.lat_e7 as f64 / 1e7, self.lng_e7 as f64 / 1e7)
    }
}

/// "11.2588, 75.7804", as copied from Google Maps.
pub fn parse_point(s: &str) -> Option<Point> {
    let (a, b) = s.trim().trim_matches(['(', ')']).split_once(',')?;
    Point::from_degrees(a.trim().parse().ok()?, b.trim().parse().ok()?)
}

/// Whole metres between two points, rounded up, so a distance shown as 100 m is never outside a 100 m radius.
pub fn distance_m(a: Point, b: Point) -> i64 {
    let ((la1, lo1), (la2, lo2)) = (a.degrees(), b.degrees());
    let (dla, dlo) = ((la2 - la1).to_radians(), (lo2 - lo1).to_radians());
    let h = (dla / 2.0).sin().powi(2) + la1.to_radians().cos() * la2.to_radians().cos() * (dlo / 2.0).sin().powi(2);
    // The few centimetres taken off keep a sum like 100.004 at 100.
    (2.0 * 6_371_008.8 * h.sqrt().min(1.0).asin() - 0.05).ceil().max(0.0) as i64
}

/// A clinic's place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub clinic_id: String,
    pub at: Point,
    pub radius_m: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Where<'a> {
    Inside { place: &'a Place, distance_m: i64 },
    Outside { place: &'a Place, distance_m: i64 },
    Weak { place: &'a Place, distance_m: i64 },
}

/// Where someone stands among the clinics they work in: the nearest one that they are inside of, else the nearest.
/// None: no clinic has a place.
pub fn locate(places: &[Place], at: Point, accuracy_m: i64) -> Option<Where<'_>> {
    let mut near: Vec<(i64, &Place)> = places.iter().map(|p| (distance_m(p.at, at), p)).collect();
    near.sort_by_key(|(d, _)| *d);
    let (distance_m, place) = near.iter().find(|(d, p)| *d <= p.radius_m).or(near.first()).copied()?;
    Some(if !(0..=WORST_ACCURACY_M).contains(&accuracy_m) {
        Where::Weak { place, distance_m }
    } else if distance_m <= place.radius_m {
        Where::Inside { place, distance_m }
    } else {
        Where::Outside { place, distance_m }
    })
}

/// One part of a shift, in minutes after midnight. An end at or before the start is on the next day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub start: i64,
    pub end: i64,
}

impl Part {
    pub fn until(self) -> i64 {
        if self.end <= self.start { self.end + 1440 } else { self.end }
    }
}

/// The company's rules (Settings › Attendance rules).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    pub late_after_min: i64,
    pub half_day_hours: i64,
    /// After shift end: ask "Still at work?".
    pub ask_after_min: i64,
    /// After shift end: checked out by the system.
    pub close_after_hours: i64,
    /// With no shift: checked out by the system this long after check in.
    pub no_shift_hours: i64,
    pub doctors: bool,
}

impl Default for Rules {
    fn default() -> Rules {
        Rules { late_after_min: 10, half_day_hours: 5, ask_after_min: 15, close_after_hours: 2, no_shift_hours: 12, doctors: false }
    }
}

impl Rules {
    pub fn problem(&self) -> Option<&'static str> {
        if !(0..=120).contains(&self.late_after_min) {
            Some("Late after: 0 to 120 minutes")
        } else if !(0..=12).contains(&self.half_day_hours) {
            Some("Half day under: 0 to 12 hours")
        } else if !(1..=8).contains(&self.close_after_hours) {
            Some("Check out by the system: 1 to 8 hours after shift end")
        } else if !(0..self.close_after_hours * 60).contains(&self.ask_after_min) {
            Some("Ask the person before the system checks them out")
        } else if !(self.close_after_hours + 1..=24).contains(&self.no_shift_hours) {
            Some("With no shift: up to 24 hours, and longer than the time after shift end")
        } else {
            None
        }
    }
}

/// The shift as it was when the person checked in: later changes to the shift or the rules never change old days.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shift {
    /// Empty: no shift.
    pub name: String,
    pub parts: Vec<Part>,
    pub late_after_min: i64,
    pub half_day_min: i64,
}

impl Shift {
    pub fn problem(&self) -> Option<&'static str> {
        if self.name.trim().is_empty() || self.name.chars().count() > 40 {
            return Some("Give the shift a name");
        }
        if self.parts.is_empty() || self.parts.len() > 3 {
            return Some("A shift has one to three parts");
        }
        if self.parts.iter().any(|p| !(0..1440).contains(&p.start) || !(0..1440).contains(&p.end) || p.start == p.end) {
            return Some("Give each part a start and an end");
        }
        if self.parts.windows(2).any(|w| w[1].start < w[0].until()) {
            return Some("The parts of a shift follow each other");
        }
        // Checked in for one day, a person could otherwise be in two days' shifts at once.
        let long = self.parts.last().map(|p| p.until()).unwrap_or(0) - self.parts[0].start;
        (long >= 1440).then_some("A shift is shorter than a day")
    }

    /// Checking in at this minute of the day is for the shift that began the evening before.
    pub fn is_for_day_before(&self, minute: i64) -> bool {
        self.parts.iter().any(|p| p.end < p.start && minute < p.end)
    }

    /// The part a check-in is for: the first that has not ended.
    fn part_at(&self, midnight: i64, at: i64) -> Option<usize> {
        self.parts.iter().position(|p| at < midnight + p.until() * MINUTE)
    }

    pub fn end_for(&self, midnight: i64, at: i64) -> Option<i64> {
        self.part_at(midnight, at).map(|i| midnight + self.parts[i].until() * MINUTE)
    }

    /// When the first part is late to start.
    pub fn late_from(&self, midnight: i64) -> Option<i64> {
        self.parts.first().map(|p| midnight + (p.start + self.late_after_min) * MINUTE)
    }

    fn minutes(&self) -> i64 {
        self.parts.iter().map(|p| p.until() - p.start).sum()
    }
}

/// How a forgotten check-out goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limit {
    pub ask_at: i64,
    pub close_at: i64,
    /// The time the system writes: the shift end. None: a manager fills it in.
    pub written: Option<i64>,
}

/// `stay_until`: "Still working" was pressed, and moved the limit to this.
pub fn limit(rules: &Rules, checked_in: i64, shift_end: Option<i64>, stay_until: Option<i64>) -> Limit {
    let close_after = rules.close_after_hours * HOUR;
    let end = shift_end.unwrap_or(checked_in + rules.no_shift_hours * HOUR - close_after);
    let close_at = stay_until.unwrap_or(0).max(end + close_after);
    Limit { ask_at: close_at - close_after + rules.ask_after_min * MINUTE, close_at, written: shift_end }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    In,
    Out,
    /// "Still working": `at` is the new limit.
    Stay,
    /// The system asked "Still at work?".
    Ask,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    // In this order one beats the other: a real check-out beats the system's, a manager's beats both, whichever of them
    // reached this database first.
    System,
    Phone,
    Manager,
}

/// One line of the record. Lines are only ever added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Punch {
    pub id: String,
    pub kind: Kind,
    /// The time that counts. None: closed by the system with no shift.
    pub at: Option<i64>,
    /// When it was written down.
    pub made_at: i64,
    pub source: Source,
    /// The check-in it belongs to (not for a check-in).
    pub pairs_with: Option<String>,
    pub overtime_min: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Review {
    /// Closed by the system.
    Forgot,
    /// Stayed on after the shift: is it overtime?
    Overtime,
    /// Checked in again before the first was closed (two devices while one was offline).
    Twice,
}

/// One check-in with what closed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id: String,
    pub start: i64,
    /// Someone or something closed it.
    pub closed: bool,
    pub end: Option<i64>,
    pub closed_by: Option<Source>,
    pub stay_until: Option<i64>,
    pub asked_at: Option<i64>,
    pub overtime_min: i64,
    pub review: Option<Review>,
}

impl Session {
    pub fn minutes(&self) -> i64 {
        self.end.map(|e| ((e - self.start) / MINUTE).max(0)).unwrap_or(0)
    }
}

/// The sessions one person's record comes to, oldest first.
pub fn sessions(punches: &[Punch]) -> Vec<Session> {
    let mut out: Vec<Session> = punches
        .iter()
        .filter(|p| p.kind == Kind::In)
        .filter_map(|p| {
            let mine = |k: Kind| punches.iter().filter(move |o| o.kind == k && o.pairs_with.as_deref() == Some(p.id.as_str()));
            let end = mine(Kind::Out).max_by_key(|o| (o.source, o.made_at));
            let stay_until = mine(Kind::Stay).filter_map(|o| o.at).max();
            let review = match end.map(|e| e.source) {
                Some(Source::System) => Some(Review::Forgot),
                Some(Source::Phone) if stay_until.is_some() => Some(Review::Overtime),
                _ => None,
            };
            Some(Session {
                id: p.id.clone(),
                start: p.at?,
                closed: end.is_some(),
                end: end.and_then(|e| e.at),
                closed_by: end.map(|e| e.source),
                stay_until,
                asked_at: mine(Kind::Ask).map(|o| o.made_at).max(),
                overtime_min: end.map(|e| e.overtime_min).unwrap_or(0),
                review,
            })
        })
        .collect();
    out.sort_by(|a, b| (a.start, &a.id).cmp(&(b.start, &b.id)));
    for i in 1..out.len() {
        let next = out[i].start;
        let s = &mut out[i - 1];
        if s.closed_by != Some(Source::Manager) && s.review.is_none() && (!s.closed || s.end.is_some_and(|e| e > next)) {
            s.review = Some(Review::Twice);
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Checked in and not yet out.
    In,
    Review,
    Present,
    Late,
    Half,
    Absent,
    /// On leave the whole day.
    Leave,
    Holiday,
    /// Weekly off, or the clinic is closed.
    Off,
    /// The shift has not begun, or there is no shift to miss.
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Day {
    pub status: Status,
    pub late_min: i64,
    pub worked_min: i64,
    pub overtime_min: i64,
}

/// What a day with these sessions is. `shift`: as kept with the first check-in.
pub fn day(shift: &Shift, midnight: i64, sessions: &[Session]) -> Day {
    let worked_min = sessions.iter().map(Session::minutes).sum();
    let overtime_min = sessions.iter().map(|s| s.overtime_min).sum();
    // The first check-in for each part of the shift says if that part began late.
    let mut late_min = 0;
    for (i, p) in shift.parts.iter().enumerate() {
        let first = sessions.iter().find(|s| shift.part_at(midnight, s.start) == Some(i));
        // Someone who worked on from the part before was already there.
        let start = midnight + p.start * MINUTE;
        let there = sessions.iter().any(|s| s.start <= start && s.end.is_none_or(|e| e >= start));
        if let Some(s) = first.filter(|_| !there) {
            let late = (s.start - start) / MINUTE;
            late_min += if late > shift.late_after_min { late } else { 0 };
        }
    }
    // A short shift is not a half day by itself.
    let all = shift.minutes();
    let half_under = if all <= shift.half_day_min { all / 2 } else { shift.half_day_min };
    let status = if sessions.iter().any(|s| s.review.is_some()) {
        Status::Review
    } else if sessions.iter().any(|s| !s.closed) {
        Status::In
    } else if sessions.is_empty() {
        Status::None
    } else if worked_min < half_under {
        Status::Half
    } else if late_min > 0 {
        Status::Late
    } else {
        Status::Present
    };
    Day { status, late_min, worked_min, overtime_min }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLINIC: Point = Point { lat_e7: 112_588_000, lng_e7: 757_804_000 };

    /// About this many metres north of the clinic.
    fn north(m: f64) -> Point {
        Point { lat_e7: CLINIC.lat_e7 + (m / 111_195.08 * 1e7).round() as i64, ..CLINIC }
    }

    fn place(id: &str, at: Point, radius_m: i64) -> Place {
        Place { clinic_id: id.into(), at, radius_m }
    }

    #[test]
    fn inside_outside_and_weak() {
        let p = [place("a", CLINIC, 100)];
        assert_eq!(locate(&p, CLINIC, 5), Some(Where::Inside { place: &p[0], distance_m: 0 }));
        assert!(matches!(locate(&p, north(99.0), 20), Some(Where::Inside { distance_m: 99 | 100, .. })));
        assert!(matches!(locate(&p, north(101.5), 20), Some(Where::Outside { distance_m: 102, .. })));
        assert!(matches!(locate(&p, CLINIC, 100), Some(Where::Inside { .. })));
        assert!(matches!(locate(&p, CLINIC, 101), Some(Where::Weak { .. })));
        assert!(matches!(locate(&p, CLINIC, -1), Some(Where::Weak { .. })));
        assert_eq!(locate(&[], CLINIC, 5), None);
        // The nearest of two they are inside of; one with a large radius counts though another clinic is nearer.
        let two = [place("far", north(300.0), 1000), place("near", CLINIC, 100)];
        assert!(matches!(locate(&two, north(10.0), 5), Some(Where::Inside { place, .. }) if place.clinic_id == "near"));
        assert!(matches!(locate(&two, north(-150.0), 5), Some(Where::Inside { place, .. }) if place.clinic_id == "far"));
    }

    #[test]
    fn points() {
        assert_eq!(parse_point("11.25880, 75.78040"), Some(CLINIC));
        assert_eq!(parse_point("(11.2588,75.7804)"), Some(CLINIC));
        for bad in ["", "11.2", "91, 10", "10, 181", "0, 0", "NaN, 1", "a, b"] {
            assert_eq!(parse_point(bad), None, "{bad}");
        }
    }

    fn shift(parts: &[(i64, i64)]) -> Shift {
        Shift { name: "S".into(), parts: parts.iter().map(|(a, b)| Part { start: a * 60, end: b * 60 }).collect(), late_after_min: 10, half_day_min: 300 }
    }

    const D: i64 = 1_798_000_000_000;
    fn at(h: i64, m: i64) -> i64 {
        D + h * HOUR + m * MINUTE
    }

    #[test]
    fn shifts() {
        let night = shift(&[(20, 8)]);
        assert!(night.is_for_day_before(6 * 60) && !night.is_for_day_before(8 * 60) && !night.is_for_day_before(20 * 60));
        assert!(!shift(&[(9, 17)]).is_for_day_before(60));
        assert_eq!(night.end_for(D, at(19, 50)), Some(at(32, 0)));
        let two = shift(&[(9, 13), (16, 20)]);
        assert_eq!((two.end_for(D, at(8, 50)), two.end_for(D, at(13, 0)), two.end_for(D, at(20, 0))), (Some(at(13, 0)), Some(at(20, 0)), None));
        assert!(two.problem().is_none() && night.problem().is_none());
        for bad in [shift(&[]), shift(&[(9, 9)]), shift(&[(9, 13), (12, 20)]), shift(&[(20, 8), (9, 10)]), shift(&[(9, 13), (16, 10)]), shift(&[(9, 25)])] {
            assert!(bad.problem().is_some(), "{bad:?}");
        }
    }

    #[test]
    fn limits() {
        let r = Rules::default();
        assert!(r.problem().is_none());
        assert_eq!(limit(&r, at(9, 0), Some(at(17, 0)), None), Limit { ask_at: at(17, 15), close_at: at(19, 0), written: Some(at(17, 0)) });
        // Still working: two hours more, asked again, and still written as the shift end.
        assert_eq!(limit(&r, at(9, 0), Some(at(17, 0)), Some(at(21, 0))), Limit { ask_at: at(19, 15), close_at: at(21, 0), written: Some(at(17, 0)) });
        assert_eq!(limit(&r, at(9, 0), None, None), Limit { ask_at: at(19, 15), close_at: at(21, 0), written: None });
        assert!(Rules { ask_after_min: 120, ..Rules::default() }.problem().is_some());
        assert!(Rules { no_shift_hours: 2, ..Rules::default() }.problem().is_some());
    }

    fn punch(id: &str, kind: Kind, time: Option<i64>, source: Source, pairs: Option<&str>) -> Punch {
        Punch { id: id.into(), kind, at: time, made_at: time.unwrap_or(at(23, 0)), source, pairs_with: pairs.map(Into::into), overtime_min: 0 }
    }

    #[test]
    fn who_closed_it() {
        use Kind::*;
        use Source::*;
        let mut p = vec![punch("i", In, Some(at(9, 0)), Phone, None)];
        assert!(!sessions(&p)[0].closed);
        p.push(punch("s", Out, Some(at(17, 0)), System, Some("i")));
        assert_eq!((sessions(&p)[0].end, sessions(&p)[0].review), (Some(at(17, 0)), Some(Review::Forgot)));
        // The real one arrives later (a clinic PC was offline), though it was made before: it wins.
        p.push(punch("r", Out, Some(at(16, 30)), Phone, Some("i")));
        assert_eq!((sessions(&p)[0].end, sessions(&p)[0].review), (Some(at(16, 30)), None));
        // A manager's beats both, and the manager's last one counts.
        p.push(punch("m1", Out, Some(at(16, 0)), Manager, Some("i")));
        p.push(Punch { made_at: at(30, 0), ..punch("m2", Out, Some(at(15, 0)), Manager, Some("i")) });
        p.push(punch("s2", Out, Some(at(17, 0)), System, Some("i")));
        assert_eq!(sessions(&p)[0].end, Some(at(15, 0)));
    }

    #[test]
    fn staying_on_and_two_at_once() {
        use Kind::*;
        use Source::*;
        let stay = [
            punch("i", In, Some(at(9, 0)), Phone, None),
            punch("w", Stay, Some(at(21, 0)), Phone, Some("i")),
            punch("o", Out, Some(at(20, 0)), Phone, Some("i")),
        ];
        assert_eq!((sessions(&stay)[0].review, sessions(&stay)[0].stay_until), (Some(Review::Overtime), Some(at(21, 0))));
        let twice =
            [punch("a", In, Some(at(9, 0)), Phone, None), punch("b", In, Some(at(9, 30)), Phone, None), punch("o", Out, Some(at(17, 0)), Phone, Some("b"))];
        assert_eq!(sessions(&twice).iter().map(|s| s.review).collect::<Vec<_>>(), [Some(Review::Twice), None]);
    }

    /// In and out, each as (hour, minute).
    type Times = ((i64, i64), (i64, i64));

    fn worked(times: &[Times]) -> Vec<Session> {
        let mut p = vec![];
        for (n, (a, b)) in times.iter().enumerate() {
            p.push(punch(&format!("i{n}"), Kind::In, Some(at(a.0, a.1)), Source::Phone, None));
            p.push(punch(&format!("o{n}"), Kind::Out, Some(at(b.0, b.1)), Source::Phone, Some(&format!("i{n}"))));
        }
        sessions(&p)
    }

    #[test]
    fn days() {
        let s = shift(&[(9, 17)]);
        let of = |s: &Shift, t: &[Times]| {
            let d = day(s, D, &worked(t));
            (d.status, d.late_min, d.worked_min)
        };
        assert_eq!(of(&s, &[((8, 56), (17, 4))]), (Status::Present, 0, 488));
        assert_eq!(of(&s, &[((9, 10), (17, 0))]), (Status::Present, 0, 470));
        assert_eq!(of(&s, &[((9, 21), (17, 0))]), (Status::Late, 21, 459));
        assert_eq!(of(&s, &[((9, 0), (13, 0))]), (Status::Half, 0, 240));
        // Out for lunch and back is not late.
        assert_eq!(of(&s, &[((9, 0), (13, 0)), ((14, 0), (17, 0))]), (Status::Present, 0, 420));
        // Two parts: each has its own start; working through the gap is fine.
        let two = shift(&[(9, 13), (16, 20)]);
        assert_eq!(of(&two, &[((9, 0), (13, 0)), ((16, 20), (20, 0))]), (Status::Late, 20, 460));
        assert_eq!(of(&two, &[((9, 0), (18, 0)), ((18, 30), (20, 0))]), (Status::Present, 0, 630));
        // A night, counted on the day it began.
        assert_eq!(of(&shift(&[(20, 8)]), &[((20, 0), (32, 4))]), (Status::Present, 0, 724));
        // A four-hour shift worked in full is a whole day.
        assert_eq!(of(&shift(&[(9, 13)]), &[((9, 0), (13, 0))]).0, Status::Present);
        // No shift: hours only.
        assert_eq!(of(&Shift::default(), &[((11, 0), (12, 0))]), (Status::Present, 0, 60));
        assert_eq!(day(&s, D, &[]).status, Status::None);
    }
}

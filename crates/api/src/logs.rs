//! The server's own log, a file for each day in `<data>/logs`, for super admin › Logs. Phones, emails, passwords and
//! keys are blacked out before a line is written; staff and patients' names are never logged in the first place.

use axum::extract::{MatchedPath, Request};
use axum::http::HeaderValue;
use axum::middleware::Next;
use axum::response::Response;
use serde::Serialize;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tracing::Instrument;

/// Kept for 14 days.
pub const KEEP: usize = 14;

/// A number for each request: written on every line it logs and told to the caller in `x-request-no`.
/// Only the route's pattern is written, never the address itself, which can hold a private link.
pub async fn number(req: Request, next: Next) -> Response {
    let no = format!("{:08x}", rand::random::<u32>());
    let path = req.extensions().get::<MatchedPath>().map(|p| p.as_str().to_owned()).unwrap_or_default();
    let span = tracing::error_span!("request", no = %no, method = %req.method(), path = %path, company = tracing::field::Empty);
    let mut r = next.run(req).instrument(span).await;
    if let Ok(v) = HeaderValue::from_str(&no) {
        r.headers_mut().insert("x-request-no", v);
    }
    r
}

#[derive(Default)]
struct Open {
    day: String,
    file: Option<File>,
}

/// Where the log lines go. Clone it for every writer.
#[derive(Clone)]
pub struct DayLog {
    dir: PathBuf,
    open: Arc<Mutex<Open>>,
}

impl DayLog {
    pub fn new(dir: PathBuf) -> DayLog {
        DayLog { dir, open: Default::default() }
    }

    fn put(&self, text: &str, day: &str) -> io::Result<()> {
        let mut o = self.open.lock().map_err(|_| io::Error::other("log"))?;
        if o.file.is_none() || o.day != day {
            std::fs::create_dir_all(&self.dir)?;
            let mut how = std::fs::OpenOptions::new();
            how.create(true).append(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut how, 0o600);
            o.file = Some(how.open(self.dir.join(format!("{day}.log")))?);
            o.day = day.to_owned();
            for old in days(&self.dir).into_iter().skip(KEEP) {
                let _ = std::fs::remove_file(self.dir.join(format!("{old}.log")));
            }
        }
        o.file.as_mut().map_or(Ok(()), |f| f.write_all(text.as_bytes()))
    }
}

impl Write for DayLog {
    /// One call is one whole line of the log.
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        // A full disk must not stop the server from answering.
        let _ = self.put(&clean(&String::from_utf8_lossy(b)), &clinicflow_store::today());
        Ok(b.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn is_day(s: &str) -> bool {
    s.len() == 10 && s.bytes().enumerate().all(|(i, c)| if i == 4 || i == 7 { c == b'-' } else { c.is_ascii_digit() })
}

/// Days there is a log for, newest first.
pub fn days(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".log").filter(|d| is_day(d)).map(str::to_owned))
        .collect();
    v.sort_unstable_by(|a, b| b.cmp(a));
    v
}

/// The file of one day; None for anything that is not a day we have.
pub fn file(dir: &Path, day: &str) -> Option<PathBuf> {
    days(dir).iter().any(|d| d == day).then(|| dir.join(format!("{day}.log")))
}

const HIDDEN: &str = "•••";

/// Words whose value is a secret: `password=…`, `token: …`, `Bearer …`.
const SECRET: [&str; 8] = ["password", "passwd", "secret", "token", "api_key", "apikey", "authorization", "bearer"];

/// Black out what must never be kept, and terminal colours.
pub fn clean(line: &str) -> String {
    let mut plain = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            plain.push(c);
        }
    }
    let mut out = String::with_capacity(plain.len());
    let mut hide_next = false;
    for piece in plain.split_inclusive([' ', '\n', ',', '"', '(', ')', '{', '}', '\'']) {
        let (word, end) = match piece.char_indices().last() {
            Some((i, c)) if " \n,\"(){}'".contains(c) => piece.split_at(i),
            _ => (piece, ""),
        };
        if word.is_empty() {
            out.push_str(end);
            continue;
        }
        let low = word.to_ascii_lowercase();
        let secret = SECRET.iter().find_map(|s| low.find(s).map(|i| i + s.len()));
        if hide_next && !matches!(word, "=" | ":") {
            // "Authorization: Bearer x": the word after Bearer is the secret.
            hide_next = low == "bearer";
            out.push_str(if hide_next { word } else { HIDDEN });
        } else if let Some(at) = secret {
            match word[at..].find(['=', ':']).map(|i| at + i + 1) {
                Some(v) if v < word.len() => {
                    out.push_str(&word[..v]);
                    out.push_str(HIDDEN);
                }
                _ => {
                    out.push_str(word);
                    hide_next = true;
                }
            }
        } else {
            out.push_str(&hide_word(word));
        }
        out.push_str(end);
        if end == "\n" {
            hide_next = false;
        }
    }
    out
}

fn hide_word(w: &str) -> String {
    if let Some((scheme, rest)) = w.split_once("://") {
        // user:password@host
        return match rest.rsplit_once('@') {
            Some((_, host)) => format!("{scheme}://{HIDDEN}@{}", hide_digits(host)),
            None => format!("{scheme}://{}", hide_digits(rest)),
        };
    }
    if w.split_once('@').is_some_and(|(a, b)| !a.is_empty() && b.contains('.')) {
        return match w.split_once('=') {
            Some((k, _)) => format!("{k}={HIDDEN}"),
            None => HIDDEN.into(),
        };
    }
    hide_digits(w)
}

/// Ten to thirteen digits in a row, on their own, are a phone (or as good as one).
fn hide_digits(w: &str) -> String {
    let b = w.as_bytes();
    let (mut out, mut i, mut from) = (String::new(), 0, 0);
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        let alone =
            !(start > 0 && (b[start - 1].is_ascii_alphabetic() || b[start - 1] == b'-')) && !(i < b.len() && (b[i].is_ascii_alphabetic() || b[i] == b'-'));
        if (10..=13).contains(&(i - start)) && alone {
            out.push_str(&w[from..start]);
            out.push_str(HIDDEN);
            from = i;
        }
    }
    out.push_str(&w[from..]);
    out
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Line {
    /// `2026-12-25T04:10:09.123Z`, UTC.
    pub at: String,
    /// ERROR | WARN | INFO
    pub level: String,
    pub text: String,
}

/// The newest `most` lines of a day that hold every word of `find`. `all`: also those that are not a problem.
pub fn read(path: &Path, find: &str, all: bool, most: usize) -> io::Result<Vec<Line>> {
    let text = String::from_utf8_lossy(&std::fs::read(path)?).into_owned();
    let mut lines: Vec<Line> = vec![];
    for l in text.lines() {
        let mut p = l.trim_start().splitn(2, ' ');
        let (at, rest) = (p.next().unwrap_or_default(), p.next().unwrap_or_default().trim_start());
        let level = rest.split(' ').next().unwrap_or_default();
        if at.len() > 19 && at.as_bytes()[10] == b'T' && matches!(level, "ERROR" | "WARN" | "INFO" | "DEBUG" | "TRACE") {
            lines.push(Line { at: at.into(), level: level.into(), text: rest[level.len()..].trim_start().into() });
        } else if let Some(last) = lines.last_mut() {
            last.text.push('\n');
            last.text.push_str(l);
        }
    }
    let words: Vec<String> = find.to_lowercase().split_whitespace().map(str::to_owned).collect();
    Ok(lines
        .into_iter()
        .rev()
        .filter(|l| all || matches!(l.level.as_str(), "ERROR" | "WARN"))
        .filter(|l| {
            let t = l.text.to_lowercase();
            words.iter().all(|w| t.contains(w))
        })
        .take(most)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_things_are_blacked_out() {
        let c = |s: &str| clean(s);
        assert_eq!(c("sent to 919544446002 ok"), "sent to ••• ok");
        assert_eq!(c("phone=+919544446002"), "phone=+•••");
        assert_eq!(c("mail to asha@clinic.in failed"), "mail to ••• failed");
        assert_eq!(c("postgres://me:pw@10.0.0.1:5432/x down"), "postgres://•••@10.0.0.1:5432/x down");
        assert_eq!(c("password=abc token: xyz next"), "password=••• token: ••• next");
        assert_eq!(c("{\"password\":\"abc\"}"), "{\"password\":\"•••\"}");
        assert_eq!(c("Authorization: Bearer abc.def x"), "Authorization: Bearer ••• x");
        // Numbers of ours stay, so they can be searched.
        let id = "0198f3a2-1234-7abc-8def-012345678901 no=1a2b3c4d \u{1b}[33mWARN\u{1b}[0m";
        assert_eq!(c(id), "0198f3a2-1234-7abc-8def-012345678901 no=1a2b3c4d WARN");
    }

    #[test]
    fn kept_read_and_dropped() {
        let dir = std::env::temp_dir().join(format!("cf-logs-{}", clinicflow_domain::new_id()));
        let log = DayLog::new(dir.clone());
        for d in 1..=16 {
            log.put(&format!("2026-12-{d:02}T01:00:00.000000Z  INFO a: up\n"), &format!("2026-12-{d:02}")).unwrap();
        }
        assert_eq!(days(&dir).len(), KEEP);
        assert!(file(&dir, "2026-12-01").is_none() && file(&dir, "../seal").is_none());
        log.put("2026-12-16T02:00:00.000000Z  WARN request{no=1a2b company=demo}: b: not sent\nmore\n", "2026-12-16").unwrap();
        let f = file(&dir, "2026-12-16").unwrap();
        let got = read(&f, "", false, 10).unwrap();
        assert_eq!((got.len(), got[0].text.as_str()), (1, "request{no=1a2b company=demo}: b: not sent\nmore"));
        assert_eq!(read(&f, "", true, 10).unwrap().len(), 2);
        assert_eq!(read(&f, "DEMO 1a2b", true, 10).unwrap().len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

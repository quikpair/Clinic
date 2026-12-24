//! A small PDF writer for papers sent to patients: A5 pages of text, lines and simple tables in the built-in
//! Helvetica, so no font is carried along. Letters outside Western European scripts cannot be written: [`encode`] says
//! so, and the caller refuses rather than print a paper with letters missing.

use std::fmt::Write;

pub const WIDTH: f32 = 419.5;
pub const HEIGHT: f32 = 595.3;
pub const MARGIN: f32 = 34.0;

#[rustfmt::skip]
const PLAIN: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278,
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556,
    1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778,
    667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556,
    333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556,
    556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];
#[rustfmt::skip]
const BOLD: [u16; 95] = [
    278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278,
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611,
    975, 722, 722, 722, 722, 667, 611, 778, 722, 278, 556, 722, 611, 833, 722, 778,
    667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 333, 278, 333, 584, 556,
    333, 556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556, 278, 889, 611, 611,
    611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, 389, 280, 389, 584,
];

/// The text in the PDF's own letters (WinAnsi), or the first letter it does not have.
pub fn encode(s: &str) -> Result<Vec<u8>, char> {
    let mut out = Vec::with_capacity(s.len());
    for c in s.chars() {
        out.push(match c {
            ' '..='~' => c as u8,
            '\u{a0}'..='\u{ff}' => c as u32 as u8,
            '\t' | '\n' | '\r' => b' ',
            '€' => 0x80,
            '…' => 0x85,
            '‘' => 0x91,
            '’' => 0x92,
            '“' => 0x93,
            '”' => 0x94,
            '•' => 0x95,
            '–' => 0x96,
            '—' => 0x97,
            '\u{200b}'..='\u{200d}' | '\u{feff}' => continue,
            '₹' => {
                out.extend(b"Rs ");
                continue;
            }
            '≤' => {
                out.extend(b"<=");
                continue;
            }
            '≥' => {
                out.extend(b">=");
                continue;
            }
            _ => return Err(c),
        });
    }
    Ok(out)
}

pub fn width(s: &str, size: f32, bold: bool) -> f32 {
    let table = if bold { &BOLD } else { &PLAIN };
    let sum: u32 = encode(s).unwrap_or_default().iter().map(|b| if (32..127).contains(b) { u32::from(table[usize::from(b - 32)]) } else { 600 }).sum();
    sum as f32 * size / 1000.0
}

/// Lines no wider than `max`; line breaks in the text are kept and a word longer than a line is cut.
pub fn wrap(s: &str, size: f32, bold: bool, max: f32) -> Vec<String> {
    let mut lines = vec![];
    for part in s.lines() {
        let mut line = String::new();
        for word in part.split_whitespace() {
            let mut word = word.to_owned();
            let longer = if line.is_empty() { word.clone() } else { format!("{line} {word}") };
            if width(&longer, size, bold) <= max {
                line = longer;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            while width(&word, size, bold) > max && word.chars().count() > 1 {
                let mut n = word.chars().count();
                while n > 1 && width(&word.chars().take(n).collect::<String>(), size, bold) > max {
                    n -= 1;
                }
                lines.push(word.chars().take(n).collect());
                word = word.chars().skip(n).collect();
            }
            line = word;
        }
        if !line.is_empty() {
            lines.push(line);
        }
    }
    lines
}

/// Pages being written; positions count from the top left corner.
pub struct Pdf {
    title: String,
    pages: Vec<String>,
    /// Where the next line goes.
    pub y: f32,
    /// Written at the top of every page after the first.
    pub running: String,
}

impl Pdf {
    pub fn new(title: &str) -> Pdf {
        Pdf { title: title.into(), pages: vec![String::new()], y: MARGIN, running: String::new() }
    }

    fn page(&mut self) -> &mut String {
        self.pages.last_mut().expect("a PDF has a page")
    }

    /// Start a new page when `height` does not fit on this one.
    pub fn room(&mut self, height: f32) {
        if self.y + height <= HEIGHT - MARGIN || self.y <= MARGIN + 24.0 {
            return;
        }
        self.pages.push(String::new());
        self.y = MARGIN;
        let running = format!("{}, page {}", self.running, self.pages.len());
        self.text(MARGIN, 8.5, false, &running);
        self.y += 24.0;
    }

    /// One line of text whose top is at `self.y`; does not move down.
    pub fn text(&mut self, x: f32, size: f32, bold: bool, s: &str) {
        let y = HEIGHT - self.y - size;
        let mut t = String::new();
        for b in encode(s).unwrap_or_default() {
            match b {
                b'(' | b')' | b'\\' => {
                    t.push('\\');
                    t.push(char::from(b));
                }
                32..=126 => t.push(char::from(b)),
                _ => _ = write!(t, "\\{b:03o}"),
            }
        }
        _ = writeln!(self.page(), "BT /F{} {size:.1} Tf {x:.1} {y:.1} Td ({t}) Tj ET", if bold { 2 } else { 1 });
    }

    /// Text ending at `right`.
    pub fn text_right(&mut self, right: f32, size: f32, bold: bool, s: &str) {
        self.text(right - width(s, size, bold), size, bold, s);
    }

    /// Wrapped text; moves down past it.
    pub fn block(&mut self, x: f32, size: f32, bold: bool, max: f32, s: &str) {
        for l in wrap(s, size, bold, max) {
            self.room(size * 1.4);
            self.text(x, size, bold, &l);
            self.y += size * 1.4;
        }
    }

    /// A thin line across the page.
    pub fn rule(&mut self) {
        let y = HEIGHT - self.y;
        _ = writeln!(self.page(), "0.6 w 0.6 G {MARGIN:.1} {y:.1} m {:.1} {y:.1} l S 0 G", WIDTH - MARGIN);
    }

    pub fn finish(self) -> Vec<u8> {
        let n = self.pages.len();
        let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 6 + 2 * i)).collect();
        let hex: String = self.title.encode_utf16().map(|u| format!("{u:04X}")).collect();
        let font = |name: &str| format!("<< /Type /Font /Subtype /Type1 /BaseFont /{name} /Encoding /WinAnsiEncoding >>");
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R /Lang (en) >>".to_owned(),
            format!("<< /Type /Pages /Count {n} /Kids [{}] >>", kids.join(" ")),
            font("Helvetica"),
            font("Helvetica-Bold"),
            format!("<< /Title <FEFF{hex}> /Producer (ClinicFlow) >>"),
        ];
        for (i, p) in self.pages.iter().enumerate() {
            objects.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {WIDTH} {HEIGHT}] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents {} 0 R >>",
                7 + 2 * i
            ));
            objects.push(format!("<< /Length {} >>\nstream\n{p}endstream", p.len()));
        }
        let mut out = String::from("%PDF-1.4\n");
        let mut at = vec![];
        for (i, o) in objects.iter().enumerate() {
            at.push(out.len());
            _ = write!(out, "{} 0 obj\n{o}\nendobj\n", i + 1);
        }
        let start = out.len();
        _ = write!(out, "xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        for a in at {
            _ = writeln!(out, "{a:010} 00000 n ");
        }
        _ = write!(out, "trailer\n<< /Size {} /Root 1 0 R /Info 5 0 R >>\nstartxref\n{start}\n%%EOF\n", objects.len() + 1);
        out.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters() {
        assert_eq!(encode("Dr. José – 5°"), Ok(b"Dr. Jos\xe9 \x96 5\xb0".to_vec()));
        assert_eq!(encode("₹50"), Ok(b"Rs 50".to_vec()));
        assert_eq!(encode("Ravi രവി"), Err('ര'));
    }

    #[test]
    fn wraps() {
        assert!((width("Hello", 10.0, false) - 22.78).abs() < 0.01);
        let l = wrap("one two three\nfour", 10.0, false, 40.0);
        assert_eq!(l, ["one two", "three", "four"]);
        let long = "x".repeat(50);
        let l = wrap(&long, 10.0, false, 60.0);
        assert!(l.len() > 3 && l.iter().all(|l| width(l, 10.0, false) <= 60.0));
        assert_eq!(l.concat(), long);
    }

    /// Every object is where the table at the end says it is.
    #[test]
    fn file_is_whole() {
        let mut p = Pdf::new("Paper");
        p.running = "Ravi".into();
        for i in 0..80 {
            p.block(MARGIN, 10.0, false, 300.0, &format!("Line {i} (a\\b)"));
        }
        let f = String::from_utf8(p.finish()).unwrap();
        assert!(f.contains("/Count 3") && f.contains("Ravi, page 2") && f.contains("Line 3 \\(a\\\\b\\)"));
        let start: usize = f.rsplit("startxref\n").next().unwrap().lines().next().unwrap().parse().unwrap();
        let table: Vec<&str> = f[start..].lines().collect();
        assert_eq!(table[0], "xref");
        for (i, l) in table[3..].iter().take_while(|l| l.ends_with(" n ")).enumerate() {
            assert!(f[l[..10].parse::<usize>().unwrap()..].starts_with(&format!("{} 0 obj", i + 1)));
        }
        for s in f.split("/Length ").skip(1) {
            let n: usize = s.split(' ').next().unwrap().parse().unwrap();
            assert!(s.split_once("stream\n").unwrap().1[n..].starts_with("endstream"));
        }
    }
}

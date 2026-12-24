//! An Excel workbook (.xlsx) as the CSV text the import already reads: the first visible sheet that has something in
//! it, with one line per sheet row so that row numbers match what Excel shows. The file comes from outside, so its
//! unpacked size, rows and columns are limited, and cells are read one by one instead of as a whole grid (one stray
//! cell in the last corner would otherwise ask for billions).

use calamine::{DataRef, Reader, SheetVisible, Xlsx};
use serde::Serialize;
use std::collections::BTreeMap;
use std::io::{Cursor, Read};

const MAX_UNPACKED: u64 = 50 * 1024 * 1024;
const MAX_COLUMNS: u32 = 100;
/// The import takes 5,000 rows and their headings.
const MAX_ROWS: usize = clinicflow_store::repo::imports::MAX_ROWS + 1;

const UNREADABLE: &str = "This Excel file could not be read. If it has a password, remove it; or save it as CSV UTF-8 and choose that file.";

#[derive(Debug, Serialize)]
pub struct Sheet {
    pub text: String,
    pub sheet: String,
    /// Other sheets with nothing read from them.
    pub others: usize,
}

pub fn read(bytes: Vec<u8>) -> Result<Sheet, String> {
    small_enough(&bytes)?;
    let mut book = Xlsx::new(Cursor::new(bytes)).map_err(|_| UNREADABLE)?;
    let names: Vec<String> = book.sheets_metadata().iter().filter(|s| s.visible == SheetVisible::Visible).map(|s| s.name.clone()).collect();
    for name in &names {
        let rows = rows(&mut book, name)?;
        if !rows.is_empty() {
            return Ok(Sheet { text: csv(&rows), sheet: name.clone(), others: names.len() - 1 });
        }
    }
    Err("The file is empty".into())
}

/// Unpacks everything once, counting: the sizes written in the file cannot be trusted.
fn small_enough(bytes: &[u8]) -> Result<(), String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| UNREADABLE)?;
    let mut left = MAX_UNPACKED;
    for i in 0..zip.len() {
        let part = zip.by_index(i).map_err(|_| UNREADABLE)?;
        let n = std::io::copy(&mut part.take(left + 1), &mut std::io::sink()).map_err(|_| UNREADABLE)?;
        left = left.checked_sub(n).ok_or("This Excel file is too big. Keep only the list to import in it, without pictures.")?;
    }
    Ok(())
}

fn rows(book: &mut Xlsx<Cursor<Vec<u8>>>, name: &str) -> Result<BTreeMap<u32, Vec<String>>, String> {
    let mut out: BTreeMap<u32, Vec<String>> = BTreeMap::new();
    let mut cells = book.worksheet_cells_reader(name).map_err(|_| UNREADABLE)?;
    while let Some((cell, style)) = cells.next_cell_with_style_id().map_err(|_| UNREADABLE)? {
        let (row, col) = cell.get_position();
        let format = cells.styles().get(style).and_then(|s| s.number_format.as_ref()).map_or("", |f| f.format_code.as_str());
        let text = shown(cell.get_value(), format);
        if text.is_empty() || col >= MAX_COLUMNS {
            continue;
        }
        let r = out.entry(row).or_default();
        if r.len() <= col as usize {
            r.resize(col as usize + 1, String::new());
        }
        r[col as usize] = text;
        if out.len() > MAX_ROWS {
            return Err(format!("The sheet {name} has more than {} rows. Split it into smaller files.", MAX_ROWS - 1));
        }
    }
    Ok(out)
}

/// The letters of a number format that mean something: without quoted words, colours and escaped signs.
fn letters(format: &str) -> String {
    let (mut out, mut it) = (String::new(), format.chars());
    while let Some(c) = it.next() {
        match c {
            // Positive numbers come first; the other parts are for negative numbers and text.
            ';' => break,
            '"' => while it.next().is_some_and(|c| c != '"') {},
            '[' => while it.next().is_some_and(|c| c != ']') {},
            '\\' | '_' | '*' => {
                it.next();
            }
            c => out.push(c.to_ascii_lowercase()),
        }
    }
    out
}

/// A cell as the sheet shows it, as far as it matters for a list.
fn shown(v: &DataRef, format: &str) -> String {
    match v {
        DataRef::Empty => String::new(),
        DataRef::String(s) => s.trim().to_owned(),
        DataRef::SharedString(s) => s.trim().to_owned(),
        DataRef::DateTime(d) if d.is_datetime() => {
            let f = letters(format);
            if f.contains('h') && !f.contains(['d', 'y']) {
                let minutes = (d.as_f64().fract() * 1440.0).round() as i64 % 1440;
                return format!("{:02}:{:02}", minutes / 60, minutes % 60);
            }
            let (y, m, day, ..) = d.to_ymd_hms_milli();
            match (f.contains('d'), f.contains('y')) {
                // "May-28" is a month: an expiry then means its last day.
                (false, true) => format!("{m:02}/{y}"),
                // Excel made "05/28" into 28 May of this year. The year was never typed, so it is not given.
                (true, false) => format!("{day:02}/{m:02}"),
                _ => format!("{day:02}/{m:02}/{y}"),
            }
        }
        DataRef::Float(n) => number(*n, &letters(format)),
        DataRef::Int(n) => number(*n as f64, &letters(format)),
        other => calamine::Data::from(other.clone()).to_string(),
    }
}

fn number(n: f64, format: &str) -> String {
    if format.contains('%') {
        return format!("{}%", plain(n * 100.0));
    }
    // Numbers kept at a fixed length, such as file number 00042.
    if format.len() > 1 && n >= 0.0 && n.fract() == 0.0 && format.chars().all(|c| c == '0') {
        return format!("{n:0width$.0}", width = format.len().min(30));
    }
    plain(n)
}

/// Without 1e9 and without the tail of 30.910000000000004.
fn plain(n: f64) -> String {
    let s = format!("{n:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_owned() }
}

fn csv(rows: &BTreeMap<u32, Vec<String>>) -> String {
    let (mut out, mut at, mut first) = (String::new(), 0, true);
    for (n, cells) in rows {
        while at < *n {
            out.push('\n');
            at += 1;
        }
        for (i, c) in cells.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            // A line break inside a cell would shift the row numbers. Headings decide the separator, so theirs go.
            let c = c.replace(['\r', '\n'], " ");
            let c = if first { c.replace([',', ';', '\t'], " ") } else { c };
            if c.contains([',', '"']) {
                out += &format!("\"{}\"", c.replace('"', "\"\""));
            } else {
                out += &c;
            }
        }
        first = false;
    }
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use clinicflow_domain::import;
    use std::io::Write;

    /// A small workbook: a hidden sheet, an empty one, then `cells`. Styles: 1 date, 2 month and year, 3 day and
    /// month, 4 per cent, 5 five digits, 6 and 7 a time.
    fn book(cells: &str) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(Cursor::new(vec![]));
        let main = "xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"";
        let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let sheet = |d: &str| format!("<worksheet {main}><sheetData>{d}</sheetData></worksheet>");
        let files = [
            ("[Content_Types].xml", "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"/>".to_owned()),
            (
                "_rels/.rels",
                format!(
                    "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
                     <Relationship Id=\"r1\" Type=\"{rel}/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>"
                ),
            ),
            (
                "xl/workbook.xml",
                format!(
                    "<workbook {main} xmlns:r=\"{rel}\"><sheets><sheet name=\"Old\" sheetId=\"1\" state=\"hidden\" r:id=\"r1\"/>\
                     <sheet name=\"Notes\" sheetId=\"2\" r:id=\"r2\"/><sheet name=\"List\" sheetId=\"3\" r:id=\"r3\"/></sheets></workbook>"
                ),
            ),
            (
                "xl/_rels/workbook.xml.rels",
                format!(
                    "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{}\
                     <Relationship Id=\"r9\" Type=\"{rel}/styles\" Target=\"styles.xml\"/></Relationships>",
                    [1, 2, 3].map(|i| format!("<Relationship Id=\"r{i}\" Type=\"{rel}/worksheet\" Target=\"worksheets/sheet{i}.xml\"/>")).concat()
                ),
            ),
            (
                "xl/styles.xml",
                format!(
                    "<styleSheet {main}><numFmts count=\"4\"><numFmt numFmtId=\"170\" formatCode=\"dd/mm/yyyy;@\"/><numFmt numFmtId=\"171\" formatCode=\"mmm\\-yy\"/>\
                     <numFmt numFmtId=\"172\" formatCode=\"[$-409]d\\-mmm;@\"/><numFmt numFmtId=\"173\" formatCode=\"00000\"/></numFmts>\
                     <cellXfs count=\"8\">{}</cellXfs></styleSheet>",
                    [0, 170, 171, 172, 9, 173, 20, 18].map(|i| format!("<xf numFmtId=\"{i}\" applyNumberFormat=\"1\"/>")).concat()
                ),
            ),
            ("xl/worksheets/sheet1.xml", sheet("<row r=\"1\"><c r=\"A1\"><v>1</v></c></row>")),
            ("xl/worksheets/sheet2.xml", sheet("")),
            ("xl/worksheets/sheet3.xml", sheet(cells)),
        ];
        for (name, body) in files {
            z.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap().into_inner()
    }

    fn text(at: &str, s: &str) -> String {
        format!("<c r=\"{at}\" t=\"inlineStr\"><is><t>{s}</t></is></c>")
    }

    #[test]
    fn reads_cells_as_the_sheet_shows_them() {
        // 46905 is 1 June 2028; 46170 is 28 May 2026.
        let cells = format!(
            "<row r=\"1\">{}{}</row><row r=\"3\">{}<c r=\"B3\"><v>9876543210</v></c><c r=\"C3\" s=\"1\"><v>46170</v></c><c r=\"D3\" s=\"2\"><v>46905</v></c>\
             <c r=\"E3\" s=\"3\"><v>46170</v></c><c r=\"F3\" s=\"4\"><v>0.12</v></c><c r=\"G3\" s=\"5\"><v>42</v></c><c r=\"H3\"><v>30.910000000000004</v></c></row>",
            text("A1", "Name, full"),
            text("B1", "Mobile"),
            text("A3", "Khan, \"Appu\"\nAhmed"),
        );
        let s = read(book(&cells)).unwrap();
        assert_eq!((s.sheet.as_str(), s.others), ("List", 1));
        let rows = import::read(&s.text);
        assert_eq!(rows[0], (1, vec!["Name  full".into(), "Mobile".into()]));
        assert_eq!(rows[1].0, 3, "the row number Excel shows");
        assert_eq!(rows[1].1, ["Khan, \"Appu\" Ahmed", "9876543210", "28/05/2026", "06/2028", "28/05", "12%", "00042", "30.91"]);
        let r = &rows[1].1;
        assert_eq!(import::date(&r[2]).as_deref(), Some("2026-05-28"));
        assert_eq!(import::expiry(&r[3]).as_deref(), Some("2028-06-30"), "a month means its last day");
        assert_eq!((import::date(&r[4]), import::whole(&r[5])), (None, Some(12)), "a date without a year is refused");
    }

    #[test]
    fn reads_times() {
        let cells = "<row r=\"1\"><c r=\"A1\" s=\"6\"><v>0.375</v></c><c r=\"B1\" s=\"7\"><v>0.72916666666666663</v></c></row>";
        assert_eq!(import::read(&read(book(cells)).unwrap().text)[0].1, ["09:00", "17:30"]);
    }

    #[test]
    fn a_stray_cell_far_away_and_bad_files_do_no_harm() {
        let s = read(book(&format!("<row r=\"1\">{}</row><row r=\"1048576\"><c r=\"XFD1048576\"><v>1</v></c></row>", text("A1", "Name")))).unwrap();
        assert_eq!(import::read(&s.text).len(), 1);
        assert_eq!(read(book("")).unwrap_err(), "The file is empty");
        assert_eq!(read(b"Name,Phone".to_vec()).unwrap_err(), UNREADABLE);
        let many: String = (1..=MAX_ROWS + 1).map(|r| format!("<row r=\"{r}\"><c r=\"A{r}\"><v>1</v></c></row>")).collect();
        assert!(read(book(&many)).unwrap_err().contains("more than 5000 rows"));
        // 60 MB of spaces packs into a few KB.
        let big = format!("<row r=\"1\">{}</row>", " ".repeat(60 * 1024 * 1024));
        let packed = book(&big);
        assert!(packed.len() < 1024 * 1024 && read(packed).unwrap_err().contains("too big"));
    }
}

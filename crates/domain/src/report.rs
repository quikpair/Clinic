//! Report tables (port step 9a): one shape for every report, shown, printed and saved as CSV the same way.

use crate::Paise;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Text,
    /// `YYYY-MM-DD`
    Day,
    Number,
    Percent,
    Minutes,
    /// Paise.
    Money,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Column {
    pub label: String,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Cell {
    Number(i64),
    /// Also "nothing to show": an empty text.
    Text(String),
}

impl From<i64> for Cell {
    fn from(n: i64) -> Cell {
        Cell::Number(n)
    }
}
impl From<String> for Cell {
    fn from(s: String) -> Cell {
        Cell::Text(s)
    }
}
impl From<Option<i64>> for Cell {
    fn from(n: Option<i64>) -> Cell {
        n.map(Cell::Number).unwrap_or_else(|| Cell::Text(String::new()))
    }
}
impl From<Option<String>> for Cell {
    fn from(s: Option<String>) -> Cell {
        Cell::Text(s.unwrap_or_default())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Table {
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Cell>>,
    /// The last line, same columns; empty when a total means nothing.
    pub totals: Vec<Cell>,
    /// How to read it, in a sentence.
    pub note: String,
}

impl Table {
    pub fn new(columns: &[(&str, Kind)], rows: Vec<Vec<Cell>>, note: &str) -> Table {
        Table { columns: columns.iter().map(|(l, k)| Column { label: (*l).into(), kind: *k }).collect(), rows, totals: vec![], note: note.into() }
    }

    /// Add up the number and money columns under "Total" (percentages and minutes do not add up).
    pub fn with_totals(mut self) -> Table {
        if self.rows.is_empty() {
            return self;
        }
        self.totals = self
            .columns
            .iter()
            .enumerate()
            .map(|(i, c)| match c.kind {
                _ if i == 0 => Cell::Text("Total".into()),
                Kind::Number | Kind::Money => {
                    Cell::Number(self.rows.iter().filter_map(|r| if let Some(Cell::Number(n)) = r.get(i) { Some(*n) } else { None }).sum())
                }
                _ => Cell::Text(String::new()),
            })
            .collect();
        self
    }

    /// For Excel and accounting software: rupees as plain numbers (`1234.50`).
    pub fn csv(&self) -> String {
        let line = |cells: Vec<String>| cells.join(",") + "\r\n";
        let mut out = line(self.columns.iter().map(|c| quote(&c.label)).collect());
        for r in self.rows.iter().chain((!self.totals.is_empty()).then_some(&self.totals)) {
            out += &line(
                r.iter()
                    .zip(&self.columns)
                    .map(|(cell, c)| match cell {
                        Cell::Number(n) if c.kind == Kind::Money => plain_rupees(*n),
                        Cell::Number(n) => n.to_string(),
                        Cell::Text(t) => quote(t),
                    })
                    .collect(),
            );
        }
        out
    }
}

fn plain_rupees(paise: i64) -> String {
    format!("{}{}.{:02}", if paise < 0 { "-" } else { "" }, paise.unsigned_abs() / 100, paise.unsigned_abs() % 100)
}

/// Quote a text. One that a spreadsheet would run as a formula (typed by someone as a name or reason) stays text.
pub(crate) fn quote(t: &str) -> String {
    let t = if t.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{t}") } else { t.to_owned() };
    if t.contains([',', '"', '\n', '\r']) { format!("\"{}\"", t.replace('"', "\"\"")) } else { t }
}

/// How a cell reads on screen.
pub fn show(cell: &Cell, kind: Kind) -> String {
    match (cell, kind) {
        (Cell::Text(t), _) => t.clone(),
        (Cell::Number(n), Kind::Money) => Paise(*n).to_string(),
        (Cell::Number(n), Kind::Percent) => format!("{n} %"),
        (Cell::Number(n), Kind::Minutes) => format!("{n} min"),
        (Cell::Number(n), _) => n.to_string(),
    }
}

/// The middle value; for an even count, halfway between the two middle ones.
pub fn median(mut v: Vec<i64>) -> Option<i64> {
    v.sort_unstable();
    let m = v.len() / 2;
    match v.len() {
        0 => None,
        n if n % 2 == 1 => Some(v[m]),
        _ => Some((v[m - 1] + v[m]) / 2),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totals_and_csv() {
        let t = Table::new(
            &[("Service", Kind::Text), ("Count", Kind::Number), ("Rate", Kind::Percent), ("Amount", Kind::Money)],
            vec![
                vec!["Consultation, new".to_string().into(), 2.into(), 0.into(), 60_050.into()],
                vec!["=HYPERLINK(\"x\")".to_string().into(), 1.into(), None::<i64>.into(), (-505).into()],
            ],
            "",
        )
        .with_totals();
        assert_eq!(t.totals, vec![Cell::Text("Total".into()), 3.into(), Cell::Text(String::new()), 59_545.into()]);
        assert_eq!(t.csv(), "Service,Count,Rate,Amount\r\n\"Consultation, new\",2,0,600.50\r\n\"'=HYPERLINK(\"\"x\"\")\",1,,-5.05\r\nTotal,3,,595.45\r\n");
    }

    #[test]
    fn medians() {
        assert_eq!(median(vec![]), None);
        assert_eq!(median(vec![9, 1, 5]), Some(5));
        assert_eq!(median(vec![10, 20]), Some(15));
    }
}

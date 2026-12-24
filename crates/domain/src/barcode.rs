//! Code 128 for sample labels and scan slips: what lab scanners read. Runs of digits use subset C (two digits in one
//! symbol), so a number like PMN2612230001 stays wide enough on a 50 mm label.

/// Bar and space widths for symbol values 0 to 106 (106 is stop, with its last bar).
const PATTERNS: [&str; 107] = [
    "212222", "222122", "222221", "121223", "121322", "131222", "122213", "122312", "132212", "221213", "221312", "231212", "112232", "122132", "122231",
    "113222", "123122", "123221", "223211", "221132", "221231", "213212", "223112", "312131", "311222", "321122", "321221", "312212", "322112", "322211",
    "212123", "212321", "232121", "111323", "131123", "131321", "112313", "132113", "132311", "211313", "231113", "231311", "112133", "112331", "132131",
    "113123", "113321", "133121", "313121", "211331", "231131", "213113", "213311", "213131", "311123", "311321", "331121", "312113", "312311", "332111",
    "314111", "221411", "431111", "111224", "111422", "121124", "121421", "141122", "141221", "112214", "112412", "122114", "122411", "142112", "142211",
    "241211", "221114", "413111", "241112", "134111", "111242", "121142", "121241", "114212", "124112", "124211", "411212", "421112", "421211", "212141",
    "214121", "412121", "111143", "111341", "131141", "114113", "114311", "411113", "411311", "113141", "114131", "311141", "411131", "211412", "211214",
    "211232", "2331112",
];
const TO_C: usize = 99;
const TO_B: usize = 100;
const START_B: usize = 104;
const START_C: usize = 105;
const STOP: usize = 106;
/// Empty modules a scanner needs on each side.
const QUIET: u32 = 10;

/// Symbol values, with start, checksum and stop. None when the text cannot be a barcode.
fn symbols(text: &str) -> Option<Vec<usize>> {
    let b = text.as_bytes();
    if b.is_empty() || !b.iter().all(|c| (32..127).contains(c)) {
        return None;
    }
    let mut out = vec![];
    let mut in_c = false;
    let mut i = 0;
    while i < b.len() {
        let run = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
        // Changing subsets costs a symbol, so only for runs that win it back. An odd run gives its first digit to B.
        if !in_c && run >= 4 && run % 2 == 0 {
            out.push(if out.is_empty() { START_C } else { TO_C });
            in_c = true;
        }
        if in_c && run >= 2 {
            out.push(usize::from(b[i] - b'0') * 10 + usize::from(b[i + 1] - b'0'));
            i += 2;
            continue;
        }
        if in_c || out.is_empty() {
            out.push(if out.is_empty() { START_B } else { TO_B });
            in_c = false;
        }
        out.push(usize::from(b[i]) - 32);
        i += 1;
    }
    let sum = out[0] + out.iter().enumerate().skip(1).map(|(n, v)| n * v).sum::<usize>();
    out.extend([sum % 103, STOP]);
    Some(out)
}

/// The bars as (x, width) in modules, and the whole width with the quiet zones.
pub fn bars(text: &str) -> Option<(Vec<(u32, u32)>, u32)> {
    let mut x = QUIET;
    let mut out = vec![];
    for s in symbols(text)? {
        for (i, w) in PATTERNS[s].bytes().enumerate() {
            let w = u32::from(w - b'0');
            if i % 2 == 0 {
                out.push((x, w));
            }
            x += w;
        }
    }
    Some((out, x + QUIET))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads the symbols back, as a scanner does.
    fn read(text: &str) -> String {
        let s = symbols(text).unwrap();
        let mut c = s[0] == START_C;
        let mut out = String::new();
        for v in &s[1..s.len() - 2] {
            match (*v, c) {
                (TO_C, false) => c = true,
                (TO_B, true) => c = false,
                (v, true) => out.push_str(&format!("{v:02}")),
                (v, false) => out.push((v as u8 + 32) as char),
            }
        }
        out
    }

    #[test]
    fn numbers_read_back() {
        for t in ["PMN2612230001", "PMNR261223001", "A", "12", "1234", "12345", "7", "AB12CD3456X", "MAIN/LAB/261224/001"] {
            assert_eq!(read(t), t);
        }
        assert!(symbols("").is_none() && symbols("ക").is_none());
        // A known one: "Wikipedia" in subset B has checksum 88.
        assert_eq!(symbols("Wikipedia").unwrap()[10], 88);
    }

    #[test]
    fn a_label_number_fits() {
        // 13 characters: 46 mm of label at 0.25 mm a module holds 184.
        let (b, wide) = bars("PMN2612230001").unwrap();
        assert!(wide <= 184, "{wide}");
        assert_eq!(b[0].0, QUIET);
        let end = b.last().unwrap();
        assert_eq!(end.0 + end.1 + QUIET, wide);
        assert!(PATTERNS.iter().enumerate().all(|(i, p)| p.bytes().map(|c| u32::from(c - b'0')).sum::<u32>() == if i == STOP { 13 } else { 11 }));
    }
}

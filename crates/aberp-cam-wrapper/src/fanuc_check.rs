//! ADR-0129 D13 — the Fanuc program checker, in Rust.
//!
//! A line-for-line port of `python/aberp-cam/aberp_cam/fanuc_check.py`, so
//! the release ceremony can re-check the STORED bytes without Python or
//! FreeCAD. The two must agree: the tests below use the same programs and
//! pin the same messages as `test_fanuc_check.py`. Change both together.
//!
//! It reads the program as text and knows nothing about FreeCAD. Each rule
//! returns a short, stable message; an empty list means the program passes.

use std::collections::BTreeSet;

const CANNED_CYCLES: [&str; 12] = [
    "G73", "G74", "G76", "G81", "G82", "G83", "G84", "G85", "G86", "G87", "G88", "G89",
];

/// Remove `( … )` comments, the same as the Python `\([^)]*\)` regex: an
/// unclosed `(` is left in place.
fn strip_comments(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find('(') {
        match rest[open..].find(')') {
            Some(close) => {
                out.push_str(&rest[..open]);
                rest = &rest[open + close + 1..];
            }
            None => break,
        }
    }
    out.push_str(rest);
    out
}

/// Address words: a letter followed by `-?\d+(\.\d*)?`, found anywhere in
/// the upper-cased, comment-free line (Python `re.findall` semantics).
fn words(line: &str) -> Vec<(char, String)> {
    let text = strip_comments(line).to_ascii_uppercase();
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_uppercase() {
            let mut j = i + 1;
            if j < b.len() && b[j] == b'-' {
                j += 1;
            }
            let digits_start = j;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j > digits_start {
                if j < b.len() && b[j] == b'.' {
                    j += 1;
                    while j < b.len() && b[j].is_ascii_digit() {
                        j += 1;
                    }
                }
                out.push((b[i] as char, text[i + 1..j].to_string()));
                i = j;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn num(v: &str) -> f64 {
    // `words` only yields `-?\d+(\.\d*)?`, which always parses.
    v.parse::<f64>().unwrap_or(f64::NAN)
}

/// Integer value of a word, truncated toward zero like Python `int(float(v))`.
fn int(v: &str) -> i64 {
    num(v).trunc() as i64
}

/// Normalise G0 / G00 / G0.0 alike; keep a real decimal like G54.1.
fn gcodes(ws: &[(char, String)]) -> BTreeSet<String> {
    ws.iter()
        .filter(|(l, _)| *l == 'G')
        .map(|(_, v)| {
            let n = num(v);
            if n == n.trunc() {
                format!("G{}", n as i64)
            } else {
                format!("G{v}")
            }
        })
        .collect()
}

/// `^O0*{n}(\s|\(|$)`.
fn is_program_number_line(line: &str, n: u32) -> bool {
    let Some(rest) = line.strip_prefix('O') else {
        return false;
    };
    let rest = rest.trim_start_matches('0');
    let Some(after) = rest.strip_prefix(&n.to_string()) else {
        return false;
    };
    match after.chars().next() {
        None => true,
        Some(c) => c.is_whitespace() || c == '(',
    }
}

/// Every rule the program breaks; empty means it passes.
pub fn check_program(text: &str, program_number: u32) -> Vec<String> {
    let mut v = Vec::new();
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return vec!["program is empty".to_string()];
    }
    if lines[0] != "%" {
        v.push("first line is not the % tape mark".to_string());
    }
    if lines[lines.len() - 1] != "%" {
        v.push("last line is not the % tape mark".to_string());
    }
    if lines.len() < 2 || !is_program_number_line(lines[1], program_number) {
        v.push(format!(
            "second line is not the program number O{program_number}"
        ));
    }

    let code: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|l| *l != "%" && !words(l).is_empty())
        .collect();
    let ends_m30 = code
        .last()
        .is_some_and(|l| words(l).iter().any(|(c, x)| *c == 'M' && int(x) == 30));
    if !ends_m30 {
        v.push("program does not end with M30 before the closing %".to_string());
    }

    let mut tools_loaded: Vec<i64> = Vec::new();
    let mut offsets: BTreeSet<i64> = BTreeSet::new();
    let mut in_cycle = false;
    for ln in code {
        let ws = words(ln);
        let letters: BTreeSet<char> = ws.iter().map(|(c, _)| *c).collect();
        let gs = gcodes(&ws);
        let ms: BTreeSet<i64> = ws
            .iter()
            .filter(|(c, _)| *c == 'M')
            .map(|(_, x)| int(x))
            .collect();
        let of = |letter: char| -> Vec<i64> {
            ws.iter()
                .filter(|(c, _)| *c == letter)
                .map(|(_, x)| int(x))
                .collect()
        };

        if ms.contains(&6) {
            let tools = of('T');
            if tools.is_empty() {
                v.push(format!("tool change without a T word: {ln}"));
            }
            tools_loaded.extend(tools);
        }
        if gs.contains("G43") {
            if !letters.contains(&'Z') {
                v.push(format!(
                    "G43 without a Z word moves the axis by the offset: {ln}"
                ));
            }
            let h = of('H');
            if h.is_empty() {
                v.push(format!("G43 without an H word: {ln}"));
            }
            offsets.extend(h);
        }
        if ["G1", "G2", "G3"].iter().any(|g| gs.contains(*g)) {
            if let Some(&t) = tools_loaded.last() {
                if !offsets.contains(&t) {
                    v.push(format!("cutting move before G43 H{t} for tool T{t}: {ln}"));
                }
            }
        }
        let cycle: Vec<&str> = CANNED_CYCLES
            .iter()
            .copied()
            .filter(|c| gs.contains(*c))
            .collect();
        if let Some(first) = cycle.first() {
            for needed in ['Z', 'R', 'F'] {
                if !letters.contains(&needed) {
                    v.push(format!("{first} block without {needed}: {ln}"));
                }
            }
            if let Some(&t) = tools_loaded.last() {
                if !offsets.contains(&t) {
                    v.push(format!("cycle runs before G43 H{t} for tool T{t}: {ln}"));
                }
            }
            in_cycle = true;
        } else if gs.contains("G80") {
            in_cycle = false;
        } else if in_cycle
            && (["G0", "G1", "G2", "G3"].iter().any(|g| gs.contains(*g))
                || ms.contains(&6)
                || ms.contains(&30))
        {
            v.push(format!(
                "motion or tool change while a canned cycle is still modal (no G80): {ln}"
            ));
            in_cycle = false;
        }
    }
    if in_cycle {
        v.push("canned cycle still modal at program end (no G80)".to_string());
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    // Same programs as python/aberp-cam/aberp_cam/tests/test_fanuc_check.py.
    const GOOD: &str = "%
O1001 (JOB)
G17 G54 G40 G49 G80 G90 G94
G21
G54
M05
G28 G91 Z0
G90
(TC_T5)
M6 T5
M3 S2000
G0 G43 Z22.000 H5
G0 X20.000 Y20.000
G0 Z14.000
G98
G81 X20.000 Y20.000 Z-3.403 F120.000 R14.000
G81 X20.000 Y40.000 Z-3.403 F120.000 R14.000
G80
G0 Z22.000
M05
G17 G54 G90 G80 G40
M30
%
";

    const DEGRADED: &str = "(Begin preamble)
G90
G21
M5
M6 T1
G43 H1
M3 S2000
G0 Z18.000
G98
G81 X20.000 Y20.000 Z0.000 R16.000 F120.000
G80
G0 Z18.000
(Begin postamble)
";

    #[test]
    fn good_program_passes() {
        assert_eq!(check_program(GOOD, 1001), Vec::<String>::new());
    }

    #[test]
    fn program_without_machine_definition_is_caught() {
        let v = check_program(DEGRADED, 1001);
        for m in [
            "first line is not the % tape mark",
            "last line is not the % tape mark",
            "second line is not the program number O1001",
            "program does not end with M30 before the closing %",
        ] {
            assert!(v.iter().any(|x| x == m), "missing {m:?} in {v:?}");
        }
        assert!(v.iter().any(|m| m.starts_with("G43 without a Z word")));
    }

    #[test]
    fn wrong_program_number() {
        assert!(check_program(GOOD, 2002)
            .contains(&"second line is not the program number O2002".to_string()));
    }

    #[test]
    fn program_number_needs_a_boundary() {
        // O10010 is not O1001.
        let text = GOOD.replace("O1001 (JOB)", "O10010");
        assert!(check_program(&text, 1001)
            .contains(&"second line is not the program number O1001".to_string()));
        let padded = GOOD.replace("O1001 (JOB)", "O01001");
        assert!(check_program(&padded, 1001).is_empty());
    }

    #[test]
    fn cycle_missing_r_plane() {
        let text = GOOD.replace(
            "G81 X20.000 Y40.000 Z-3.403 F120.000 R14.000",
            "G81 X20.000 Y40.000 Z-3.403 F120.000",
        );
        assert!(check_program(&text, 1001)
            .iter()
            .any(|m| m.starts_with("G81 block without R")));
    }

    #[test]
    fn missing_g80_before_rapid() {
        let text = GOOD.replace("G80\n", "");
        assert!(check_program(&text, 1001)
            .iter()
            .any(|m| m.contains("no G80")));
    }

    #[test]
    fn cycle_before_length_offset() {
        let text = GOOD.replace("G0 G43 Z22.000 H5", "G0 Z22.000");
        assert!(check_program(&text, 1001)
            .iter()
            .any(|m| m.starts_with("cycle runs before G43 H5")));
    }

    #[test]
    fn empty_program() {
        assert_eq!(check_program("", 1), vec!["program is empty".to_string()]);
    }

    #[test]
    fn comments_do_not_count_as_words() {
        // A comment mentioning M30 must not satisfy the end rule.
        let text = GOOD.replace("M30\n", "(M30)\n");
        assert!(check_program(&text, 1001)
            .contains(&"program does not end with M30 before the closing %".to_string()));
    }

    #[test]
    fn cutting_before_the_length_offset_is_caught() {
        let bad = "%\nO7\nM6 T3\nG1 X1.0 F10\nM30\n%";
        assert!(check_program(bad, 7)
            .contains(&"cutting move before G43 H3 for tool T3: G1 X1.0 F10".to_string()));
    }
}

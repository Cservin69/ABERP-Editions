//! ADR-0129 D22 — a cycle-time ESTIMATE read off a posted Fanuc program.
//!
//! Kinematics are idealised on purpose: straight-line distances, no
//! acceleration, rapids at one rate. That makes it an estimate for showing an
//! operator and comparing programs, never an actual. It is not written into
//! quote calibration (which learns from recorded actual times only).
//!
//! Handles what the runner posts: G0/G1, G2/G3 arcs with I/J centres, G90/G91,
//! G28 (position becomes unknown), G4 dwell, M6 tool changes, and the drilling
//! cycles G73/G81/G82/G83 with G98/G99 return and G80 cancel. A move from an
//! unknown position is costed only on the axes that were known: the program's
//! first approach after a reference return is not counted.

use serde::{Deserialize, Serialize};

/// Machine constants the estimate needs (ADR-0129 D22).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EstimateParams {
    pub rapid_mm_min: f64,
    pub tool_change_s: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct CycleTimeEstimate {
    pub total_s: f64,
    pub rapid_s: f64,
    pub feed_s: f64,
    pub dwell_s: f64,
    pub tool_change_s: f64,
    pub tool_changes: u32,
    /// Feed moves with no feed rate in force; costed at zero and reported so
    /// the estimate never hides a gap.
    pub feed_moves_without_f: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum Cycle {
    None,
    Drill { peck: bool, dwell: bool },
}

struct State {
    pos: [Option<f64>; 3],
    absolute: bool,
    motion: u8, // 0 rapid, 1 feed, 2 clockwise arc, 3 counter-clockwise
    feed: Option<f64>,
    cycle: Cycle,
    cycle_initial_z: Option<f64>,
    return_to_initial: bool,
    r: Option<f64>,
    z_depth: Option<f64>,
    q: Option<f64>,
    p_ms: f64,
}

fn words(line: &str) -> Vec<(char, f64)> {
    // Same word grammar as the checker: comments stripped, letter + number.
    let mut text = String::new();
    let mut depth = 0;
    for c in line.chars() {
        match c {
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            _ if depth == 0 => text.push(c.to_ascii_uppercase()),
            _ => {}
        }
    }
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_uppercase() {
            let mut j = i + 1;
            if j < b.len() && (b[j] == b'-' || b[j] == b'+') {
                j += 1;
            }
            let s = j;
            while j < b.len() && (b[j].is_ascii_digit() || b[j] == b'.') {
                j += 1;
            }
            if j > s {
                if let Ok(v) = text[i + 1..j].parse::<f64>() {
                    out.push((b[i] as char, v));
                }
                i = j;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn dist(a: [Option<f64>; 3], b: [Option<f64>; 3]) -> f64 {
    let mut sum = 0.0;
    for k in 0..3 {
        if let (Some(x), Some(y)) = (a[k], b[k]) {
            sum += (x - y) * (x - y);
        }
    }
    sum.sqrt()
}

/// Length of an XY arc about (start + I,J), with any Z change added. A
/// block that ends where it began is a full circle.
fn arc(a: [Option<f64>; 3], b: [Option<f64>; 3], i: f64, j: f64, clockwise: bool) -> f64 {
    let (Some(x0), Some(y0), Some(x1), Some(y1)) = (a[0], a[1], b[0], b[1]) else {
        return dist(a, b);
    };
    let (cx, cy) = (x0 + i, y0 + j);
    let start = (y0 - cy).atan2(x0 - cx);
    let end = (y1 - cy).atan2(x1 - cx);
    let turn = if clockwise { start - end } else { end - start };
    let mut sweep = turn.rem_euclid(std::f64::consts::TAU);
    if (x1 - x0).hypot(y1 - y0) < 1e-6 {
        sweep = std::f64::consts::TAU;
    }
    let dz = match (a[2], b[2]) {
        (Some(p), Some(q)) => q - p,
        _ => 0.0,
    };
    (i.hypot(j) * sweep).hypot(dz)
}

/// Estimate the run time of `program`.
pub fn estimate(program: &str, p: EstimateParams) -> CycleTimeEstimate {
    let mut e = CycleTimeEstimate::default();
    let mut s = State {
        pos: [None; 3],
        absolute: true,
        motion: 0,
        feed: None,
        cycle: Cycle::None,
        cycle_initial_z: None,
        return_to_initial: true,
        r: None,
        z_depth: None,
        q: None,
        p_ms: 0.0,
    };
    let rapid = |mm: f64, e: &mut CycleTimeEstimate| {
        if p.rapid_mm_min > 0.0 {
            e.rapid_s += mm / p.rapid_mm_min * 60.0;
        }
    };

    for line in program.lines() {
        let ws = words(line);
        if ws.is_empty() {
            continue;
        }
        let g: Vec<f64> = ws
            .iter()
            .filter(|(c, _)| *c == 'G')
            .map(|(_, v)| *v)
            .collect();
        let has_g = |n: f64| g.iter().any(|x| (*x - n).abs() < 1e-9);
        let val = |c: char| ws.iter().find(|(l, _)| *l == c).map(|(_, v)| *v);

        if let Some(f) = val('F') {
            s.feed = Some(f);
        }
        if has_g(90.0) {
            s.absolute = true;
        }
        if has_g(91.0) {
            s.absolute = false;
        }
        if has_g(98.0) {
            s.return_to_initial = true;
        }
        if has_g(99.0) {
            s.return_to_initial = false;
        }
        if ws.iter().any(|(c, v)| *c == 'M' && (*v - 6.0).abs() < 1e-9) {
            e.tool_changes += 1;
            e.tool_change_s += p.tool_change_s;
        }
        if has_g(4.0) {
            // Fanuc G4: P in milliseconds, or X in seconds.
            e.dwell_s += val('P').map(|ms| ms / 1000.0).or(val('X')).unwrap_or(0.0);
            continue;
        }
        if has_g(28.0) {
            // Reference return: the axes named go somewhere we do not model.
            for (k, c) in ['X', 'Y', 'Z'].iter().enumerate() {
                if val(*c).is_some() {
                    s.pos[k] = None;
                }
            }
            continue;
        }
        if has_g(80.0) {
            s.cycle = Cycle::None;
        }
        let cycle_code = [73.0, 81.0, 82.0, 83.0].into_iter().find(|c| has_g(*c));
        if let Some(c) = cycle_code {
            if s.cycle == Cycle::None {
                s.cycle_initial_z = s.pos[2];
            }
            s.cycle = Cycle::Drill {
                peck: c == 73.0 || c == 83.0,
                dwell: c == 82.0,
            };
        }
        for (code, m) in [(0.0, 0u8), (1.0, 1), (2.0, 2), (3.0, 3)] {
            if has_g(code) {
                s.motion = m;
                s.cycle = Cycle::None;
            }
        }
        if let Some(v) = val('R') {
            s.r = Some(v);
        }
        if let Some(v) = val('Q') {
            s.q = Some(v);
        }
        if cycle_code.is_some() || matches!(s.cycle, Cycle::Drill { .. }) {
            if let Some(v) = val('P') {
                s.p_ms = v;
            }
        }

        let mut target = s.pos;
        let mut moved = false;
        for (k, c) in ['X', 'Y', 'Z'].iter().enumerate() {
            if let Some(v) = val(*c) {
                moved = true;
                target[k] = if s.absolute {
                    Some(v)
                } else {
                    s.pos[k].map(|cur| cur + v)
                };
            }
        }

        match s.cycle {
            Cycle::Drill { peck, dwell } => {
                if let Some(z) = val('Z') {
                    s.z_depth = Some(z);
                }
                if !(moved || cycle_code.is_some()) {
                    continue;
                }
                // 1. Rapid in XY to the hole.
                let xy_target = [target[0], target[1], s.pos[2]];
                rapid(dist(s.pos, xy_target), &mut e);
                s.pos = xy_target;
                let (Some(r), Some(depth)) = (s.r, s.z_depth) else {
                    continue;
                };
                // 2. Rapid down to R.
                if let Some(z) = s.pos[2] {
                    rapid((z - r).abs(), &mut e);
                }
                // 3. Feed to depth (pecks: retract to R and come back each time).
                let span = (r - depth).abs();
                match s.feed {
                    Some(f) if f > 0.0 => e.feed_s += span / f * 60.0,
                    _ => e.feed_moves_without_f += 1,
                }
                if peck {
                    if let Some(q) = s.q.filter(|q| *q > 0.0) {
                        let n = (span / q).ceil() as u32;
                        for i in 1..n {
                            let reached = q * f64::from(i);
                            rapid(2.0 * reached, &mut e);
                        }
                    }
                }
                if dwell {
                    e.dwell_s += s.p_ms / 1000.0;
                }
                // 4. Return.
                let back = if s.return_to_initial {
                    s.cycle_initial_z.unwrap_or(r)
                } else {
                    r
                };
                rapid((back - depth).abs(), &mut e);
                s.pos[2] = Some(back);
            }
            Cycle::None => {
                if !moved {
                    continue;
                }
                let d = match (s.motion, val('I'), val('J')) {
                    (m @ 2..=3, i, j) if i.is_some() || j.is_some() => {
                        arc(s.pos, target, i.unwrap_or(0.0), j.unwrap_or(0.0), m == 2)
                    }
                    _ => dist(s.pos, target),
                };
                if s.motion == 0 {
                    rapid(d, &mut e);
                } else {
                    match s.feed {
                        Some(f) if f > 0.0 => e.feed_s += d / f * 60.0,
                        _ => e.feed_moves_without_f += 1,
                    }
                }
                s.pos = target;
            }
        }
    }
    e.total_s = e.rapid_s + e.feed_s + e.dwell_s + e.tool_change_s;
    e
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: EstimateParams = EstimateParams {
        rapid_mm_min: 24_000.0,
        tool_change_s: 8.0,
    };

    // The fanuc_check GOOD program.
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

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn two_hole_g81_program_by_hand() {
        let e = estimate(GOOD, P);
        // Feed: 2 × 17.403 mm at 120 mm/min.
        assert!(close(e.feed_s, 2.0 * 17.403 / 120.0 * 60.0), "{e:?}");
        // Rapids: Z22→14 (8), retract 17.403, XY 20, retract 17.403, Z14→22 (8).
        let rapid_mm = 8.0 + 17.403 + 20.0 + 17.403 + 8.0;
        assert!(close(e.rapid_s, rapid_mm / 24_000.0 * 60.0), "{e:?}");
        assert_eq!(e.tool_changes, 1);
        assert!(close(e.tool_change_s, 8.0));
        assert!(close(e.total_s, e.rapid_s + e.feed_s + 8.0));
        assert_eq!(e.feed_moves_without_f, 0);
    }

    #[test]
    fn g99_returns_to_r_and_g83_pecks_cost_retracts() {
        let prog = "G90\nG0 X0 Y0 Z20\nG99\nG83 X0 Y0 Z-10 R2 Q4 F100\nG80\n";
        let e = estimate(prog, P);
        // Feed 12 mm at 100 → 7.2 s.
        assert!(close(e.feed_s, 12.0 / 100.0 * 60.0), "{e:?}");
        // Rapids: 20→2 (18); pecks at 4 and 8 (n = 3): 2×4 + 2×8 = 24;
        // return to R (G99): 12.
        assert!(
            close(e.rapid_s, (18.0 + 24.0 + 12.0) / 24_000.0 * 60.0),
            "{e:?}"
        );
    }

    #[test]
    fn arcs_cost_their_length() {
        use std::f64::consts::PI;
        // A quarter turn each way, then a full circle, all radius 10.
        for (nc, turns) in [
            ("G2 X10 Y10 I10 J0 F600", 0.25),
            ("G3 X10 Y-10 I10 J0 F600", 0.25),
            ("G2 X0 Y0 I10 J0 F600", 1.0),
        ] {
            let e = estimate(&format!("G90\nG0 X0 Y0 Z0\n{nc}\n"), P);
            let mm = turns * 2.0 * PI * 10.0;
            assert!(close(e.feed_s, mm / 600.0 * 60.0), "{nc}: {e:?}");
        }
    }

    #[test]
    fn dwell_and_g82() {
        let prog = "G90\nG0 X0 Y0 Z10\nG4 P1500\nG98\nG82 X0 Y0 Z-1 R1 P500 F60\nG80\n";
        let e = estimate(prog, P);
        assert!(close(e.dwell_s, 1.5 + 0.5), "{e:?}");
    }

    #[test]
    fn feed_without_f_is_reported_not_hidden() {
        let e = estimate("G90\nG0 X0 Y0 Z0\nG1 X10\n", P);
        assert_eq!(e.feed_moves_without_f, 1);
        assert!(close(e.feed_s, 0.0));
    }

    #[test]
    fn moves_from_unknown_position_cost_only_known_axes() {
        // After G28 Z is unknown: the first Z move is free, XY still counts.
        let e = estimate("G90\nG0 X0 Y0 Z5\nG28 G91 Z0\nG90\nG0 X30 Y40 Z5\n", P);
        assert!(close(e.rapid_s, 50.0 / 24_000.0 * 60.0), "{e:?}");
    }
}

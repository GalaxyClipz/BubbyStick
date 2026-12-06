//! Drift math: fix a stick, scan samples, rate how bad.
//! Same math as driver/src/driver.cpp `Correct`. Keep both in sync.

use serde::{Deserialize, Serialize};

/// How stick output is shaped. Rescue modes are for sticks too worn for Normal.
/// Numbers match driver config (`mode` field). Keep in sync.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Mode {
    /// recenter + round deadzone, full stick
    #[default]
    Normal,
    /// only push up counts (walk forward)
    Forward,
    /// only left/right counts (turning)
    TurnOnly,
    /// block slice of directions drift points at
    BlockDrift,
    /// hard push = full speed, rest ignored
    PushToGo,
}

impl Mode {
    pub fn code(self) -> u8 {
        self as u8
    }
    pub fn label(self) -> &'static str {
        match self {
            Mode::Normal => "Normal",
            Mode::Forward => "Forward only",
            Mode::TurnOnly => "Turn only",
            Mode::BlockDrift => "Block drift side",
            Mode::PushToGo => "Push to go",
        }
    }
    pub fn blurb(self) -> &'static str {
        match self {
            Mode::Normal => "Whole stick works, with a round deadzone.",
            Mode::Forward => "Only pushing up works. Walk with this stick, turn and back up with the other one.",
            Mode::TurnOnly => "Only left and right work. Good for snap or smooth turning.",
            Mode::BlockDrift => "Blocks the directions your stick drifts toward. Every other direction works.",
            Mode::PushToGo => "Small moves are ignored. A hard push goes full speed in that direction.",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct StickFix {
    pub cx: f32,
    pub cy: f32,
    pub deadzone: f32,
    pub outer: f32,
    #[serde(default)]
    pub mode: Mode,
    /// BlockDrift: drift direction (radians, 0 = right, +pi/2 = up)
    #[serde(default)]
    pub angle: f32,
    /// BlockDrift: half width of blocked slice (radians)
    #[serde(default)]
    pub width: f32,
}

impl Default for StickFix {
    fn default() -> Self {
        Self { cx: 0.0, cy: 0.0, deadzone: 0.0, outer: 1.0, mode: Mode::Normal, angle: 0.0, width: 0.0 }
    }
}

/// signed smallest angle a-b in -pi..pi
pub fn ang_diff(a: f32, b: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    let d = (a - b).rem_euclid(TAU);
    if d > PI { d - TAU } else { d }
}

impl StickFix {
    /// Clamp to safe values. Same limits as driver.
    pub fn sane(mut self) -> Self {
        self.cx = self.cx.clamp(-0.9, 0.9);
        self.cy = self.cy.clamp(-0.9, 0.9);
        self.deadzone = self.deadzone.clamp(0.0, 0.9);
        self.outer = self.outer.clamp(self.deadzone + 0.05, 1.0);
        self.angle = if self.angle.is_finite() { ang_diff(self.angle, 0.0) } else { 0.0 };
        self.width = if self.width.is_finite() { self.width.clamp(0.0, 1.6) } else { 0.0 };
        self
    }

    /// Shape raw stick into fixed output. Mirrors driver `Correct`.
    pub fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        let (dx, dy) = (x - self.cx, y - self.cy);
        let span = (self.outer - self.deadzone).max(1e-3);
        let ramp = |v: f32| if v <= self.deadzone { 0.0 } else { ((v - self.deadzone) / span).min(1.0) };
        match self.mode {
            Mode::Forward => (0.0, ramp(dy)),
            Mode::TurnOnly => (dx.signum() * ramp(dx.abs()), 0.0),
            Mode::Normal | Mode::BlockDrift | Mode::PushToGo => {
                let r = (dx * dx + dy * dy).sqrt();
                if r <= self.deadzone || r < 1e-6 {
                    return (0.0, 0.0);
                }
                if self.mode == Mode::BlockDrift && ang_diff(dy.atan2(dx), self.angle).abs() < self.width {
                    return (0.0, 0.0);
                }
                let m = if self.mode == Mode::PushToGo { 1.0 } else { ramp(r) };
                (dx / r * m, dy / r * m)
            }
        }
    }
}

/// A rescue fix the scan found that blocks (almost) all drift.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RescueOption {
    pub fix: StickFix,
    /// rest drift blocked, 0..100
    pub blocked: f32,
    /// share of stick directions still usable, 0..100
    pub keeps: f32,
}

/// Which hand stick belongs to. Picks best rescue mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hand {
    Left,
    Right,
    Unknown,
}

impl Hand {
    pub fn from_name(name: &str) -> Self {
        let n = name.to_ascii_lowercase();
        if n.starts_with("left") {
            Hand::Left
        } else if n.starts_with("right") {
            Hand::Right
        } else {
            Hand::Unknown
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rating {
    NoDrift,
    Great,
    Good,
    Tradeoff,
    Unfixable,
}

impl Rating {
    pub fn label(self) -> &'static str {
        match self {
            Rating::NoDrift => "No drift",
            Rating::Great => "Fixed",
            Rating::Good => "Fixed",
            Rating::Tradeoff => "Fixed, small tradeoff",
            Rating::Unfixable => "Too worn to fix well",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScanResult {
    pub fix: StickFix,
    pub rating: Rating,
    /// How far off center stick rests, 0..1.
    pub drift: f32,
    /// Rest drift removed, 0..100.
    pub percent_fixed: f32,
    /// Stick could reach edge in every direction.
    pub full_range: bool,
    pub note: String,
    /// Rescue modes that work for this stick, best first. Empty if stick fine.
    #[serde(default)]
    pub rescue: Vec<RescueOption>,
}

/// Which part of scan tutorial a sample came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Rest,
    Spin,
    Release,
}

#[derive(Default, Clone)]
pub struct Samples {
    pub rest: Vec<(f32, f32)>,
    pub spin: Vec<(f32, f32)>,
    /// Points from end of each release (stick should be back home).
    pub release: Vec<(f32, f32)>,
}

impl Samples {
    pub fn push(&mut self, phase: Phase, p: (f32, f32)) {
        match phase {
            Phase::Rest => self.rest.push(p),
            Phase::Spin => self.spin.push(p),
            Phase::Release => self.release.push(p),
        }
    }
}

fn median(v: &mut [f32]) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    v[v.len() / 2]
}

fn pct(v: &mut [f32], q: f32) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    v[((v.len() - 1) as f32 * q).round() as usize]
}

/// Turn scan samples into a fix + rating.
pub fn analyze(s: &Samples, hand: Hand) -> ScanResult {
    let rest: Vec<(f32, f32)> = s.rest.iter().chain(s.release.iter()).copied().collect();
    if rest.len() < 10 {
        return ScanResult {
            fix: StickFix::default(),
            rating: Rating::NoDrift,
            drift: 0.0,
            percent_fixed: 0.0,
            full_range: false,
            note: "Not enough data. Scan again.".into(),
            rescue: vec![],
        };
    }
    let cx = median(&mut rest.iter().map(|p| p.0).collect::<Vec<_>>());
    let cy = median(&mut rest.iter().map(|p| p.1).collect::<Vec<_>>());
    // spread of rest points around center (98th pct drops rare spikes)
    let mut spread: Vec<f32> = rest.iter().map(|p| ((p.0 - cx).powi(2) + (p.1 - cy).powi(2)).sqrt()).collect();
    let noise = pct(&mut spread, 0.98);
    let mut raw_mag: Vec<f32> = rest.iter().map(|p| (p.0 * p.0 + p.1 * p.1).sqrt()).collect();
    let drift = pct(&mut raw_mag, 0.9);

    // reach per direction from spin (after recenter)
    const BINS: usize = 16;
    let mut reach = [0f32; BINS];
    for &(x, y) in &s.spin {
        let (dx, dy) = (x - cx, y - cy);
        let r = (dx * dx + dy * dy).sqrt();
        if r < 0.3 {
            continue;
        }
        let a = dy.atan2(dx) + std::f32::consts::PI;
        let b = ((a / std::f32::consts::TAU) * BINS as f32) as usize % BINS;
        reach[b] = reach[b].max(r);
    }
    let hit: Vec<f32> = reach.iter().copied().filter(|r| *r > 0.0).collect();
    let covered = hit.len();
    let min_reach = hit.iter().copied().fold(1.0f32, f32::min);
    let full_range = covered >= 12 && min_reach > 0.6;

    let deadzone = (noise * 1.15 + 0.03).min(0.9);
    let outer = if covered >= 12 { (min_reach * 0.97).clamp(deadzone + 0.1, 1.0) } else { 1.0 };

    // games commonly ignore tiny input; below this no real drift
    let no_drift = drift < 0.06 && noise < 0.06;
    let fix = if no_drift { StickFix::default() } else { StickFix { cx, cy, deadzone, outer, ..Default::default() }.sane() };

    // percent fixed: how much rest motion still leaks out after fix
    let percent_fixed = blocked_pct(&fix, &rest);

    let rating = if no_drift {
        Rating::NoDrift
    } else if deadzone > 0.35 || drift > 0.6 || (covered >= 12 && min_reach < 0.6) {
        Rating::Unfixable
    } else if deadzone <= 0.10 {
        Rating::Great
    } else if deadzone <= 0.20 {
        Rating::Good
    } else {
        Rating::Tradeoff
    };

    let mut note = match rating {
        Rating::NoDrift => "Stick looks healthy. No fix needed.".to_string(),
        Rating::Great => "Small drift. Fix should feel normal.".to_string(),
        Rating::Good => "Some drift. Fix works, tiny moves near center ignored.".to_string(),
        Rating::Tradeoff => format!(
            "Big drift. Fix works but first {:.0}% of stick push is ignored.",
            deadzone * 100.0
        ),
        Rating::Unfixable => "Stick too worn for software to fix well. Replace or repair it.".to_string(),
    };
    if covered < 12 {
        note.push_str(" (Spin was not full circle, edge not measured.)");
    }
    let rescue = if matches!(rating, Rating::Tradeoff | Rating::Unfixable) { rescue_options(&rest, &s.spin, hand) } else { vec![] };
    ScanResult { fix, rating, drift, percent_fixed, full_range, note, rescue }
}

/// How much rest drift a fix removes, 0..100.
fn blocked_pct(fix: &StickFix, rest: &[(f32, f32)]) -> f32 {
    let mag = |p: (f32, f32)| (p.0 * p.0 + p.1 * p.1).sqrt();
    let before: f32 = rest.iter().map(|p| mag(*p)).sum::<f32>() / rest.len().max(1) as f32;
    let after: f32 = rest.iter().map(|p| mag(fix.apply(p.0, p.1))).sum::<f32>() / rest.len().max(1) as f32;
    if before > 1e-4 { ((1.0 - after / before) * 100.0).clamp(0.0, 100.0) } else { 100.0 }
}

/// Try each rescue mode on raw scan data. Keep ones that block >= 97% of drift
/// and still leave real stick travel. Best for this hand first.
fn rescue_options(rest: &[(f32, f32)], spin: &[(f32, f32)], hand: Hand) -> Vec<RescueOption> {
    use std::f32::consts::{PI, TAU};
    let mut out: Vec<RescueOption> = vec![];
    let add = |fix: StickFix, keeps: f32, out: &mut Vec<RescueOption>| {
        let fix = fix.sane();
        let blocked = blocked_pct(&fix, rest);
        if blocked >= 97.0 {
            out.push(RescueOption { fix, blocked, keeps });
        }
    };
    let maxf = |it: &mut dyn Iterator<Item = f32>| it.fold(f32::MIN, f32::max);
    let mag = |p: &(f32, f32)| (p.0 * p.0 + p.1 * p.1).sqrt();
    // need room past deadzone so stick still does something
    const ROOM: f32 = 0.25;
    // drift that far along the kept axis = too close to walking by itself
    const MAX_AXIS_DZ: f32 = 0.45;

    // block drift side: drift must point one way
    let drifting: Vec<&(f32, f32)> = rest.iter().filter(|p| mag(p) > 0.15).collect();
    if drifting.len() * 4 >= rest.len() {
        let (sx, sy) = drifting.iter().fold((0.0, 0.0), |a, p| (a.0 + p.0 / mag(p), a.1 + p.1 / mag(p)));
        let angle = sy.atan2(sx);
        let mut devs: Vec<f32> = drifting.iter().map(|p| ang_diff(p.1.atan2(p.0), angle).abs()).collect();
        let width = (pct(&mut devs, 0.97) + 0.3).max(0.45);
        if width <= 1.3 {
            let mut inside: Vec<f32> = rest.iter().filter(|p| ang_diff(p.1.atan2(p.0), angle).abs() >= width).map(mag).collect();
            let dz = (pct(&mut inside, 0.99) + 0.05).max(0.1);
            let reach = maxf(&mut spin.iter().filter(|p| ang_diff(p.1.atan2(p.0), angle).abs() >= width).map(mag));
            if dz <= 0.35 && reach >= dz + ROOM {
                let fix = StickFix { deadzone: dz, outer: (reach * 0.95).min(1.0), mode: Mode::BlockDrift, angle, width, ..Default::default() };
                add(fix, (1.0 - width / PI) * 100.0, &mut out);
            }
        }
    }
    // forward only: deadzone = how far drift reaches up
    let up = maxf(&mut rest.iter().map(|p| p.1)).max(0.0);
    let dz = (up + 0.08).max(0.12);
    let reach = maxf(&mut spin.iter().map(|p| p.1));
    if dz <= MAX_AXIS_DZ && reach >= dz + ROOM {
        add(StickFix { deadzone: dz, outer: (reach * 0.95).min(1.0), mode: Mode::Forward, ..Default::default() }, 25.0, &mut out);
    }
    // turn only: deadzone = how far drift reaches sideways
    let side = maxf(&mut rest.iter().map(|p| p.0.abs()));
    let dz = (side + 0.08).max(0.12);
    let (rr, rl) = (maxf(&mut spin.iter().map(|p| p.0)), maxf(&mut spin.iter().map(|p| -p.0)));
    if dz <= MAX_AXIS_DZ && rr.min(rl) >= dz + ROOM {
        add(StickFix { deadzone: dz, outer: (rr.min(rl) * 0.95).min(1.0), mode: Mode::TurnOnly, ..Default::default() }, 50.0, &mut out);
    }
    // push to go: only hard push counts
    let mut mags: Vec<f32> = rest.iter().map(mag).collect();
    let dz = (pct(&mut mags, 0.995) + 0.08).max(0.3);
    let covered = {
        let mut bins = [false; 16];
        for p in spin.iter().filter(|p| mag(p) > dz + 0.05) {
            bins[(((p.1.atan2(p.0) + PI) / TAU * 16.0) as usize) % 16] = true;
        }
        bins.iter().filter(|b| **b).count()
    };
    if dz <= 0.8 && covered >= 12 {
        add(StickFix { deadzone: dz, outer: 1.0, mode: Mode::PushToGo, ..Default::default() }, 100.0, &mut out);
    }

    let order: &[Mode] = match hand {
        Hand::Left => &[Mode::BlockDrift, Mode::Forward, Mode::PushToGo, Mode::TurnOnly],
        Hand::Right => &[Mode::BlockDrift, Mode::TurnOnly, Mode::PushToGo, Mode::Forward],
        Hand::Unknown => &[Mode::BlockDrift, Mode::PushToGo, Mode::Forward, Mode::TurnOnly],
    };
    out.sort_by_key(|o| order.iter().position(|m| *m == o.fix.mode).unwrap_or(9));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn circle(cx: f32, cy: f32, r: f32, n: usize) -> Vec<(f32, f32)> {
        (0..n)
            .map(|i| {
                let a = i as f32 / n as f32 * std::f32::consts::TAU * 3.0;
                (cx + r * a.cos(), cy + r * a.sin())
            })
            .collect()
    }

    fn jitter(cx: f32, cy: f32, amp: f32, n: usize) -> Vec<(f32, f32)> {
        // deterministic noise
        let mut s = 12345u32;
        (0..n)
            .map(|_| {
                s = s.wrapping_mul(1103515245).wrapping_add(12345);
                let a = (s >> 8) as f32 / (1 << 24) as f32 - 0.5;
                s = s.wrapping_mul(1103515245).wrapping_add(12345);
                let b = (s >> 8) as f32 / (1 << 24) as f32 - 0.5;
                (cx + a * amp, cy + b * amp)
            })
            .collect()
    }

    #[test]
    fn apply_inside_deadzone_is_zero() {
        let f = StickFix { cx: 0.1, cy: -0.05, deadzone: 0.1, outer: 0.95, ..Default::default() };
        assert_eq!(f.apply(0.12, -0.04), (0.0, 0.0));
    }

    #[test]
    fn apply_full_push_reaches_one() {
        let f = StickFix { cx: 0.1, cy: 0.0, deadzone: 0.1, outer: 0.9, ..Default::default() };
        let (x, y) = f.apply(1.0, 0.0);
        assert!((x - 1.0).abs() < 1e-5 && y.abs() < 1e-5);
    }

    #[test]
    fn apply_keeps_direction_and_is_continuous() {
        let f = StickFix { cx: 0.0, cy: 0.0, deadzone: 0.2, outer: 1.0, ..Default::default() };
        let (x, y) = f.apply(0.3, 0.3);
        assert!((x - y).abs() < 1e-6 && x > 0.0);
        let (a, _) = f.apply(0.2001, 0.0);
        assert!(a < 0.001);
    }

    #[test]
    fn default_fix_is_passthrough() {
        let f = StickFix::default();
        assert_eq!(f.apply(0.5, -0.25), (0.5, -0.25));
    }

    #[test]
    fn healthy_stick_no_drift() {
        let s = Samples { rest: jitter(0.0, 0.0, 0.02, 300), spin: circle(0.0, 0.0, 1.0, 400), release: jitter(0.0, 0.0, 0.02, 100) };
        let r = analyze(&s, Hand::Unknown);
        assert_eq!(r.rating, Rating::NoDrift);
        assert_eq!(r.fix, StickFix::default());
    }

    #[test]
    fn small_drift_great_and_fully_fixed() {
        let s = Samples { rest: jitter(0.12, -0.08, 0.03, 300), spin: circle(0.0, 0.0, 1.0, 400), release: jitter(0.12, -0.08, 0.03, 100) };
        let r = analyze(&s, Hand::Unknown);
        assert_eq!(r.rating, Rating::Great, "{r:?}");
        assert!(r.percent_fixed > 99.0, "{r:?}");
        assert!(r.full_range);
    }

    #[test]
    fn wandering_drift_tradeoff() {
        let mut rest = jitter(0.2, 0.1, 0.05, 200);
        rest.extend(jitter(0.05, 0.25, 0.05, 100));
        let s = Samples { rest, spin: circle(0.0, 0.0, 1.0, 400), release: jitter(0.3, 0.05, 0.05, 100) };
        let r = analyze(&s, Hand::Unknown);
        assert!(matches!(r.rating, Rating::Good | Rating::Tradeoff), "{r:?}");
        assert!(r.percent_fixed > 90.0, "{r:?}");
    }

    #[test]
    fn huge_drift_unfixable() {
        let mut rest = jitter(0.6, 0.0, 0.1, 200);
        rest.extend(jitter(0.0, 0.55, 0.1, 100));
        let s = Samples { rest, spin: circle(0.0, 0.0, 1.0, 400), release: jitter(-0.4, 0.2, 0.1, 100) };
        assert_eq!(analyze(&s, Hand::Unknown).rating, Rating::Unfixable);
    }

    #[test]
    fn short_reach_flagged() {
        let s = Samples { rest: jitter(0.1, 0.0, 0.03, 300), spin: circle(0.1, 0.0, 0.5, 400), release: jitter(0.1, 0.0, 0.03, 100) };
        let r = analyze(&s, Hand::Unknown);
        assert!(!r.full_range);
        assert_eq!(r.rating, Rating::Unfixable);
    }

    #[test]
    fn too_few_samples() {
        let r = analyze(&Samples::default(), Hand::Unknown);
        assert!(r.note.contains("Not enough"));
    }

    #[test]
    fn sane_clamps() {
        let f = StickFix { cx: 2.0, cy: -2.0, deadzone: 5.0, outer: 0.0, angle: f32::NAN, width: 9.0, ..Default::default() }.sane();
        assert!(f.cx <= 0.9 && f.cy >= -0.9 && f.deadzone <= 0.9 && f.outer <= 1.0);
        assert!(f.angle == 0.0 && f.width <= 1.6);
    }

    fn dz(mode: Mode, d: f32) -> StickFix {
        StickFix { deadzone: d, mode, ..Default::default() }
    }

    #[test]
    fn forward_only_math() {
        let f = dz(Mode::Forward, 0.2);
        assert_eq!(f.apply(0.0, -1.0), (0.0, 0.0), "back blocked");
        assert_eq!(f.apply(1.0, 0.1), (0.0, 0.0), "side blocked");
        assert_eq!(f.apply(0.7, 1.0), (0.0, 1.0), "forward full, x dropped");
        let (_, y) = f.apply(0.0, 0.6);
        assert!((y - 0.5).abs() < 1e-5);
    }

    #[test]
    fn turn_only_math() {
        let f = dz(Mode::TurnOnly, 0.2);
        assert_eq!(f.apply(0.1, 0.9), (0.0, 0.0));
        assert_eq!(f.apply(-1.0, 0.5), (-1.0, 0.0));
        assert_eq!(f.apply(1.0, -0.5), (1.0, 0.0));
    }

    #[test]
    fn block_drift_math() {
        // drift points down (-pi/2), block +-45 deg
        let f = StickFix { deadzone: 0.1, mode: Mode::BlockDrift, angle: -std::f32::consts::FRAC_PI_2, width: 0.785, ..Default::default() };
        assert_eq!(f.apply(0.0, -0.9), (0.0, 0.0), "drift side blocked");
        assert_eq!(f.apply(0.3, -0.9), (0.0, 0.0), "near drift side blocked");
        let (_, y) = f.apply(0.0, 1.0);
        assert!((y - 1.0).abs() < 1e-5, "forward works");
        let (x, _) = f.apply(-1.0, 0.0);
        assert!((x + 1.0).abs() < 1e-5, "strafe works");
    }

    #[test]
    fn push_to_go_math() {
        let f = dz(Mode::PushToGo, 0.5);
        assert_eq!(f.apply(0.3, 0.3), (0.0, 0.0));
        let (x, y) = f.apply(0.6, 0.0);
        assert!((x - 1.0).abs() < 1e-5 && y == 0.0, "hard push = full speed");
    }

    #[test]
    fn ang_diff_wraps() {
        assert!((ang_diff(3.0, -3.0) + (std::f32::consts::TAU - 6.0)).abs() < 1e-5);
        assert!(ang_diff(0.5, 0.2) > 0.0);
    }

    /// Like real broken Rift S left stick: rests at full back.
    #[test]
    fn stuck_back_left_gets_rescue() {
        let s = Samples { rest: jitter(0.0, -0.95, 0.08, 300), spin: circle(0.0, 0.0, 1.0, 400), release: jitter(0.02, -0.9, 0.1, 100) };
        let r = analyze(&s, Hand::Left);
        assert_eq!(r.rating, Rating::Unfixable);
        assert!(!r.rescue.is_empty(), "{r:?}");
        let best = r.rescue[0];
        assert_eq!(best.fix.mode, Mode::BlockDrift, "{:?}", r.rescue);
        assert!(best.blocked >= 99.0);
        assert!(r.rescue.iter().any(|o| o.fix.mode == Mode::Forward));
        // rest points give nothing, forward push still walks
        for p in s.rest.iter().chain(&s.release) {
            assert_eq!(best.fix.apply(p.0, p.1), (0.0, 0.0));
        }
        let (_, y) = best.fix.apply(0.0, 1.0);
        assert!(y > 0.95);
    }

    /// Drift half up on right stick: turn only offered, forward not.
    #[test]
    fn up_drift_right_turn_only() {
        let s = Samples { rest: jitter(0.0, 0.5, 0.06, 300), spin: circle(0.0, 0.0, 1.0, 400), release: jitter(0.0, 0.45, 0.06, 100) };
        let r = analyze(&s, Hand::Right);
        assert!(matches!(r.rating, Rating::Tradeoff | Rating::Unfixable), "{r:?}");
        assert!(r.rescue.iter().any(|o| o.fix.mode == Mode::TurnOnly), "{:?}", r.rescue);
        assert!(!r.rescue.iter().any(|o| o.fix.mode == Mode::Forward), "{:?}", r.rescue);
    }

    /// Drift all over the place: no block slice, forward/turn can't work, maybe push to go.
    #[test]
    fn drift_everywhere_no_block() {
        let s = Samples { rest: circle(0.0, 0.0, 0.4, 300), spin: circle(0.0, 0.0, 1.0, 400), release: circle(0.0, 0.0, 0.45, 100) };
        let r = analyze(&s, Hand::Left);
        assert!(!r.rescue.iter().any(|o| o.fix.mode == Mode::BlockDrift), "{:?}", r.rescue);
        assert!(r.rescue.iter().all(|o| o.blocked >= 97.0));
    }

    #[test]
    fn healthy_has_no_rescue() {
        let s = Samples { rest: jitter(0.12, -0.08, 0.03, 300), spin: circle(0.0, 0.0, 1.0, 400), release: jitter(0.12, -0.08, 0.03, 100) };
        assert!(analyze(&s, Hand::Left).rescue.is_empty());
    }

    #[test]
    fn old_config_json_loads() {
        let f: StickFix = serde_json::from_str(r#"{"cx":0.1,"cy":0.0,"deadzone":0.2,"outer":0.9}"#).unwrap();
        assert_eq!(f.mode, Mode::Normal);
    }
}

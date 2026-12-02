//! Drift math: fix a stick, scan samples, rate how bad.
//! Same math as driver/src/driver.cpp `Correct`. Keep both in sync.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct StickFix {
    pub cx: f32,
    pub cy: f32,
    pub deadzone: f32,
    pub outer: f32,
}

impl Default for StickFix {
    fn default() -> Self {
        Self { cx: 0.0, cy: 0.0, deadzone: 0.0, outer: 1.0 }
    }
}

impl StickFix {
    /// Clamp to safe values. Same limits as driver.
    pub fn sane(mut self) -> Self {
        self.cx = self.cx.clamp(-0.9, 0.9);
        self.cy = self.cy.clamp(-0.9, 0.9);
        self.deadzone = self.deadzone.clamp(0.0, 0.9);
        self.outer = self.outer.clamp(self.deadzone + 0.05, 1.0);
        self
    }

    /// Recenter, round deadzone, stretch rest back to full range.
    pub fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        let (dx, dy) = (x - self.cx, y - self.cy);
        let r = (dx * dx + dy * dy).sqrt();
        if r <= self.deadzone || r < 1e-6 {
            return (0.0, 0.0);
        }
        let span = (self.outer - self.deadzone).max(1e-3);
        let m = ((r - self.deadzone) / span).min(1.0);
        (dx / r * m, dy / r * m)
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
pub fn analyze(s: &Samples) -> ScanResult {
    let rest: Vec<(f32, f32)> = s.rest.iter().chain(s.release.iter()).copied().collect();
    if rest.len() < 10 {
        return ScanResult {
            fix: StickFix::default(),
            rating: Rating::NoDrift,
            drift: 0.0,
            percent_fixed: 0.0,
            full_range: false,
            note: "Not enough data. Scan again.".into(),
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
    let fix = if no_drift { StickFix::default() } else { StickFix { cx, cy, deadzone, outer }.sane() };

    // percent fixed: how much rest motion still leaks out after fix
    let before: f32 = rest.iter().map(|p| (p.0 * p.0 + p.1 * p.1).sqrt()).sum::<f32>() / rest.len() as f32;
    let after: f32 = rest
        .iter()
        .map(|p| {
            let (x, y) = fix.apply(p.0, p.1);
            (x * x + y * y).sqrt()
        })
        .sum::<f32>()
        / rest.len() as f32;
    let percent_fixed = if before > 1e-4 { ((1.0 - after / before) * 100.0).clamp(0.0, 100.0) } else { 100.0 };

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
    ScanResult { fix, rating, drift, percent_fixed, full_range, note }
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
        let f = StickFix { cx: 0.1, cy: -0.05, deadzone: 0.1, outer: 0.95 };
        assert_eq!(f.apply(0.12, -0.04), (0.0, 0.0));
    }

    #[test]
    fn apply_full_push_reaches_one() {
        let f = StickFix { cx: 0.1, cy: 0.0, deadzone: 0.1, outer: 0.9 };
        let (x, y) = f.apply(1.0, 0.0);
        assert!((x - 1.0).abs() < 1e-5 && y.abs() < 1e-5);
    }

    #[test]
    fn apply_keeps_direction_and_is_continuous() {
        let f = StickFix { cx: 0.0, cy: 0.0, deadzone: 0.2, outer: 1.0 };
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
        let r = analyze(&s);
        assert_eq!(r.rating, Rating::NoDrift);
        assert_eq!(r.fix, StickFix::default());
    }

    #[test]
    fn small_drift_great_and_fully_fixed() {
        let s = Samples { rest: jitter(0.12, -0.08, 0.03, 300), spin: circle(0.0, 0.0, 1.0, 400), release: jitter(0.12, -0.08, 0.03, 100) };
        let r = analyze(&s);
        assert_eq!(r.rating, Rating::Great, "{r:?}");
        assert!(r.percent_fixed > 99.0, "{r:?}");
        assert!(r.full_range);
    }

    #[test]
    fn wandering_drift_tradeoff() {
        let mut rest = jitter(0.2, 0.1, 0.05, 200);
        rest.extend(jitter(0.05, 0.25, 0.05, 100));
        let s = Samples { rest, spin: circle(0.0, 0.0, 1.0, 400), release: jitter(0.3, 0.05, 0.05, 100) };
        let r = analyze(&s);
        assert!(matches!(r.rating, Rating::Good | Rating::Tradeoff), "{r:?}");
        assert!(r.percent_fixed > 90.0, "{r:?}");
    }

    #[test]
    fn huge_drift_unfixable() {
        let mut rest = jitter(0.6, 0.0, 0.1, 200);
        rest.extend(jitter(0.0, 0.55, 0.1, 100));
        let s = Samples { rest, spin: circle(0.0, 0.0, 1.0, 400), release: jitter(-0.4, 0.2, 0.1, 100) };
        assert_eq!(analyze(&s).rating, Rating::Unfixable);
    }

    #[test]
    fn short_reach_flagged() {
        let s = Samples { rest: jitter(0.1, 0.0, 0.03, 300), spin: circle(0.1, 0.0, 0.5, 400), release: jitter(0.1, 0.0, 0.03, 100) };
        let r = analyze(&s);
        assert!(!r.full_range);
        assert_eq!(r.rating, Rating::Unfixable);
    }

    #[test]
    fn too_few_samples() {
        let r = analyze(&Samples::default());
        assert!(r.note.contains("Not enough"));
    }

    #[test]
    fn sane_clamps() {
        let f = StickFix { cx: 2.0, cy: -2.0, deadzone: 5.0, outer: 0.0 }.sane();
        assert!(f.cx <= 0.9 && f.cy >= -0.9 && f.deadzone <= 0.9 && f.outer <= 1.0);
    }
}

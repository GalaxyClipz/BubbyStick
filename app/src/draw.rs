//! Custom painting: 3D-look stick, progress ring, gradients.

use crate::fix::StickFix;
use eframe::egui::{self, epaint::Mesh, pos2, vec2, Color32, Pos2, Rect, Sense, Shape, Stroke, Ui};
use std::f32::consts::TAU;

pub const BG: Color32 = Color32::from_rgb(13, 14, 24);
pub const CARD: Color32 = Color32::from_rgb(23, 26, 43);
pub const CARD_HI: Color32 = Color32::from_rgb(31, 35, 58);
pub const ACCENT: Color32 = Color32::from_rgb(124, 92, 255);
pub const ACCENT2: Color32 = Color32::from_rgb(46, 197, 255);
pub const GOOD: Color32 = Color32::from_rgb(61, 220, 151);
pub const WARN: Color32 = Color32::from_rgb(255, 181, 71);
pub const BAD: Color32 = Color32::from_rgb(255, 92, 122);
pub const TEXT_DIM: Color32 = Color32::from_rgb(150, 156, 190);

fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// Filled circle, color fades from center to edge. Center can be shifted for light.
pub fn radial(p: &egui::Painter, c: Pos2, r: f32, hot: Pos2, inner: Color32, outer: Color32) {
    let mut m = Mesh::default();
    let n = 48;
    m.colored_vertex(hot, inner);
    for i in 0..=n {
        let a = i as f32 / n as f32 * TAU;
        m.colored_vertex(c + vec2(a.cos(), a.sin()) * r, outer);
    }
    for i in 1..=n as u32 {
        m.add_triangle(0, i, i + 1);
    }
    p.add(Shape::mesh(m));
}

/// Ellipse (for shadows / perspective).
pub fn ellipse(p: &egui::Painter, c: Pos2, rx: f32, ry: f32, col: Color32) {
    let mut m = Mesh::default();
    let n = 40;
    m.colored_vertex(c, col);
    for i in 0..=n {
        let a = i as f32 / n as f32 * TAU;
        m.colored_vertex(c + vec2(a.cos() * rx, a.sin() * ry), col.gamma_multiply(0.0));
    }
    for i in 1..=n as u32 {
        m.add_triangle(0, i, i + 1);
    }
    p.add(Shape::mesh(m));
}

pub fn h_gradient(p: &egui::Painter, r: Rect, left: Color32, right: Color32) {
    let mut m = Mesh::default();
    m.colored_vertex(r.left_top(), left);
    m.colored_vertex(r.right_top(), right);
    m.colored_vertex(r.left_bottom(), left);
    m.colored_vertex(r.right_bottom(), right);
    m.add_triangle(0, 1, 2);
    m.add_triangle(1, 3, 2);
    p.add(Shape::mesh(m));
}

fn arc(p: &egui::Painter, c: Pos2, r: f32, a0: f32, a1: f32, stroke: Stroke) {
    let n = ((a1 - a0).abs() / TAU * 96.0).ceil().max(2.0) as usize;
    let pts: Vec<Pos2> = (0..=n).map(|i| a0 + (a1 - a0) * i as f32 / n as f32).map(|a| c + vec2(a.cos(), a.sin()) * r).collect();
    p.add(Shape::line(pts, stroke));
}

/// Stick view. `raw` = what controller sends. `out` = after fix (what games get).
/// Drawn as 3D thumbstick: well, shaft, lit cap, shadow.
pub fn stick(ui: &mut Ui, size: f32, raw: (f32, f32), out: (f32, f32), fix: Option<StickFix>, dots: &[(f32, f32)]) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let p = ui.painter_at(rect.expand(4.0));
    let c = rect.center();
    let r = size * 0.42;
    let to = |x: f32, y: f32| c + vec2(x, -y) * r;

    // well: drop shadow, rim, inner bowl
    ellipse(&p, c + vec2(0.0, r * 0.10), r * 1.12, r * 1.02, Color32::from_black_alpha(160));
    radial(&p, c, r * 1.06, c + vec2(-r * 0.3, -r * 0.4), Color32::from_rgb(70, 76, 120), Color32::from_rgb(28, 30, 50));
    radial(&p, c, r, c + vec2(r * 0.25, r * 0.35), Color32::from_rgb(34, 37, 62), Color32::from_rgb(12, 13, 24));
    // grid rings
    for k in [0.5, 1.0] {
        p.circle_stroke(c, r * k, Stroke::new(1.0, Color32::from_rgba_unmultiplied(124, 92, 255, 40)));
    }
    p.line_segment([c - vec2(r, 0.0), c + vec2(r, 0.0)], Stroke::new(1.0, Color32::from_white_alpha(14)));
    p.line_segment([c - vec2(0.0, r), c + vec2(0.0, r)], Stroke::new(1.0, Color32::from_white_alpha(14)));

    // deadzone + fixed center
    if let Some(f) = fix {
        if f.mode == crate::fix::Mode::Normal {
            // round deadzone may sit off center: draw circle directly
            let fc = to(f.cx, f.cy);
            p.circle_filled(fc, f.deadzone * r, Color32::from_rgba_unmultiplied(255, 181, 71, 28));
            p.circle_stroke(fc, f.deadzone * r, Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 181, 71, 120)));
            p.circle_stroke(fc, f.outer * r, Stroke::new(1.0, Color32::from_rgba_unmultiplied(46, 197, 255, 60)));
        } else {
            dead_zone_shape(&p, c, r, &f);
        }
    }

    // recent raw dots (drift trail)
    for (i, d) in dots.iter().enumerate() {
        let a = (i as f32 / dots.len().max(1) as f32 * 120.0) as u8;
        p.circle_filled(to(d.0, d.1), 1.6, Color32::from_rgba_unmultiplied(255, 92, 122, a));
    }

    // raw marker (red ring)
    p.circle_stroke(to(raw.0, raw.1), 5.0, Stroke::new(1.5, BAD));

    // 3D stick: shaft leans toward output, cap lit from top-left
    // cap travels a bit less than full radius so it stays inside the well
    let tip = c + vec2(out.0, -out.1) * r * 0.72;
    let shaft_r = r * 0.16;
    ellipse(&p, tip + vec2(r * 0.06, r * 0.10), r * 0.40, r * 0.34, Color32::from_black_alpha(150));
    p.line_segment([c, tip], Stroke::new(shaft_r * 2.0, Color32::from_rgb(40, 42, 66)));
    p.circle_filled(c, shaft_r, Color32::from_rgb(40, 42, 66));
    let lean = vec2(out.0, -out.1);
    let cap_r = r * 0.34;
    radial(&p, tip, cap_r, tip + vec2(-cap_r * 0.35, -cap_r * 0.45) - lean * cap_r * 0.2, Color32::from_rgb(150, 130, 255), Color32::from_rgb(60, 40, 150));
    p.circle_stroke(tip, cap_r * 0.72, Stroke::new(1.0, Color32::from_white_alpha(40)));
    radial(&p, tip + vec2(-cap_r * 0.3, -cap_r * 0.35), cap_r * 0.28, tip + vec2(-cap_r * 0.3, -cap_r * 0.35), Color32::from_white_alpha(90), Color32::from_white_alpha(0));
}

/// Shade where stick does nothing (works for every mode): walk rays out from
/// center, find where output starts, fill that fan.
fn dead_zone_shape(p: &egui::Painter, c: Pos2, r: f32, f: &StickFix) {
    const N: usize = 72;
    let fill = Color32::from_rgba_unmultiplied(255, 181, 71, 30);
    let mut mesh = Mesh::default();
    let mut edge = Vec::with_capacity(N + 1);
    for i in 0..=N {
        let a = i as f32 / N as f32 * TAU;
        let (ca, sa) = (a.cos(), a.sin());
        let mut d = 1.0;
        for k in 1..=40 {
            let t = k as f32 / 40.0;
            let (x, y) = f.apply(ca * t, sa * t);
            if x != 0.0 || y != 0.0 {
                d = t - 0.0125;
                break;
            }
        }
        edge.push(c + vec2(ca, -sa) * d * r);
    }
    mesh.colored_vertex(c, fill);
    for e in &edge {
        mesh.colored_vertex(*e, fill);
    }
    for i in 0..N as u32 {
        mesh.add_triangle(0, i + 1, i + 2);
    }
    p.add(mesh);
    p.add(Shape::line(edge, Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 181, 71, 120))));
}

/// Big ring with percent in middle.
pub fn ring(ui: &mut Ui, size: f32, frac: f32, col: Color32, big: &str, small: &str) {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{big} {small}")));
    let p = ui.painter_at(rect);
    let c = rect.center();
    let r = size * 0.40;
    let w = size * 0.09;
    p.circle_stroke(c, r, Stroke::new(w, CARD_HI));
    let f = frac.clamp(0.0, 1.0);
    if f > 0.001 {
        let a0 = -TAU / 4.0;
        // two-tone: glow then core
        arc(&p, c, r, a0, a0 + TAU * f, Stroke::new(w * 1.6, col.gamma_multiply(0.18)));
        arc(&p, c, r, a0, a0 + TAU * f, Stroke::new(w, col));
    }
    p.text(c - vec2(0.0, size * 0.04), egui::Align2::CENTER_CENTER, big, egui::FontId::proportional(size * 0.22), Color32::WHITE);
    p.text(c + vec2(0.0, size * 0.15), egui::Align2::CENTER_CENTER, small, egui::FontId::proportional(size * 0.075), TEXT_DIM);
}

/// Small logo: stick cap in ring.
pub fn logo(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let p = ui.painter_at(rect.expand(2.0));
    let c = rect.center();
    let r = size * 0.48;
    radial(&p, c, r, c + vec2(-r * 0.3, -r * 0.4), ACCENT2, ACCENT);
    radial(&p, c + vec2(r * 0.12, -r * 0.12), r * 0.42, c + vec2(0.0, -r * 0.25), Color32::WHITE, Color32::from_rgb(200, 190, 255));
}

/// RGBA icon for window + tray.
pub fn icon_rgba(n: u32) -> Vec<u8> {
    let mut v = Vec::with_capacity((n * n * 4) as usize);
    let c = n as f32 / 2.0;
    for y in 0..n {
        for x in 0..n {
            let (dx, dy) = (x as f32 + 0.5 - c, y as f32 + 0.5 - c);
            let d = (dx * dx + dy * dy).sqrt() / c;
            let (kx, ky) = (dx / c - 0.12, dy / c + 0.12);
            let k = (kx * kx + ky * ky).sqrt();
            let px = if k < 0.42 {
                let t = (k / 0.42).min(1.0);
                lerp(Color32::WHITE, Color32::from_rgb(200, 190, 255), t)
            } else if d < 0.96 {
                lerp(ACCENT2, ACCENT, ((dx + dy) / (2.0 * c) * 0.5 + 0.5).clamp(0.0, 1.0))
            } else if d < 1.0 {
                let a = ((1.0 - d) / 0.04 * 255.0) as u8;
                Color32::from_rgba_unmultiplied(ACCENT.r(), ACCENT.g(), ACCENT.b(), a)
            } else {
                Color32::TRANSPARENT
            };
            v.extend_from_slice(&px.to_srgba_unmultiplied());
        }
    }
    v
}

pub fn pill(ui: &mut Ui, text: &str, col: Color32) {
    let font = egui::FontId::proportional(12.0);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, col);
    let size = galley.size() + vec2(16.0, 6.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    ui.painter().rect_filled(rect, size.y / 2.0, col.gamma_multiply(0.16));
    ui.painter().galley(pos2(rect.min.x + 8.0, rect.min.y + 3.0), galley, col);
}

#[cfg(test)]
mod icon_file {
    /// Regenerate assets/icon.ico (embedded in the exe by build.rs):
    /// cargo test write_icon_file -- --ignored
    #[test]
    #[ignore]
    fn write_icon_file() {
        let sizes = [16u32, 24, 32, 48, 64, 128, 256];
        let mut imgs = Vec::new();
        for &n in &sizes {
            let rgba = super::icon_rgba(n);
            let mut b = Vec::new();
            // BITMAPINFOHEADER, height doubled (XOR + AND mask)
            for v in [40u32, n, n * 2] { b.extend_from_slice(&v.to_le_bytes()); }
            b.extend_from_slice(&1u16.to_le_bytes());
            b.extend_from_slice(&32u16.to_le_bytes());
            b.extend_from_slice(&[0u8; 24]);
            for y in (0..n).rev() {
                for x in 0..n {
                    let i = ((y * n + x) * 4) as usize;
                    b.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
                }
            }
            let row = n.div_ceil(32) * 4;
            b.extend(std::iter::repeat_n(0u8, (row * n) as usize));
            imgs.push((n, b));
        }
        let mut f = Vec::new();
        f.extend_from_slice(&[0, 0, 1, 0]);
        f.extend_from_slice(&(imgs.len() as u16).to_le_bytes());
        let mut off = 6 + 16 * imgs.len() as u32;
        for (n, b) in &imgs {
            let d = if *n >= 256 { 0 } else { *n as u8 };
            f.extend_from_slice(&[d, d, 0, 0, 1, 0, 32, 0]);
            f.extend_from_slice(&(b.len() as u32).to_le_bytes());
            f.extend_from_slice(&off.to_le_bytes());
            off += b.len() as u32;
        }
        for (_, b) in &imgs { f.extend_from_slice(b); }
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icon.ico");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, f).unwrap();
    }
}

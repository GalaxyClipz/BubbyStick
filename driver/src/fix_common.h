// Fix math shared by SteamVR driver and OpenXR layer.
// Mirrors app/src/fix.rs StickFix::apply. Keep all three in sync.
#pragma once
#include <cmath>

// mode: 0 normal, 1 forward only, 2 turn only, 3 block drift side, 4 push to go
struct StickFix { bool on = false; float cx = 0, cy = 0, dz = 0, outer = 1; int mode = 0; float angle = 0, width = 0; };

// clamp so bad file never breaks stick; false = reject line
static bool SanitizeFix(StickFix& f) {
    if (!(f.dz >= 0)) f.dz = 0;
    if (f.dz > 0.9f) f.dz = 0.9f;
    if (!(f.outer >= f.dz + 0.05f)) f.outer = f.dz + 0.05f;
    if (f.outer > 1.0f) f.outer = 1.0f;
    if (!(fabsf(f.cx) <= 0.9f) || !(fabsf(f.cy) <= 0.9f)) return false;
    if (f.mode < 0 || f.mode > 4) f.mode = 0;
    if (!(f.angle >= -3.2f && f.angle <= 3.2f)) f.angle = 0;
    if (!(f.width >= 0 && f.width <= 1.6f)) f.width = 0;
    return true;
}

static float AngDiff(float a, float b) {
    const float PI = 3.14159265f, TAU = 6.2831853f;
    float d = fmodf(a - b, TAU);
    if (d < 0) d += TAU;
    return d > PI ? d - TAU : d;
}

static void Correct(const StickFix& f, float x, float y, float& ox, float& oy) {
    if (!f.on) { ox = x; oy = y; return; }
    float dx = x - f.cx, dy = y - f.cy;
    float span = f.outer - f.dz;
    if (span < 1e-3f) span = 1e-3f;
    auto ramp = [&](float v) { if (v <= f.dz) return 0.0f; float m = (v - f.dz) / span; return m > 1 ? 1.0f : m; };
    if (f.mode == 1) { ox = 0; oy = ramp(dy); return; }
    if (f.mode == 2) { float m = ramp(fabsf(dx)); ox = dx < 0 ? -m : m; oy = 0; return; }
    float r = sqrtf(dx * dx + dy * dy);
    if (r <= f.dz || r < 1e-6f) { ox = oy = 0; return; }
    if (f.mode == 3 && fabsf(AngDiff(atan2f(dy, dx), f.angle)) < f.width) { ox = oy = 0; return; }
    float m = f.mode == 4 ? 1.0f : ramp(r);
    ox = dx / r * m; oy = dy / r * m;
}

// Walk mode: turn arm swinging or running in place into left thumbstick input.
// Shared by SteamVR driver and OpenXR layer. Pure math, no allocation.
// Coordinates: meters, +Y up, -Z forward, +X right (OpenVR and OpenXR agree).
#pragma once
#include <cmath>

struct WalkCfg {
    bool on = false;
    int method = 0;      // 0 swing arms, 1 run in place (head bob)
    int activation = 0;  // 0 auto (gesture), 1 hold left grip, 2 hold right grip
    int direction = 0;   // 0 where head looks, 1 where hands point
    float sensitivity = 1.0f; // 0.3..3
    float maxSpeed = 1.0f;    // 0.2..1 (stick amount at full run)
};

struct V3 { float x = 0, y = 0, z = 0; };
struct Quat { float w = 1, x = 0, y = 0, z = 0; };

// heading in radians: 0 = -Z (forward), +pi/2 = +X (right)
static inline float Heading(const Quat& q) {
    // forward = q * (0,0,-1)
    float fx = -2.0f * (q.x * q.z + q.w * q.y);
    float fz = -(1.0f - 2.0f * (q.x * q.x + q.y * q.y));
    return atan2f(fx, -fz);
}

struct WalkInput {
    double t = 0;               // seconds
    V3 head; Quat headRot;
    V3 hand[2]; Quat handRot[2]; // 0 left, 1 right
    bool haveHands = false, haveHead = false;
    float grip[2] = {0, 0};     // 0..1 if known
};

class Walker {
public:
    // Returns stick (x,y) to add to left thumbstick. Call ~once per frame.
    void Update(const WalkCfg& c, const WalkInput& in, float& sx, float& sy) {
        sx = sy = 0;
        if (!c.on || !in.haveHead || (c.method == 0 && !in.haveHands)) { Reset(); return; }
        double dt = in.t - m_t;
        if (!m_have || dt <= 0 || dt > 0.25) { Store(in); m_have = true; m_speed = 0; return; }
        if (dt < 0.004) { Out(c, in, sx, sy); return; } // too soon: reuse
        float idt = 1.0f / (float)dt;
        V3 hv{(in.head.x - m_head.x) * idt, (in.head.y - m_head.y) * idt, (in.head.z - m_head.z) * idt};

        float energy = 0; // m/s of "walking motion"
        if (c.method == 0) {
            // hand velocity relative to head, along body forward + vertical
            float h = Heading(in.headRot);
            float fx = sinf(h), fz = -cosf(h);
            float v[2];
            for (int i = 0; i < 2; i++) {
                float vx = (in.hand[i].x - m_hand[i].x) * idt - hv.x;
                float vy = (in.hand[i].y - m_hand[i].y) * idt - hv.y;
                float vz = (in.hand[i].z - m_hand[i].z) * idt - hv.z;
                float fwd = vx * fx + vz * fz;
                v[i] = fwd + 0.6f * vy; // swing arc: forward + up together
            }
            // tracking glitch (hand "teleports"): skip frame
            if (fabsf(v[0]) > 8.0f || fabsf(v[1]) > 8.0f) { Store(in); Out(c, in, sx, sy); return; }
            // smooth each hand a little (tracking noise)
            for (int i = 0; i < 2; i++) m_hv[i] += (v[i] - m_hv[i]) * Blend(dt, 0.05f);
            // real walking swing = hands move opposite ways
            bool opposite = m_hv[0] * m_hv[1] < 0;
            float lo = fminf(fabsf(m_hv[0]), fabsf(m_hv[1]));
            float hi = fmaxf(fabsf(m_hv[0]), fabsf(m_hv[1]));
            // rhythm: hands must cross back and forth (2+ flips in 1.2 s)
            float d = m_hv[0] - m_hv[1];
            int sgn = d > 0.6f ? 1 : d < -0.6f ? -1 : 0;
            if (sgn && sgn != m_lastSgn) { m_flips[m_flipIdx++ & 3] = in.t; m_lastSgn = sgn; }
            int recent = 0;
            for (double f : m_flips) recent += (in.t - f) < 1.2;
            if (opposite && lo > 0.35f * hi && recent >= 2) energy = (fabsf(m_hv[0]) + fabsf(m_hv[1])) * 0.5f;
        } else {
            // running in place: head bobs up and down
            m_bob += (fabsf(hv.y) - m_bob) * Blend(dt, 0.25f);
            // need a bounce rhythm (3+ up/down flips in 1.2 s); one duck or nod never walks
            int sgn = hv.y > 0.08f ? 1 : hv.y < -0.08f ? -1 : 0;
            if (sgn && sgn != m_lastSgn) { m_flips[m_flipIdx++ & 3] = in.t; m_lastSgn = sgn; }
            int recent = 0;
            for (double f : m_flips) recent += (in.t - f) < 1.2;
            energy = recent >= 3 ? m_bob * 7.0f : 0.0f;
        }

        // how long real swinging has been going (before smoothing), gaps < 0.5 s ok
        const float start = 0.4f; // m/s: below this nothing happens (ignores small moves)
        if (energy > start) { m_active += (float)dt; m_gap = 0; }
        else if ((m_gap += (float)dt) > 0.5f) m_active = 0;

        // peak hold: hands slow down at each end of a swing; hold the last peak
        // for up to 0.45 s so speed stays smooth instead of pulsing
        if (energy >= 0.8f * m_env) { m_env = fmaxf(m_env * 0.98f, energy); m_hold = 0; } // near a peak: keep rhythm
        else {
            m_hold += (float)dt;
            if (m_hold > 0.45f) m_env += (energy - m_env) * Blend(dt, 0.08f);
        }
        energy = m_env;

        bool held = c.activation == 0 || (c.activation == 1 && in.grip[0] > 0.5f) || (c.activation == 2 && in.grip[1] > 0.5f);
        // peak hand speed: ~1 m/s calm walk swing, ~3 m/s hard run swing
        float target = held ? (energy - start) / 2.6f * c.sensitivity : 0.0f;
        if (target < 0) target = 0;
        if (target > 1) target = 1;
        // auto mode: need 0.25 s of real swinging before moving (blips never walk)
        if (c.activation == 0 && m_active < 0.25f && m_speed < 0.05f) target = 0;
        // speed up quick; short dips mid-swing glide, real stop (0.3 s idle) brakes fast
        m_idle = target > 0 ? 0.0f : m_idle + (float)dt;
        float tau = target > m_speed ? 0.12f : (m_idle > 0.15f ? 0.08f : 0.3f);
        m_speed += (target - m_speed) * Blend(dt, tau);
        if (m_speed < 0.03f && target == 0) m_speed = 0;

        // direction
        float dirH = Heading(in.headRot);
        if (c.direction == 1 && in.haveHands) {
            float a = Heading(in.handRot[0]), b = Heading(in.handRot[1]);
            dirH = atan2f(sinf(a) + sinf(b), cosf(a) + cosf(b));
        }
        m_rel = dirH - Heading(in.headRot);
        Store(in);
        Out(c, in, sx, sy);
    }
    float Speed() const { return m_speed; }
    void Reset() { m_have = false; m_speed = 0; m_hv[0] = m_hv[1] = 0; m_bob = 0; m_active = 0; m_idle = 0; m_env = 0; m_hold = 0; m_gap = 0; for (double& f : m_flips) f = -9; m_lastSgn = 0; }

private:
    static float Blend(double dt, float tau) { return 1.0f - expf(-(float)dt / tau); }
    void Store(const WalkInput& in) { m_t = in.t; m_head = in.head; m_hand[0] = in.hand[0]; m_hand[1] = in.hand[1]; }
    void Out(const WalkCfg& c, const WalkInput&, float& sx, float& sy) const {
        float s = m_speed * c.maxSpeed;
        sx = sinf(m_rel) * s;
        sy = cosf(m_rel) * s;
    }
    bool m_have = false;
    double m_t = 0;
    V3 m_head, m_hand[2];
    float m_hv[2] = {0, 0}, m_bob = 0, m_speed = 0, m_active = 0, m_rel = 0, m_idle = 0, m_env = 0, m_hold = 0, m_gap = 0;
    double m_flips[4] = {-9, -9, -9, -9};
    int m_flipIdx = 0, m_lastSgn = 0;
};

// stick + walk, clamped to unit circle
static inline void AddWalk(float& x, float& y, float wx, float wy) {
    x += wx; y += wy;
    float r = sqrtf(x * x + y * y);
    if (r > 1) { x /= r; y /= r; }
}

// parse "walk on method activation direction sensitivity maxspeed"; false = not a walk line
#include <cstdio>
static inline bool ParseWalk(const char* line, WalkCfg& w) {
    int on, m, a, d; float s, mx;
    if (sscanf(line, "walk %d %d %d %d %f %f", &on, &m, &a, &d, &s, &mx) != 6) return false;
    w.on = on != 0;
    w.method = (m == 1) ? 1 : 0;
    w.activation = (a >= 0 && a <= 2) ? a : 0;
    w.direction = d == 1 ? 1 : 0;
    w.sensitivity = (s >= 0.2f && s <= 4.0f) ? s : 1.0f;
    w.maxSpeed = (mx >= 0.1f && mx <= 1.0f) ? mx : 1.0f;
    return true;
}

// BubbyStick SteamVR driver.
// Sits inside SteamVR. Catches thumbstick values from other drivers
// (Oculus Rift S etc), fixes drift (recenter + radial deadzone), passes on.
// Also shares raw values with BubbyStick app through shared memory.
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shlobj.h>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <cstdint>
#include "openvr_driver.h"
#include "fix_common.h"
#include "walk_common.h"

using namespace vr;

// ---------- shared memory (must match app/src/vr.rs) ----------
#pragma pack(push, 4)
struct SharedStick {
    char serial[48];
    char model[48];
    int32_t role;        // 1 left, 2 right, 0 other
    float rawX, rawY;    // straight from controller
    float outX, outY;    // what games get
    uint32_t updates;    // count of updates
    int32_t fixed;       // 1 if fix active on this stick
};
struct SharedBlock {
    uint32_t magic;      // 'BSVR'
    uint32_t version;    // 1
    uint32_t count;
    uint32_t heartbeat;  // ticks up so app knows driver alive
    SharedStick sticks[8];
};
#pragma pack(pop)

static const uint32_t kMagic = 0x52565342; // "BSVR"
static HANDLE g_map = nullptr;
static SharedBlock* g_shared = nullptr;

// ---------- stick state ----------
struct Stick {
    PropertyContainerHandle_t container = 0;
    VRInputComponentHandle_t hx = 0, hy = 0;
    float rx = 0, ry = 0;     // raw
    float sx = 0, sy = 0;     // last sent
    double tOff = 0;
    bool haveInfo = false;
    StickFix fix;
};
static Stick g_sticks[8];
static uint32_t g_stickCount = 0;
static SRWLOCK g_lock = SRWLOCK_INIT;

// ---------- config ----------
struct CfgEntry { char serial[48]; StickFix fix; };
static CfgEntry g_cfg[8];
static int g_cfgCount = 0;
static bool g_enabled = true;
static WalkCfg g_walk;
static wchar_t g_cfgPath[MAX_PATH] = {};
static FILETIME g_cfgTime = {};
static ULONGLONG g_nextCfgCheck = 0;

static void Log(const char* fmt, ...) {
    char buf[512];
    va_list a; va_start(a, fmt); vsnprintf(buf, sizeof buf, fmt, a); va_end(a);
    if (VRDriverLog()) VRDriverLog()->Log(buf);
}

static void ApplyCfgToStick(Stick& s, int idx) {
    s.fix = StickFix{};
    if (!g_enabled || !g_shared) return;
    const char* serial = g_shared->sticks[idx].serial;
    for (int i = 0; i < g_cfgCount; i++)
        if (strcmp(g_cfg[i].serial, serial) == 0) { s.fix = g_cfg[i].fix; break; }
    g_shared->sticks[idx].fixed = s.fix.on ? 1 : 0;
}

// format:  enabled 1
//          stick <serial> <cx> <cy> <deadzone> <outer> [<mode> <angle> <width>]
static void LoadConfig() {
    g_cfgCount = 0; g_enabled = true; g_walk = WalkCfg{};
    FILE* f = _wfopen(g_cfgPath, L"r");
    if (!f) return;
    char line[256];
    while (fgets(line, sizeof line, f)) {
        int en;
        CfgEntry e{};
        WalkCfg w;
        if (sscanf(line, "enabled %d", &en) == 1) g_enabled = en != 0;
        else if (ParseWalk(line, w)) g_walk = w;
        else if (g_cfgCount < 8 &&
                 sscanf(line, "stick %47s %f %f %f %f %d %f %f", e.serial, &e.fix.cx, &e.fix.cy, &e.fix.dz, &e.fix.outer,
                        &e.fix.mode, &e.fix.angle, &e.fix.width) >= 5) {
            if (!SanitizeFix(e.fix)) continue;
            e.fix.on = true;
            g_cfg[g_cfgCount++] = e;
        }
    }
    fclose(f);
}

static void MaybeReloadConfig() {
    ULONGLONG now = GetTickCount64();
    if (now < g_nextCfgCheck) return;
    g_nextCfgCheck = now + 1000;
    WIN32_FILE_ATTRIBUTE_DATA d{};
    FILETIME t{};
    if (GetFileAttributesExW(g_cfgPath, GetFileExInfoStandard, &d)) t = d.ftLastWriteTime;
    if (CompareFileTime(&t, &g_cfgTime) == 0) return;
    g_cfgTime = t;
    LoadConfig();
    for (uint32_t i = 0; i < g_stickCount; i++) ApplyCfgToStick(g_sticks[i], (int)i);
    Log("BubbyStick: config loaded, %d stick fixes, enabled=%d", g_cfgCount, g_enabled ? 1 : 0);
}

static void FillInfo(Stick& s, int idx) {
    if (s.haveInfo || !VRProperties()) return;
    SharedStick& ss = g_shared->sticks[idx];
    ETrackedPropertyError e;
    VRProperties()->GetStringProperty(s.container, Prop_SerialNumber_String, ss.serial, sizeof ss.serial, &e);
    if (e != TrackedProp_Success || !ss.serial[0]) return;
    for (char* c = ss.serial; *c; c++) if (*c == ' ') *c = '_';
    VRProperties()->GetStringProperty(s.container, Prop_ModelNumber_String, ss.model, sizeof ss.model, &e);
    ss.role = VRProperties()->GetInt32Property(s.container, Prop_ControllerRoleHint_Int32, &e);
    s.haveInfo = true;
    ApplyCfgToStick(s, idx);
    Log("BubbyStick: found stick %s (%s) role %d", ss.serial, ss.model, ss.role);
}

// ---------- walk mode state ----------
static Walker g_walker;
static WalkInput g_wi;
static bool g_haveHand[2] = {};
static int g_devRole[64] = {};      // 0 unknown, 1 left, 2 right, -1 other
static float g_walkX = 0, g_walkY = 0;
static IVRDriverInput* g_inputSelf = nullptr;
struct GripComp { PropertyContainerHandle_t c; VRInputComponentHandle_t h; };
static GripComp g_grips[8];
static int g_gripCount = 0;
static float g_gripVal[2] = {};

static int RoleOfContainer(PropertyContainerHandle_t c) {
    for (uint32_t i = 0; i < g_stickCount; i++)
        if (g_sticks[i].container == c && g_shared) return g_shared->sticks[i].role;
    return 0;
}

static double NowSec() {
    static LARGE_INTEGER f = [] { LARGE_INTEGER x; QueryPerformanceFrequency(&x); return x; }();
    LARGE_INTEGER t; QueryPerformanceCounter(&t);
    return (double)t.QuadPart / (double)f.QuadPart;
}

// ---------- hooks ----------
typedef EVRInputError (*CreateScalarFn)(IVRDriverInput*, PropertyContainerHandle_t, const char*, VRInputComponentHandle_t*, EVRScalarType, EVRScalarUnits);
typedef EVRInputError (*UpdateScalarFn)(IVRDriverInput*, VRInputComponentHandle_t, float, double);
typedef void* (*GetIfaceFn)(IVRDriverContext*, const char*, EVRInitError*);

struct InputHook { void** vtbl; CreateScalarFn create; UpdateScalarFn update; };
static InputHook g_inputHooks[8];
static int g_inputHookCount = 0;
static void** g_ctxVtbl = nullptr;
static GetIfaceFn g_origGetIface = nullptr;

static InputHook* FindHook(void* self) {
    void** vt = *(void***)self;
    for (int i = 0; i < g_inputHookCount; i++) if (g_inputHooks[i].vtbl == vt) return &g_inputHooks[i];
    return nullptr;
}

static bool PatchSlot(void** vtbl, int slot, void* fn, void** orig) {
    DWORD old;
    if (!VirtualProtect(&vtbl[slot], sizeof(void*), PAGE_READWRITE, &old)) return false;
    if (orig) *orig = vtbl[slot];
    vtbl[slot] = fn;
    VirtualProtect(&vtbl[slot], sizeof(void*), old, &old);
    return true;
}

static bool IsStickAxis(const char* name, char& axis) {
    if (!name) return false;
    if (!strstr(name, "/input/joystick/") && !strstr(name, "/input/thumbstick/")) return false;
    size_t n = strlen(name);
    if (n < 2 || name[n - 2] != '/') return false;
    axis = name[n - 1];
    return axis == 'x' || axis == 'y';
}

static EVRInputError HookCreateScalar(IVRDriverInput* self, PropertyContainerHandle_t c, const char* name,
                                      VRInputComponentHandle_t* h, EVRScalarType t, EVRScalarUnits u) {
    InputHook* hk = FindHook(self);
    if (!hk) return VRInputError_InvalidHandle;
    EVRInputError r = hk->create(self, c, name, h, t, u);
    char axis;
    if (r == VRInputError_None && h && IsStickAxis(name, axis)) {
        AcquireSRWLockExclusive(&g_lock);
        int idx = -1;
        for (uint32_t i = 0; i < g_stickCount; i++) if (g_sticks[i].container == c) idx = (int)i;
        if (idx < 0 && g_stickCount < 8) {
            idx = (int)g_stickCount++;
            g_sticks[idx] = Stick{};
            g_sticks[idx].container = c;
            g_shared->sticks[idx] = SharedStick{};
            g_shared->count = g_stickCount;
        }
        if (idx >= 0) {
            if (axis == 'x') g_sticks[idx].hx = *h; else g_sticks[idx].hy = *h;
        }
        ReleaseSRWLockExclusive(&g_lock);
    } else if (r == VRInputError_None && h && name && strstr(name, "/input/grip/value") && g_gripCount < 8) {
        AcquireSRWLockExclusive(&g_lock);
        g_grips[g_gripCount++] = {c, *h};
        ReleaseSRWLockExclusive(&g_lock);
    }
    return r;
}

static EVRInputError HookUpdateScalar(IVRDriverInput* self, VRInputComponentHandle_t comp, float v, double tOff) {
    InputHook* hk = FindHook(self);
    if (!hk) return VRInputError_InvalidHandle;
    AcquireSRWLockExclusive(&g_lock);
    int idx = -1; bool isX = false;
    for (uint32_t i = 0; i < g_stickCount; i++) {
        if (g_sticks[i].hx == comp) { idx = (int)i; isX = true; break; }
        if (g_sticks[i].hy == comp) { idx = (int)i; break; }
    }
    if (idx < 0) {
        for (int i = 0; i < g_gripCount; i++)
            if (g_grips[i].h == comp) {
                int role = RoleOfContainer(g_grips[i].c);
                if (role == 1 || role == 2) g_gripVal[role - 1] = v;
            }
        ReleaseSRWLockExclusive(&g_lock);
        return hk->update(self, comp, v, tOff);
    }

    MaybeReloadConfig();
    Stick& s = g_sticks[idx];
    FillInfo(s, idx);
    if (isX) s.rx = v; else s.ry = v;
    float ox, oy;
    Correct(s.fix, s.rx, s.ry, ox, oy);
    bool walkStick = g_walk.on && g_shared->sticks[idx].role == 1;
    if (walkStick) { AddWalk(ox, oy, g_walkX, g_walkY); g_inputSelf = self; }
    SharedStick& ss = g_shared->sticks[idx];
    ss.rawX = s.rx; ss.rawY = s.ry; ss.outX = ox; ss.outY = oy; ss.updates++;
    g_shared->heartbeat++;
    // send this axis; also resend other axis if fix changed it (radial deadzone mixes axes)
    VRInputComponentHandle_t other = isX ? s.hy : s.hx;
    float mine = isX ? ox : oy, theirs = isX ? oy : ox;
    float& lastOther = isX ? s.sy : s.sx;
    bool sendOther = (s.fix.on || walkStick) && other && theirs != lastOther;
    if (isX) s.sx = ox; else s.sy = oy;
    if (sendOther) lastOther = theirs;
    ReleaseSRWLockExclusive(&g_lock);

    EVRInputError r = hk->update(self, comp, mine, tOff);
    if (sendOther) hk->update(self, other, theirs, tOff);
    return r;
}

// ---------- walk mode: watch head + hand poses ----------
typedef void (*PoseUpdatedFn)(IVRServerDriverHost*, uint32_t, const DriverPose_t&, uint32_t);
static void** g_hostVtbl = nullptr;
static PoseUpdatedFn g_origPose = nullptr;

static V3 Rot(const HmdQuaternion_t& q, double x, double y, double z) {
    // v' = q v q*
    double tx = 2 * (q.y * z - q.z * y), ty = 2 * (q.z * x - q.x * z), tz = 2 * (q.x * y - q.y * x);
    return {(float)(x + q.w * tx + (q.y * tz - q.z * ty)), (float)(y + q.w * ty + (q.z * tx - q.x * tz)), (float)(z + q.w * tz + (q.x * ty - q.y * tx))};
}
static Quat Mul(const HmdQuaternion_t& a, const HmdQuaternion_t& b) {
    return {(float)(a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z), (float)(a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y),
            (float)(a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x), (float)(a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w)};
}

static void HookPoseUpdated(IVRServerDriverHost* self, uint32_t dev, const DriverPose_t& pose, uint32_t size) {
    g_origPose(self, dev, pose, size); // game gets pose first, no added latency
    if (dev >= 64 || size < sizeof(DriverPose_t)) return;
    VRInputComponentHandle_t sendH[2] = {0, 0};
    float sendV[2] = {0, 0};
    IVRDriverInput* in = nullptr;
    AcquireSRWLockExclusive(&g_lock);
    MaybeReloadConfig();
    if (!g_walk.on || !g_enabled) {
        if (g_walkX != 0 || g_walkY != 0) { g_walkX = g_walkY = 0; g_walker.Reset(); }
        ReleaseSRWLockExclusive(&g_lock);
        return;
    }
    int role = dev == k_unTrackedDeviceIndex_Hmd ? 3 : g_devRole[dev];
    if (role == 0 && VRProperties()) {
        PropertyContainerHandle_t c = VRProperties()->TrackedDeviceToPropertyContainer(dev);
        ETrackedPropertyError e = TrackedProp_Success;
        int32_t r = VRProperties()->GetInt32Property(c, Prop_ControllerRoleHint_Int32, &e);
        if (e == TrackedProp_Success) role = g_devRole[dev] = (r == 1 || r == 2) ? r : -1;
    }
    bool ok = pose.poseIsValid && pose.deviceIsConnected;
    V3 p = Rot(pose.qWorldFromDriverRotation, pose.vecPosition[0], pose.vecPosition[1], pose.vecPosition[2]);
    p.x += (float)pose.vecWorldFromDriverTranslation[0]; p.y += (float)pose.vecWorldFromDriverTranslation[1]; p.z += (float)pose.vecWorldFromDriverTranslation[2];
    Quat q = Mul(pose.qWorldFromDriverRotation, pose.qRotation);
    if (role == 1 || role == 2) {
        g_haveHand[role - 1] = ok;
        g_wi.hand[role - 1] = p; g_wi.handRot[role - 1] = q;
    } else if (role == 3) {
        g_wi.haveHead = ok; g_wi.head = p; g_wi.headRot = q;
        g_wi.haveHands = g_haveHand[0] && g_haveHand[1];
        g_wi.grip[0] = g_gripVal[0]; g_wi.grip[1] = g_gripVal[1];
        g_wi.t = NowSec();
        float wx, wy;
        g_walker.Update(g_walk, g_wi, wx, wy);
        if (wx != g_walkX || wy != g_walkY) {
            g_walkX = wx; g_walkY = wy;
            // push new left stick value even if real stick is not moving
            for (uint32_t i = 0; i < g_stickCount && g_inputSelf; i++) {
                if (g_shared->sticks[i].role != 1) continue;
                Stick& s = g_sticks[i];
                float ox, oy;
                Correct(s.fix, s.rx, s.ry, ox, oy);
                AddWalk(ox, oy, wx, wy);
                if (s.hx && ox != s.sx) { sendH[0] = s.hx; sendV[0] = ox; s.sx = ox; }
                if (s.hy && oy != s.sy) { sendH[1] = s.hy; sendV[1] = oy; s.sy = oy; }
                g_shared->sticks[i].outX = ox; g_shared->sticks[i].outY = oy;
                in = g_inputSelf;
                break;
            }
        }
    }
    ReleaseSRWLockExclusive(&g_lock);
    if (in) {
        InputHook* hk = FindHook(in);
        for (int k = 0; k < 2 && hk; k++) if (sendH[k]) hk->update(in, sendH[k], sendV[k], 0);
    }
}

static void HookHost(IVRServerDriverHost* h) {
    if (!h || g_hostVtbl) return;
    void** vt = *(void***)h;
    if (PatchSlot(vt, 1, (void*)&HookPoseUpdated, (void**)&g_origPose)) { g_hostVtbl = vt; Log("BubbyStick: walk mode ready"); }
}

static void HookInput(IVRDriverInput* in) {
    if (!in) return;
    void** vt = *(void***)in;
    if (FindHook(in) || g_inputHookCount >= 8) return;
    InputHook& h = g_inputHooks[g_inputHookCount];
    h.vtbl = vt;
    if (!PatchSlot(vt, 2, (void*)&HookCreateScalar, (void**)&h.create)) return;
    if (!PatchSlot(vt, 3, (void*)&HookUpdateScalar, (void**)&h.update)) { PatchSlot(vt, 2, (void*)h.create, nullptr); return; }
    g_inputHookCount++;
    Log("BubbyStick: hooked input interface");
}

static void* HookGetIface(IVRDriverContext* self, const char* ver, EVRInitError* err) {
    void* p = g_origGetIface(self, ver, err);
    if (p && ver && strncmp(ver, "IVRDriverInput_", 15) == 0) HookInput((IVRDriverInput*)p);
    if (p && ver && strcmp(ver, "IVRServerDriverHost_006") == 0) HookHost((IVRServerDriverHost*)p);
    return p;
}

static void UnhookAll() {
    for (int i = 0; i < g_inputHookCount; i++) {
        PatchSlot(g_inputHooks[i].vtbl, 2, (void*)g_inputHooks[i].create, nullptr);
        PatchSlot(g_inputHooks[i].vtbl, 3, (void*)g_inputHooks[i].update, nullptr);
    }
    g_inputHookCount = 0;
    if (g_ctxVtbl) { PatchSlot(g_ctxVtbl, 0, (void*)g_origGetIface, nullptr); g_ctxVtbl = nullptr; }
    if (g_hostVtbl) { PatchSlot(g_hostVtbl, 1, (void*)g_origPose, nullptr); g_hostVtbl = nullptr; }
}

// ---------- provider ----------
class Provider : public IServerTrackedDeviceProvider {
public:
    EVRInitError Init(IVRDriverContext* ctx) override {
        VR_INIT_SERVER_DRIVER_CONTEXT(ctx);
        g_map = CreateFileMappingW(INVALID_HANDLE_VALUE, nullptr, PAGE_READWRITE, 0, sizeof(SharedBlock), L"Local\\BubbyStickVR");
        if (!g_map) return VRInitError_Init_Internal;
        g_shared = (SharedBlock*)MapViewOfFile(g_map, FILE_MAP_ALL_ACCESS, 0, 0, sizeof(SharedBlock));
        if (!g_shared) { CloseHandle(g_map); g_map = nullptr; return VRInitError_Init_Internal; }
        memset(g_shared, 0, sizeof(SharedBlock));
        g_shared->magic = kMagic; g_shared->version = 1;

        wchar_t* appdata = nullptr;
        if (SUCCEEDED(SHGetKnownFolderPath(FOLDERID_RoamingAppData, 0, nullptr, &appdata))) {
            swprintf(g_cfgPath, MAX_PATH, L"%s\\BubbyStick\\vr_fix.cfg", appdata);
            CoTaskMemFree(appdata);
        }
        LoadConfig();

        // hook context so drivers loading after us get hooked input
        g_ctxVtbl = *(void***)ctx;
        PatchSlot(g_ctxVtbl, 0, (void*)&HookGetIface, (void**)&g_origGetIface);
        HookInput(VRDriverInput());
        HookHost(VRServerDriverHost());
        Log("BubbyStick driver ready");
        return VRInitError_None;
    }
    void Cleanup() override {
        UnhookAll();
        if (g_shared) { UnmapViewOfFile(g_shared); g_shared = nullptr; }
        if (g_map) { CloseHandle(g_map); g_map = nullptr; }
        VR_CLEANUP_SERVER_DRIVER_CONTEXT();
    }
    const char* const* GetInterfaceVersions() override { return k_InterfaceVersions; }
    void RunFrame() override {}
    bool ShouldBlockStandbyMode() override { return false; }
    void EnterStandby() override {}
    void LeaveStandby() override {}
};

static Provider g_provider;

extern "C" __declspec(dllexport) void* HmdDriverFactory(const char* name, int* ret) {
    if (strcmp(name, IServerTrackedDeviceProvider_Version) == 0) return &g_provider;
    if (ret) *ret = VRInitError_Init_InterfaceNotFound;
    return nullptr;
}

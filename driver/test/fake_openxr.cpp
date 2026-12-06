// Fake OpenXR loader + runtime for testing the BubbyStick XR layer without a headset.
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shlobj.h>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <string>
#define XR_NO_PROTOTYPES
#include "openxr/openxr.h"
#include "openxr/openxr_loader_negotiation.h"

static int g_fail = 0;
#define CHECK(c, ...) do { if (c) printf("  ok   " __VA_ARGS__); else { printf("  FAIL " __VA_ARGS__); g_fail++; } printf("\n"); } while (0)

// ---------- fake runtime ----------
static const char* g_paths[] = {"", "/user/hand/left", "/user/hand/right", "/user/hand/left/input/thumbstick",
                                "/user/hand/right/input/thumbstick", "/user/hand/right/input/thumbstick/click",
                                "/interaction_profiles/oculus/touch_controller", "/user/hand/left/input/grip/pose",
                                "/user/hand/right/input/grip/pose", "/user/hand/left/input/squeeze/value"};
static const int kPaths = sizeof g_paths / sizeof g_paths[0];
static char g_runtimeName[64] = "Oculus";
static XrVector2f g_state[8];
static const XrInstance kInst = (XrInstance)(uintptr_t)0x1234;

static XrResult XRAPI_CALL F_StringToPath(XrInstance, const char* s, XrPath* p) {
    for (int i = 1; i < kPaths; i++) if (!strcmp(s, g_paths[i])) { *p = i; return XR_SUCCESS; }
    return XR_ERROR_PATH_INVALID;
}
static XrResult XRAPI_CALL F_PathToString(XrInstance, XrPath p, uint32_t cap, uint32_t* n, char* buf) {
    if (p == 0 || p >= (XrPath)kPaths) return XR_ERROR_PATH_INVALID;
    *n = (uint32_t)strlen(g_paths[p]) + 1;
    if (cap) strncpy_s(buf, cap, g_paths[p], _TRUNCATE);
    return XR_SUCCESS;
}
static XrResult XRAPI_CALL F_Suggest(XrInstance, const XrInteractionProfileSuggestedBinding*) { return XR_SUCCESS; }
static XrResult XRAPI_CALL F_Vec2(XrSession, const XrActionStateGetInfo* i, XrActionStateVector2f* st) {
    st->isActive = XR_TRUE;
    st->currentState = g_state[(uintptr_t)i->action & 7];
    return XR_SUCCESS;
}
static XrResult XRAPI_CALL F_Destroy(XrInstance) { return XR_SUCCESS; }

// simulated body: spaces 100 LOCAL, 101 VIEW(head), 201/202 hands
struct Pose { float x, y, z, qw, qx, qy, qz; };
static Pose g_head{0, 1.6f, 0, 1, 0, 0, 0}, g_handL{-0.2f, 1.0f, -0.2f, 1, 0, 0, 0}, g_handR{0.2f, 1.0f, -0.2f, 1, 0, 0, 0};
static XrTime g_now = 1000000000LL;
static float g_squeeze = 0;
static int g_refSpaces = 0;
static XrResult XRAPI_CALL F_WaitFrame(XrSession, const XrFrameWaitInfo*, XrFrameState* fs) { fs->predictedDisplayTime = g_now; return XR_SUCCESS; }
static XrResult XRAPI_CALL F_CreateRef(XrSession, const XrReferenceSpaceCreateInfo* ci, XrSpace* sp) {
    g_refSpaces++;
    *sp = (XrSpace)(uintptr_t)(ci->referenceSpaceType == XR_REFERENCE_SPACE_TYPE_VIEW ? 101 : 100);
    return XR_SUCCESS;
}
static XrResult XRAPI_CALL F_CreateActionSpace(XrSession, const XrActionSpaceCreateInfo* ci, XrSpace* sp) {
    *sp = (XrSpace)(uintptr_t)(200 + (uintptr_t)ci->action - 4); // action 5 -> 201, 6 -> 202
    return XR_SUCCESS;
}
static XrResult XRAPI_CALL F_Locate(XrSpace sp, XrSpace base, XrTime, XrSpaceLocation* loc) {
    if ((uintptr_t)base != 100) return XR_ERROR_HANDLE_INVALID;
    uintptr_t id = (uintptr_t)sp;
    const Pose* p = id == 101 ? &g_head : id == 201 ? &g_handL : id == 202 ? &g_handR : nullptr;
    if (!p) return XR_ERROR_HANDLE_INVALID;
    loc->locationFlags = XR_SPACE_LOCATION_POSITION_VALID_BIT | XR_SPACE_LOCATION_ORIENTATION_VALID_BIT;
    loc->pose.position = {p->x, p->y, p->z};
    loc->pose.orientation = {p->qx, p->qy, p->qz, p->qw};
    return XR_SUCCESS;
}
static XrResult XRAPI_CALL F_DestroySpace(XrSpace) { return XR_SUCCESS; }
static XrResult XRAPI_CALL F_DestroySession(XrSession) { return XR_SUCCESS; }
static XrResult XRAPI_CALL F_Float(XrSession, const XrActionStateGetInfo*, XrActionStateFloat* st) { st->isActive = XR_TRUE; st->currentState = g_squeeze; return XR_SUCCESS; }
static XrResult XRAPI_CALL F_Props(XrInstance, XrInstanceProperties* p) { strcpy_s(p->runtimeName, g_runtimeName); return XR_SUCCESS; }
static XrResult XRAPI_CALL F_Gipa(XrInstance, const char* n, PFN_xrVoidFunction* f) {
    struct { const char* n; PFN_xrVoidFunction f; } t[] = {
        {"xrStringToPath", (PFN_xrVoidFunction)F_StringToPath}, {"xrPathToString", (PFN_xrVoidFunction)F_PathToString},
        {"xrSuggestInteractionProfileBindings", (PFN_xrVoidFunction)F_Suggest}, {"xrGetActionStateVector2f", (PFN_xrVoidFunction)F_Vec2},
        {"xrDestroyInstance", (PFN_xrVoidFunction)F_Destroy}, {"xrGetInstanceProperties", (PFN_xrVoidFunction)F_Props},
        {"xrWaitFrame", (PFN_xrVoidFunction)F_WaitFrame}, {"xrCreateReferenceSpace", (PFN_xrVoidFunction)F_CreateRef},
        {"xrCreateActionSpace", (PFN_xrVoidFunction)F_CreateActionSpace}, {"xrLocateSpace", (PFN_xrVoidFunction)F_Locate},
        {"xrDestroySpace", (PFN_xrVoidFunction)F_DestroySpace}, {"xrDestroySession", (PFN_xrVoidFunction)F_DestroySession},
        {"xrGetActionStateFloat", (PFN_xrVoidFunction)F_Float}};
    for (auto& e : t) if (!strcmp(n, e.n)) { *f = e.f; return XR_SUCCESS; }
    *f = nullptr;
    return XR_ERROR_FUNCTION_UNSUPPORTED;
}
static XrResult XRAPI_CALL F_Create(const XrInstanceCreateInfo*, const XrApiLayerCreateInfo* li, XrInstance* inst) {
    if (li->nextInfo != nullptr) return XR_ERROR_INITIALIZATION_FAILED; // layer must strip itself
    *inst = kInst;
    return XR_SUCCESS;
}

// ---------- layer access ----------
static PFN_xrGetInstanceProcAddr g_gipa;
static PFN_xrCreateApiLayerInstance g_create;
template <class T> static T Fn(const char* n) { PFN_xrVoidFunction f = nullptr; g_gipa(kInst, n, &f); return (T)f; }

static XrVector2f Get(XrAction a, XrPath sub, float x, float y) {
    g_state[(uintptr_t)a & 7] = {x, y};
    XrActionStateGetInfo gi{XR_TYPE_ACTION_STATE_GET_INFO};
    gi.action = a; gi.subactionPath = sub;
    XrActionStateVector2f st{XR_TYPE_ACTION_STATE_VECTOR2F};
    Fn<PFN_xrGetActionStateVector2f>("xrGetActionStateVector2f")((XrSession)(uintptr_t)1, &gi, &st);
    return st.currentState;
}

static bool Create() {
    XrApiLayerNextInfo next{XR_LOADER_INTERFACE_STRUCT_API_LAYER_NEXT_INFO, XR_API_LAYER_NEXT_INFO_STRUCT_VERSION, sizeof(XrApiLayerNextInfo)};
    strcpy_s(next.layerName, "XR_APILAYER_BUBBYSTICK_drift_fix");
    next.nextGetInstanceProcAddr = F_Gipa;
    next.nextCreateApiLayerInstance = F_Create;
    XrApiLayerCreateInfo li{XR_LOADER_INTERFACE_STRUCT_API_LAYER_CREATE_INFO, XR_API_LAYER_CREATE_INFO_STRUCT_VERSION, sizeof(XrApiLayerCreateInfo)};
    li.nextInfo = &next;
    XrInstanceCreateInfo ci{XR_TYPE_INSTANCE_CREATE_INFO};
    strcpy_s(ci.applicationInfo.applicationName, "FakeGame");
    XrInstance inst = XR_NULL_HANDLE;
    return g_create(&ci, &li, &inst) == XR_SUCCESS && inst == kInst;
}

static void WriteCfg(const std::wstring& path, const char* body) {
    FILE* f = _wfopen(path.c_str(), L"w"); fputs(body, f); fclose(f);
}

int main(int argc, char** argv) {
    setvbuf(stdout, nullptr, _IONBF, 0);
    if (argc < 2) { printf("usage: fake_openxr <layer dll>\n"); return 2; }
    wchar_t* ad = nullptr; SHGetKnownFolderPath(FOLDERID_RoamingAppData, 0, nullptr, &ad);
    std::wstring dir = std::wstring(ad) + L"\\BubbyStick"; CoTaskMemFree(ad);
    CreateDirectoryW(dir.c_str(), nullptr);
    std::wstring cfg = dir + L"\\vr_fix.cfg", bak = dir + L"\\vr_fix.cfg.xrtestbak";
    bool hadCfg = MoveFileExW(cfg.c_str(), bak.c_str(), MOVEFILE_REPLACE_EXISTING) != 0;
    // left forward only, right normal deadzone; stick line must be ignored by layer
    WriteCfg(cfg, "enabled 1\nstick SERIAL_X 0.5 0 0.5 1 0 0 0\nhand 1 0 0 0.2 1 1 0 0\nhand 2 0 0 0.1 1 0 0 0\n");

    HMODULE m = LoadLibraryA(argv[1]);
    CHECK(m != nullptr, "load layer dll");
    if (!m) return 1;
    auto neg = (PFN_xrNegotiateLoaderApiLayerInterface)GetProcAddress(m, "xrNegotiateLoaderApiLayerInterface");
    CHECK(neg != nullptr, "negotiate export");
    XrNegotiateLoaderInfo li{XR_LOADER_INTERFACE_STRUCT_LOADER_INFO, XR_LOADER_INFO_STRUCT_VERSION, sizeof li, 1, 1, XR_MAKE_VERSION(1, 0, 0), XR_CURRENT_API_VERSION};
    XrNegotiateApiLayerRequest rq{XR_LOADER_INTERFACE_STRUCT_API_LAYER_REQUEST, XR_API_LAYER_INFO_STRUCT_VERSION, sizeof rq};
    CHECK(neg(&li, "XR_APILAYER_BUBBYSTICK_drift_fix", &rq) == XR_SUCCESS && rq.getInstanceProcAddr && rq.createApiLayerInstance, "negotiate ok");
    CHECK(neg(&li, "OTHER_LAYER", &rq) != XR_SUCCESS, "wrong layer name rejected");
    g_gipa = rq.getInstanceProcAddr;
    g_create = rq.createApiLayerInstance;
    CHECK(Create(), "create instance through layer (layer strips itself)");

    // game suggests bindings
    XrAction aL = (XrAction)(uintptr_t)1, aR = (XrAction)(uintptr_t)2, aClick = (XrAction)(uintptr_t)3, aOther = (XrAction)(uintptr_t)4;
    XrActionSuggestedBinding b[] = {{aL, 3}, {aR, 4}, {aClick, 5}};
    XrInteractionProfileSuggestedBinding sb{XR_TYPE_INTERACTION_PROFILE_SUGGESTED_BINDING};
    sb.interactionProfile = 6; sb.countSuggestedBindings = 3; sb.suggestedBindings = b;
    CHECK(Fn<PFN_xrSuggestInteractionProfileBindings>("xrSuggestInteractionProfileBindings")(kInst, &sb) == XR_SUCCESS, "suggest bindings passes on");

    XrVector2f v = Get(aL, 0, 0.0f, -1.0f);
    CHECK(v.x == 0 && v.y == 0, "left forward only: back drift blocked (%.3f %.3f)", v.x, v.y);
    v = Get(aL, 0, 0.6f, 1.0f);
    CHECK(v.x == 0 && fabsf(v.y - 1) < 1e-5f, "left forward only: forward full, side dropped (%.3f %.3f)", v.x, v.y);
    v = Get(aR, 0, 0.05f, 0.05f);
    CHECK(v.x == 0 && v.y == 0, "right deadzone removes small drift");
    v = Get(aR, 0, 1.0f, 0.0f);
    CHECK(fabsf(v.x - 1) < 1e-5f, "right full push = 1 (%.3f)", v.x);
    v = Get(aClick, 0, 0.05f, 0.0f);
    CHECK(fabsf(v.x - 0.05f) < 1e-6f, "non-thumbstick binding untouched");
    v = Get(aOther, 0, 0.05f, 0.0f);
    CHECK(fabsf(v.x - 0.05f) < 1e-6f, "unbound action untouched");
    v = Get(aR, 1 /* left subaction on right-only action */, 0.05f, 0.0f);
    CHECK(fabsf(v.x - 0.05f) < 1e-6f, "subaction for other hand untouched");

    // config reload + master switch
    WriteCfg(cfg, "enabled 0\nhand 1 0 0 0.2 1 1 0 0\n");
    Sleep(1100);
    v = Get(aL, 0, 0.0f, -1.0f);
    CHECK(fabsf(v.y + 1) < 1e-6f, "enabled 0 = passthrough (%.3f)", v.y);
    WriteCfg(cfg, "enabled 1\nhand 1 nan x\nhand 7 0 0 .1 1\nhand 2 5 5 5 5\n");
    Sleep(1100);
    v = Get(aL, 0, 0.0f, -1.0f);
    CHECK(fabsf(v.y + 1) < 1e-6f, "bad config lines ignored");

    // speed + no growth: 2M calls
    WriteCfg(cfg, "enabled 1\nhand 1 0 0 0.2 1 3 -1.57 0.6\n");
    Sleep(1100);
    LARGE_INTEGER f0, t0, t1; QueryPerformanceFrequency(&f0); QueryPerformanceCounter(&t0);
    for (int i = 0; i < 2000000; i++) Get(aL, 0, sinf(i * 0.01f), cosf(i * 0.01f));
    QueryPerformanceCounter(&t1);
    double ns = (t1.QuadPart - t0.QuadPart) * 1e9 / f0.QuadPart / 2000000;
    CHECK(ns < 2000, "per-call cost %.0f ns (games call ~2x per frame)", ns);
    v = Get(aL, 0, 0.0f, -0.9f);
    CHECK(v.x == 0 && v.y == 0, "block drift side via layer");

    // ---------- walk mode ----------
    {
        XrAction aGripL = (XrAction)(uintptr_t)5, aGripR = (XrAction)(uintptr_t)6, aSqL = (XrAction)(uintptr_t)7;
        XrActionSuggestedBinding wb[] = {{aL, 3}, {aR, 4}, {aGripL, 7}, {aGripR, 8}, {aSqL, 9}};
        XrInteractionProfileSuggestedBinding wsb{XR_TYPE_INTERACTION_PROFILE_SUGGESTED_BINDING};
        wsb.interactionProfile = 6; wsb.countSuggestedBindings = 5; wsb.suggestedBindings = wb;
        Fn<PFN_xrSuggestInteractionProfileBindings>("xrSuggestInteractionProfileBindings")(kInst, &wsb);
        XrSession sess = (XrSession)(uintptr_t)1;
        XrActionSpaceCreateInfo asi{XR_TYPE_ACTION_SPACE_CREATE_INFO};
        asi.poseInActionSpace.orientation.w = 1;
        XrSpace sp;
        asi.action = aGripL; Fn<PFN_xrCreateActionSpace>("xrCreateActionSpace")(sess, &asi, &sp);
        asi.action = aGripR; Fn<PFN_xrCreateActionSpace>("xrCreateActionSpace")(sess, &asi, &sp);
        auto waitF = Fn<PFN_xrWaitFrame>("xrWaitFrame");
        auto getF = Fn<PFN_xrGetActionStateFloat>("xrGetActionStateFloat");
        // simulate N frames at 90 Hz; swingL/swingR = arm amplitude (m), bob = head bob amplitude (m)
        float tailMin = 0, tailMax = 0;
        auto sim = [&](float secs, float swingL, float swingR, float bob, XrVector2f& out) {
            int n = (int)(secs * 90);
            float maxY = 0;
            for (int i = 0; i < n; i++) {
                g_now += 11111111;
                double t = g_now * 1e-9;
                float ph = (float)(t * 2 * 3.14159265 * 1.6); // 1.6 swings per second
                g_handL.z = -0.2f - swingL * sinf(ph); g_handL.y = 1.0f + 0.5f * swingL * sinf(ph);
                g_handR.z = -0.2f + swingR * sinf(ph); g_handR.y = 1.0f - 0.5f * swingR * sinf(ph);
                g_head.y = 1.6f + bob * fabsf(sinf(ph * 1.5f));
                XrFrameState fs{XR_TYPE_FRAME_STATE};
                waitF(sess, nullptr, &fs);
                XrActionStateGetInfo gi{XR_TYPE_ACTION_STATE_GET_INFO}; gi.action = aSqL;
                XrActionStateFloat fst{XR_TYPE_ACTION_STATE_FLOAT};
                getF(sess, &gi, &fst);
                out = Get(aL, 0, 0, 0);
                if (out.y > maxY) maxY = out.y;
                if (i == n - 90) tailMin = tailMax = out.y;
                if (i > n - 90) { tailMin = fminf(tailMin, out.y); tailMax = fmaxf(tailMax, out.y); }
            }
            return maxY;
        };
        XrVector2f w{};
        WriteCfg(cfg, "enabled 1\nwalk 1 0 0 0 1.0 1.0\n");
        Sleep(1100);
        float m = sim(0.5f, 0, 0, 0, w);
        CHECK(m == 0, "walk: standing still = no movement (%.3f)", m);
        sim(2.0f, 0.25f, 0.25f, 0, w);
        CHECK(w.y > 0.4f && w.y < 0.95f && fabsf(w.x) < 0.05f, "walk: swinging arms walks forward (%.2f %.2f)", w.x, w.y);
        CHECK(tailMax - tailMin < 0.1f, "walk: steady swing = steady speed, no pulsing (%.2f..%.2f)", tailMin, tailMax);
        sim(2.0f, 0.45f, 0.45f, 0, w);
        float fast = w.y;
        CHECK(fast > 0.95f && fast > w.y - 1, "walk: faster swing = run (%.2f)", fast);
        m = sim(1.2f, 0, 0, 0, w);
        CHECK(w.y == 0, "walk: stop swinging = stop (%.3f)", w.y);
        m = sim(2.0f, 0, 0.45f, 0, w);
        CHECK(m == 0, "walk: one arm only (sword swing / punch) never walks (%.3f)", m);
        m = sim(2.0f, 0.45f, -0.45f, 0, w);
        CHECK(m == 0, "walk: both hands together (two-hand swing, rowing) never walks (%.3f)", m);
        XrVector2f r = Get(aR, 0, 0.5f, 0.0f);
        CHECK(fabsf(r.x - 0.5f / 0.9f * 0.9f) < 0.2f && r.y == 0, "walk: right stick untouched by walk");
        // hands point right, direction = hands -> walks right (relative to head)
        WriteCfg(cfg, "enabled 1\nwalk 1 0 0 1 1.0 1.0\n");
        Sleep(1100);
        const float s45 = 0.70710678f; // yaw -90 deg about Y: forward(-Z) -> +X
        g_handL.qw = g_handR.qw = s45; g_handL.qy = g_handR.qy = -s45;
        sim(2.0f, 0.25f, 0.25f, 0, w);
        CHECK(w.x > 0.4f && fabsf(w.y) < 0.15f, "walk: direction follows hands (%.2f %.2f)", w.x, w.y);
        g_handL.qw = g_handR.qw = 1; g_handL.qy = g_handR.qy = 0;
        sim(1.5f, 0, 0, 0, w);
        // run in place: head bobs
        WriteCfg(cfg, "enabled 1\nwalk 1 1 0 0 1.0 1.0\n");
        Sleep(1100);
        sim(2.0f, 0, 0, 0.05f, w);
        CHECK(w.y > 0.3f, "walk: running in place (head bob) walks (%.2f)", w.y);
        sim(1.5f, 0, 0, 0, w);
        CHECK(w.y == 0, "walk: head still = stop (%.3f)", w.y);
        // duck once (dodge in a fight): head drops 30 cm and comes back slowly
        {
            float maxDuck = 0;
            for (int i = 0; i < 135; i++) {
                g_now += 11111111;
                g_head.y = 1.6f - 0.3f * sinf(3.14159265f * i / 135.0f);
                XrFrameState fs{XR_TYPE_FRAME_STATE}; waitF(sess, nullptr, &fs);
                maxDuck = fmaxf(maxDuck, Get(aL, 0, 0, 0).y);
            }
            g_head.y = 1.6f;
            CHECK(maxDuck == 0, "walk: ducking / dodging once never walks (%.3f)", maxDuck);
        }
        // hold grip activation
        WriteCfg(cfg, "enabled 1\nwalk 1 0 1 0 1.0 1.0\n");
        Sleep(1100);
        g_squeeze = 0;
        m = sim(2.0f, 0.3f, 0.3f, 0, w);
        CHECK(m == 0, "walk: hold-grip mode, grip open = no walk (%.3f)", m);
        g_squeeze = 1;
        sim(2.0f, 0.3f, 0.3f, 0, w);
        CHECK(w.y > 0.4f, "walk: grip held = walks (%.2f)", w.y);
        g_squeeze = 0;
        // max speed cap + walk off
        WriteCfg(cfg, "enabled 1\nwalk 1 0 0 0 3.0 0.5\n");
        Sleep(1100);
        sim(2.0f, 0.45f, 0.45f, 0, w);
        CHECK(w.y <= 0.501f && w.y > 0.4f, "walk: max speed setting caps output (%.2f)", w.y);
        WriteCfg(cfg, "enabled 1\nwalk 0 0 0 0 1.0 1.0\n");
        Sleep(1100);
        m = sim(1.0f, 0.45f, 0.45f, 0, w);
        CHECK(m == 0, "walk: off = nothing");
        CHECK(g_refSpaces == 2, "walk: layer made its 2 helper spaces once (%d)", g_refSpaces);
        // big frame gap (headset off / game paused) must not jump
        WriteCfg(cfg, "enabled 1\nwalk 1 0 0 0 1.0 1.0\n");
        Sleep(1100);
        g_now += 5000000000LL;
        g_handL.z = 3.0f;
        XrFrameState fs{XR_TYPE_FRAME_STATE}; waitF(sess, nullptr, &fs);
        w = Get(aL, 0, 0, 0);
        CHECK(w.y == 0 && w.x == 0, "walk: pause / tracking jump ignored");
        g_handL.z = -0.2f;
        Fn<PFN_xrDestroySession>("xrDestroySession")(sess);
    }

    // SteamVR runtime: layer must not double-fix
    Fn<PFN_xrDestroyInstance>("xrDestroyInstance")(kInst);
    strcpy_s(g_runtimeName, "SteamVR/OpenXR");
    CHECK(Create(), "create under SteamVR runtime");
    Fn<PFN_xrSuggestInteractionProfileBindings>("xrSuggestInteractionProfileBindings")(kInst, &sb);
    v = Get(aL, 0, 0.0f, -0.9f);
    CHECK(fabsf(v.y + 0.9f) < 1e-6f, "SteamVR runtime = passthrough (driver fixes there)");

    DeleteFileW(cfg.c_str());
    if (hadCfg) MoveFileExW(bak.c_str(), cfg.c_str(), MOVEFILE_REPLACE_EXISTING);
    printf(g_fail ? "\n%d FAILED\n" : "\nALL PASSED\n", g_fail);
    return g_fail ? 1 : 0;
}

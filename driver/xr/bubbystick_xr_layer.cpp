// BubbyStick OpenXR API layer.
// Loads into every OpenXR game (implicit layer). On non-SteamVR runtimes
// (Meta / Oculus) it fixes thumbstick drift with the same fix the SteamVR
// driver uses. Under SteamVR it does nothing (driver already fixes sticks).
//
// How: remember which actions games bind to /user/hand/*/input/thumbstick,
// then correct xrGetActionStateVector2f results for those actions.
// Config: %APPDATA%\BubbyStick\vr_fix.cfg lines "hand <1|2> cx cy dz outer mode angle width".
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shlobj.h>
#include <cstdio>
#include <cstring>
#include <mutex>
#define XR_NO_PROTOTYPES
#include "openxr/openxr.h"
#include "openxr/openxr_loader_negotiation.h"
#include "../src/fix_common.h"
#include "../src/walk_common.h"

static const char* kLayerName = "XR_APILAYER_BUBBYSTICK_drift_fix";

// ---------- next layer / runtime ----------
static PFN_xrGetInstanceProcAddr g_nextGipa = nullptr;
static PFN_xrSuggestInteractionProfileBindings g_nextSuggest = nullptr;
static PFN_xrGetActionStateVector2f g_nextVec2 = nullptr;
static PFN_xrDestroyInstance g_nextDestroy = nullptr;
static PFN_xrPathToString g_pathToString = nullptr;
static PFN_xrStringToPath g_stringToPath = nullptr;
static PFN_xrWaitFrame g_nextWaitFrame = nullptr;
static PFN_xrCreateActionSpace g_nextCreateActionSpace = nullptr;
static PFN_xrGetActionStateFloat g_nextFloat = nullptr;
static PFN_xrDestroySession g_nextDestroySession = nullptr;
static PFN_xrLocateSpace g_locate = nullptr;
static PFN_xrCreateReferenceSpace g_createRefSpace = nullptr;
static PFN_xrDestroySpace g_destroySpace = nullptr;
static XrInstance g_instance = XR_NULL_HANDLE;
static bool g_passthrough = false; // SteamVR runtime: driver does the fix
static XrPath g_left = XR_NULL_PATH, g_right = XR_NULL_PATH;

// ---------- tracked actions (fixed size, no growth) ----------
enum Kind { K_STICK = 0, K_POSE, K_SQUEEZE, K_COUNT };
struct StickAction { XrAction action; int hands; }; // bit0 left, bit1 right
static StickAction g_acts[K_COUNT][64];
static int g_actCount[K_COUNT] = {};
#define g_actions g_acts[K_STICK]
#define g_actionCount g_actCount[K_STICK]

// ---------- walk mode ----------
static WalkCfg g_walk;
static Walker g_walker;
static XrSession g_session = XR_NULL_HANDLE;
static XrSpace g_local = XR_NULL_HANDLE, g_view = XR_NULL_HANDLE;
static XrSpace g_handSpace[2] = {XR_NULL_HANDLE, XR_NULL_HANDLE};
static XrTime g_frameTime = 0, g_walkTime = 0;
static float g_walkX = 0, g_walkY = 0;
static float g_grip[2] = {0, 0};
static bool g_walkLogged = false;
static std::mutex g_lock;

// ---------- config ----------
static StickFix g_fix[3];          // [1] left, [2] right
static bool g_enabled = true;
static wchar_t g_cfgPath[MAX_PATH] = {};
static FILETIME g_cfgTime = {};
static ULONGLONG g_nextCfgCheck = 0;
static FILE* g_log = nullptr;

static void Log(const char* fmt, ...) {
    if (!g_log) return;
    va_list a; va_start(a, fmt); vfprintf(g_log, fmt, a); va_end(a);
    fputc('\n', g_log); fflush(g_log);
}

static void OpenLog() {
    if (g_log) return;
    PWSTR local = nullptr;
    if (SUCCEEDED(SHGetKnownFolderPath(FOLDERID_LocalAppData, 0, nullptr, &local))) {
        wchar_t p[MAX_PATH];
        swprintf(p, MAX_PATH, L"%s\\BubbyStick", local);
        CreateDirectoryW(p, nullptr);
        wcscat_s(p, L"\\xr_layer.log");
        g_log = _wfopen(p, L"w"); // fresh each game start: stays tiny
        CoTaskMemFree(local);
    }
}

static void LoadConfig() {
    StickFix f[3] = {};
    bool en = true;
    WalkCfg w{};
    FILE* fp = _wfopen(g_cfgPath, L"r");
    if (fp) {
        char line[256];
        while (fgets(line, sizeof line, fp)) {
            int v, hand;
            StickFix e{};
            if (sscanf(line, "enabled %d", &v) == 1) en = v != 0;
            else if (ParseWalk(line, w)) {}
            else if (sscanf(line, "hand %d %f %f %f %f %d %f %f", &hand, &e.cx, &e.cy, &e.dz, &e.outer, &e.mode, &e.angle, &e.width) >= 5 &&
                     (hand == 1 || hand == 2) && SanitizeFix(e)) {
                e.on = true;
                f[hand] = e;
            }
        }
        fclose(fp);
    }
    std::lock_guard<std::mutex> g(g_lock);
    g_enabled = en;
    g_fix[1] = f[1];
    g_fix[2] = f[2];
    g_walk = w;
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
    Log("config: enabled=%d left=%d(mode %d) right=%d(mode %d) walk=%d(method %d act %d)", g_enabled, g_fix[1].on, g_fix[1].mode, g_fix[2].on,
        g_fix[2].mode, g_walk.on, g_walk.method, g_walk.activation);
}

// ---------- hooks ----------
static XrResult XRAPI_CALL Hook_SuggestBindings(XrInstance inst, const XrInteractionProfileSuggestedBinding* s) {
    if (s && g_pathToString) {
        char prof[XR_MAX_PATH_LENGTH] = {};
        uint32_t n = 0;
        g_pathToString(inst, s->interactionProfile, sizeof prof, &n, prof);
        int found = 0;
        for (uint32_t i = 0; i < s->countSuggestedBindings; i++) {
            char p[XR_MAX_PATH_LENGTH] = {};
            if (g_pathToString(inst, s->suggestedBindings[i].binding, sizeof p, &n, p) != XR_SUCCESS) continue;
            size_t len = strlen(p);
            auto ends = [&](const char* t) { size_t tl = strlen(t); return len >= tl && strcmp(p + len - tl, t) == 0; };
            int kind = ends("/input/thumbstick") ? K_STICK // vec2 only (not /x /y /click /touch)
                     : (ends("/input/grip/pose") || ends("/input/aim/pose")) ? K_POSE
                     : (ends("/input/squeeze/value") || ends("/input/squeeze")) ? K_SQUEEZE : -1;
            if (kind < 0) continue;
            int hand = strncmp(p, "/user/hand/left", 15) == 0 ? 1 : strncmp(p, "/user/hand/right", 16) == 0 ? 2 : 0;
            if (!hand) continue;
            std::lock_guard<std::mutex> g(g_lock);
            XrAction a = s->suggestedBindings[i].action;
            StickAction* arr = g_acts[kind];
            int& cnt = g_actCount[kind];
            int k = 0;
            while (k < cnt && arr[k].action != a) k++;
            if (k == cnt) {
                if (cnt >= 64) continue;
                arr[cnt++] = {a, 0};
            }
            arr[k].hands |= 1 << (hand - 1);
            if (kind == K_STICK) found++;
        }
        if (found) Log("profile %s: %d thumbstick bindings", prof, found);
    }
    return g_nextSuggest(inst, s);
}

static int HandsOf(int kind, XrAction a) {
    for (int k = 0; k < g_actCount[kind]; k++)
        if (g_acts[kind][k].action == a) return g_acts[kind][k].hands;
    return 0;
}

static int ResolveHand(int hands, XrPath sub) {
    int hand = sub == g_left ? 1 : sub == g_right ? 2 : 0;
    if (!hand) hand = (hands & 1) ? 1 : 2;
    return (hands & (1 << (hand - 1))) ? hand : 0;
}

static bool Locate(XrSpace sp, XrTime t, V3& p, Quat& q) {
    if (!sp || !g_local || !g_locate) return false;
    XrSpaceLocation loc{XR_TYPE_SPACE_LOCATION};
    if (g_locate(sp, g_local, t, &loc) != XR_SUCCESS) return false;
    const XrSpaceLocationFlags need = XR_SPACE_LOCATION_POSITION_VALID_BIT | XR_SPACE_LOCATION_ORIENTATION_VALID_BIT;
    if ((loc.locationFlags & need) != need) return false;
    p = {loc.pose.position.x, loc.pose.position.y, loc.pose.position.z};
    q = {loc.pose.orientation.w, loc.pose.orientation.x, loc.pose.orientation.y, loc.pose.orientation.z};
    return true;
}

// once per frame: where are head + hands, how fast is the player "walking"
static void UpdateWalk(XrSession session, const WalkCfg& w) {
    if (!w.on || !g_frameTime || g_frameTime == g_walkTime) return;
    g_walkTime = g_frameTime;
    if (session != g_session || !g_local) {
        if (g_local && g_destroySpace) { g_destroySpace(g_local); g_destroySpace(g_view); }
        g_local = g_view = XR_NULL_HANDLE;
        g_session = session;
        XrReferenceSpaceCreateInfo ci{XR_TYPE_REFERENCE_SPACE_CREATE_INFO};
        ci.poseInReferenceSpace.orientation.w = 1;
        ci.referenceSpaceType = XR_REFERENCE_SPACE_TYPE_LOCAL;
        if (!g_createRefSpace || g_createRefSpace(session, &ci, &g_local) != XR_SUCCESS) { g_local = XR_NULL_HANDLE; return; }
        ci.referenceSpaceType = XR_REFERENCE_SPACE_TYPE_VIEW;
        if (g_createRefSpace(session, &ci, &g_view) != XR_SUCCESS) { g_view = XR_NULL_HANDLE; return; }
    }
    WalkInput in;
    in.t = g_frameTime * 1e-9;
    in.haveHead = Locate(g_view, g_frameTime, in.head, in.headRot);
    in.haveHands = Locate(g_handSpace[0], g_frameTime, in.hand[0], in.handRot[0]) && Locate(g_handSpace[1], g_frameTime, in.hand[1], in.handRot[1]);
    in.grip[0] = g_grip[0]; in.grip[1] = g_grip[1];
    g_walker.Update(w, in, g_walkX, g_walkY);
    if (!g_walkLogged) {
        g_walkLogged = true;
        Log("walk: head=%d hands=%d (hand spaces %p %p)", in.haveHead, in.haveHands, (void*)g_handSpace[0], (void*)g_handSpace[1]);
    }
}

static XrResult XRAPI_CALL Hook_WaitFrame(XrSession s, const XrFrameWaitInfo* wi, XrFrameState* fs) {
    XrResult r = g_nextWaitFrame(s, wi, fs);
    if (r == XR_SUCCESS && fs) g_frameTime = fs->predictedDisplayTime;
    return r;
}

static XrResult XRAPI_CALL Hook_CreateActionSpace(XrSession s, const XrActionSpaceCreateInfo* ci, XrSpace* sp) {
    XrResult r = g_nextCreateActionSpace(s, ci, sp);
    if (r == XR_SUCCESS && ci && sp) {
        std::lock_guard<std::mutex> g(g_lock);
        int hand = ResolveHand(HandsOf(K_POSE, ci->action), ci->subactionPath);
        if (hand && !g_handSpace[hand - 1]) g_handSpace[hand - 1] = *sp;
    }
    return r;
}

static XrResult XRAPI_CALL Hook_GetFloat(XrSession s, const XrActionStateGetInfo* info, XrActionStateFloat* st) {
    XrResult r = g_nextFloat(s, info, st);
    if (r == XR_SUCCESS && info && st && st->isActive) {
        std::lock_guard<std::mutex> g(g_lock);
        int hand = ResolveHand(HandsOf(K_SQUEEZE, info->action), info->subactionPath);
        if (hand) g_grip[hand - 1] = st->currentState;
    }
    return r;
}

static XrResult XRAPI_CALL Hook_DestroySession(XrSession s) {
    {
        std::lock_guard<std::mutex> g(g_lock);
        if (s == g_session) {
            g_local = g_view = XR_NULL_HANDLE; // runtime frees spaces with session
            g_session = XR_NULL_HANDLE;
        }
        g_handSpace[0] = g_handSpace[1] = XR_NULL_HANDLE;
        g_walker.Reset();
        g_walkX = g_walkY = 0;
    }
    return g_nextDestroySession(s);
}

static XrResult XRAPI_CALL Hook_GetVec2(XrSession session, const XrActionStateGetInfo* info, XrActionStateVector2f* st) {
    XrResult r = g_nextVec2(session, info, st);
    if (r != XR_SUCCESS || g_passthrough || !info || !st || !st->isActive) return r;
    MaybeReloadConfig();
    std::lock_guard<std::mutex> g(g_lock);
    if (!g_enabled) return r;
    int hand = ResolveHand(HandsOf(K_STICK, info->action), info->subactionPath);
    if (!hand) return r;
    const StickFix& fix = g_fix[hand];
    float x = st->currentState.x, y = st->currentState.y;
    if (fix.on) Correct(fix, x, y, x, y);
    if (hand == 1 && g_walk.on) {
        UpdateWalk(session, g_walk);
        AddWalk(x, y, g_walkX, g_walkY);
    }
    st->currentState.x = x;
    st->currentState.y = y;
    return r;
}

static XrResult XRAPI_CALL Hook_DestroyInstance(XrInstance inst) {
    {
        std::lock_guard<std::mutex> g(g_lock);
        for (int k = 0; k < K_COUNT; k++) g_actCount[k] = 0;
        g_handSpace[0] = g_handSpace[1] = XR_NULL_HANDLE;
        g_local = g_view = XR_NULL_HANDLE;
        g_session = XR_NULL_HANDLE;
        g_walker.Reset();
    }
    Log("instance destroyed");
    if (inst == g_instance) g_instance = XR_NULL_HANDLE;
    return g_nextDestroy(inst);
}

static XrResult XRAPI_CALL Layer_GetInstanceProcAddr(XrInstance inst, const char* name, PFN_xrVoidFunction* fn) {
    if (!name || !fn) return XR_ERROR_VALIDATION_FAILURE;
    if (!strcmp(name, "xrGetInstanceProcAddr")) { *fn = (PFN_xrVoidFunction)Layer_GetInstanceProcAddr; return XR_SUCCESS; }
    if (inst != XR_NULL_HANDLE && g_nextGipa) {
        if (!strcmp(name, "xrSuggestInteractionProfileBindings") && g_nextSuggest) { *fn = (PFN_xrVoidFunction)Hook_SuggestBindings; return XR_SUCCESS; }
        if (!strcmp(name, "xrGetActionStateVector2f") && g_nextVec2) { *fn = (PFN_xrVoidFunction)Hook_GetVec2; return XR_SUCCESS; }
        if (!strcmp(name, "xrDestroyInstance") && g_nextDestroy) { *fn = (PFN_xrVoidFunction)Hook_DestroyInstance; return XR_SUCCESS; }
        if (!g_passthrough) {
            if (!strcmp(name, "xrWaitFrame") && g_nextWaitFrame) { *fn = (PFN_xrVoidFunction)Hook_WaitFrame; return XR_SUCCESS; }
            if (!strcmp(name, "xrCreateActionSpace") && g_nextCreateActionSpace) { *fn = (PFN_xrVoidFunction)Hook_CreateActionSpace; return XR_SUCCESS; }
            if (!strcmp(name, "xrGetActionStateFloat") && g_nextFloat) { *fn = (PFN_xrVoidFunction)Hook_GetFloat; return XR_SUCCESS; }
            if (!strcmp(name, "xrDestroySession") && g_nextDestroySession) { *fn = (PFN_xrVoidFunction)Hook_DestroySession; return XR_SUCCESS; }
        }
    }
    return g_nextGipa ? g_nextGipa(inst, name, fn) : XR_ERROR_HANDLE_INVALID;
}

static XrResult XRAPI_CALL Layer_CreateApiLayerInstance(const XrInstanceCreateInfo* info, const XrApiLayerCreateInfo* layerInfo, XrInstance* instance) {
    if (!layerInfo || !layerInfo->nextInfo || strcmp(layerInfo->nextInfo->layerName, kLayerName) != 0) return XR_ERROR_INITIALIZATION_FAILED;
    XrApiLayerCreateInfo next = *layerInfo;
    next.nextInfo = layerInfo->nextInfo->next;
    g_nextGipa = layerInfo->nextInfo->nextGetInstanceProcAddr;
    XrResult r = layerInfo->nextInfo->nextCreateApiLayerInstance(info, &next, instance);
    if (r != XR_SUCCESS) return r;
    g_instance = *instance;

    auto get = [&](const char* n, auto& out) { g_nextGipa(*instance, n, (PFN_xrVoidFunction*)&out); };
    get("xrSuggestInteractionProfileBindings", g_nextSuggest);
    get("xrGetActionStateVector2f", g_nextVec2);
    get("xrDestroyInstance", g_nextDestroy);
    get("xrPathToString", g_pathToString);
    get("xrStringToPath", g_stringToPath);
    get("xrWaitFrame", g_nextWaitFrame);
    get("xrCreateActionSpace", g_nextCreateActionSpace);
    get("xrGetActionStateFloat", g_nextFloat);
    get("xrDestroySession", g_nextDestroySession);
    get("xrLocateSpace", g_locate);
    get("xrCreateReferenceSpace", g_createRefSpace);
    get("xrDestroySpace", g_destroySpace);
    g_walkLogged = false;
    PFN_xrGetInstanceProperties props = nullptr;
    get("xrGetInstanceProperties", props);

    OpenLog();
    XrInstanceProperties ip{XR_TYPE_INSTANCE_PROPERTIES};
    if (props) props(*instance, &ip);
    g_passthrough = strstr(ip.runtimeName, "SteamVR") != nullptr;
    if (g_stringToPath) {
        g_stringToPath(*instance, "/user/hand/left", &g_left);
        g_stringToPath(*instance, "/user/hand/right", &g_right);
    }
    PWSTR appdata = nullptr;
    if (SUCCEEDED(SHGetKnownFolderPath(FOLDERID_RoamingAppData, 0, nullptr, &appdata))) {
        swprintf(g_cfgPath, MAX_PATH, L"%s\\BubbyStick\\vr_fix.cfg", appdata);
        CoTaskMemFree(appdata);
    }
    g_cfgTime = {};
    g_nextCfgCheck = 0;
    Log("BubbyStick XR layer: app '%s', runtime '%s' -> %s", info && info->applicationInfo.applicationName[0] ? info->applicationInfo.applicationName : "?",
        ip.runtimeName, g_passthrough ? "passthrough (SteamVR driver fixes sticks)" : "fixing sticks");
    MaybeReloadConfig();
    return r;
}

extern "C" __declspec(dllexport) XrResult XRAPI_CALL xrNegotiateLoaderApiLayerInterface(
    const XrNegotiateLoaderInfo* loaderInfo, const char* layerName, XrNegotiateApiLayerRequest* req) {
    if (!loaderInfo || !req || loaderInfo->structType != XR_LOADER_INTERFACE_STRUCT_LOADER_INFO ||
        req->structType != XR_LOADER_INTERFACE_STRUCT_API_LAYER_REQUEST ||
        loaderInfo->minInterfaceVersion > XR_CURRENT_LOADER_API_LAYER_VERSION ||
        loaderInfo->maxInterfaceVersion < XR_CURRENT_LOADER_API_LAYER_VERSION)
        return XR_ERROR_INITIALIZATION_FAILED;
    if (layerName && strcmp(layerName, kLayerName) != 0) return XR_ERROR_INITIALIZATION_FAILED;
    req->layerInterfaceVersion = XR_CURRENT_LOADER_API_LAYER_VERSION;
    req->layerApiVersion = XR_MAKE_VERSION(1, 0, 0);
    req->getInstanceProcAddr = Layer_GetInstanceProcAddr;
    req->createApiLayerInstance = Layer_CreateApiLayerInstance;
    return XR_SUCCESS;
}

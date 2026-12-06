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

static const char* kLayerName = "XR_APILAYER_BUBBYSTICK_drift_fix";

// ---------- next layer / runtime ----------
static PFN_xrGetInstanceProcAddr g_nextGipa = nullptr;
static PFN_xrSuggestInteractionProfileBindings g_nextSuggest = nullptr;
static PFN_xrGetActionStateVector2f g_nextVec2 = nullptr;
static PFN_xrDestroyInstance g_nextDestroy = nullptr;
static PFN_xrPathToString g_pathToString = nullptr;
static PFN_xrStringToPath g_stringToPath = nullptr;
static XrInstance g_instance = XR_NULL_HANDLE;
static bool g_passthrough = false; // SteamVR runtime: driver does the fix
static XrPath g_left = XR_NULL_PATH, g_right = XR_NULL_PATH;

// ---------- thumbstick actions (fixed size, no growth) ----------
struct StickAction { XrAction action; int hands; }; // bit0 left, bit1 right
static StickAction g_actions[64];
static int g_actionCount = 0;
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
    FILE* fp = _wfopen(g_cfgPath, L"r");
    if (fp) {
        char line[256];
        while (fgets(line, sizeof line, fp)) {
            int v, hand;
            StickFix e{};
            if (sscanf(line, "enabled %d", &v) == 1) en = v != 0;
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
    Log("config: enabled=%d left=%d(mode %d) right=%d(mode %d)", g_enabled, g_fix[1].on, g_fix[1].mode, g_fix[2].on, g_fix[2].mode);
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
            const char* tail = "/input/thumbstick";
            size_t tl = strlen(tail);
            if (len < tl || strcmp(p + len - tl, tail) != 0) continue; // vec2 only (not /x /y /click /touch)
            int hand = strncmp(p, "/user/hand/left", 15) == 0 ? 1 : strncmp(p, "/user/hand/right", 16) == 0 ? 2 : 0;
            if (!hand) continue;
            std::lock_guard<std::mutex> g(g_lock);
            XrAction a = s->suggestedBindings[i].action;
            int k = 0;
            while (k < g_actionCount && g_actions[k].action != a) k++;
            if (k == g_actionCount) {
                if (g_actionCount >= 64) continue;
                g_actions[g_actionCount++] = {a, 0};
            }
            g_actions[k].hands |= 1 << (hand - 1);
            found++;
        }
        if (found) Log("profile %s: %d thumbstick bindings", prof, found);
    }
    return g_nextSuggest(inst, s);
}

static XrResult XRAPI_CALL Hook_GetVec2(XrSession session, const XrActionStateGetInfo* info, XrActionStateVector2f* st) {
    XrResult r = g_nextVec2(session, info, st);
    if (r != XR_SUCCESS || g_passthrough || !info || !st || !st->isActive) return r;
    MaybeReloadConfig();
    StickFix fix{};
    {
        std::lock_guard<std::mutex> g(g_lock);
        if (!g_enabled) return r;
        int hands = 0;
        for (int k = 0; k < g_actionCount; k++)
            if (g_actions[k].action == info->action) { hands = g_actions[k].hands; break; }
        if (!hands) return r;
        int hand = info->subactionPath == g_left ? 1 : info->subactionPath == g_right ? 2 : 0;
        if (!hand) hand = (hands & 1) ? 1 : 2; // no subaction: left first
        if (!(hands & (1 << (hand - 1)))) return r;
        fix = g_fix[hand];
    }
    if (!fix.on) return r;
    float ox, oy;
    Correct(fix, st->currentState.x, st->currentState.y, ox, oy);
    st->currentState.x = ox;
    st->currentState.y = oy;
    return r;
}

static XrResult XRAPI_CALL Hook_DestroyInstance(XrInstance inst) {
    {
        std::lock_guard<std::mutex> g(g_lock);
        g_actionCount = 0;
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

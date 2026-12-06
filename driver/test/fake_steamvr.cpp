// Fake SteamVR host. Loads driver_00bubbystick.dll, acts like SteamVR + a
// Rift S controller driver, checks drift fix + shared memory.
// Usage: fake_steamvr.exe <dll> [seconds_to_stream]
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shlobj.h>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>
#include "openvr_driver.h"
using namespace vr;

static int g_fail = 0;
#define CHECK(c, ...) do { if (c) printf("  ok   " __VA_ARGS__); else { printf("  FAIL " __VA_ARGS__); g_fail++; } printf("\n"); } while (0)

// last value sent per component (fixed size: no growth in long runs)
static float g_last[256];
static bool g_have[256];

class FakeInput : public IVRDriverInput {
    uint64_t next = 100;
public:
    EVRInputError CreateBooleanComponent(PropertyContainerHandle_t, const char*, VRInputComponentHandle_t* h) override { *h = next++; return VRInputError_None; }
    EVRInputError UpdateBooleanComponent(VRInputComponentHandle_t, bool, double) override { return VRInputError_None; }
    EVRInputError CreateScalarComponent(PropertyContainerHandle_t, const char*, VRInputComponentHandle_t* h, EVRScalarType, EVRScalarUnits) override { *h = next++; return VRInputError_None; }
    EVRInputError UpdateScalarComponent(VRInputComponentHandle_t h, float v, double) override { g_last[h & 255] = v; g_have[h & 255] = true; return VRInputError_None; }
    EVRInputError CreateHapticComponent(PropertyContainerHandle_t, const char*, VRInputComponentHandle_t* h) override { *h = next++; return VRInputError_None; }
    EVRInputError CreateSkeletonComponent(PropertyContainerHandle_t, const char*, const char*, const char*, EVRSkeletalTrackingLevel, const VRBoneTransform_t*, uint32_t, VRInputComponentHandle_t* h) override { *h = next++; return VRInputError_None; }
    EVRInputError UpdateSkeletonComponent(VRInputComponentHandle_t, EVRSkeletalMotionRange, const VRBoneTransform_t*, uint32_t) override { return VRInputError_None; }
    EVRInputError CreatePoseComponent(PropertyContainerHandle_t, const char*, VRInputComponentHandle_t* h) override { *h = next++; return VRInputError_None; }
    EVRInputError UpdatePoseComponent(VRInputComponentHandle_t, const HmdMatrix34_t*, double) override { return VRInputError_None; }
    EVRInputError CreateEyeTrackingComponent(PropertyContainerHandle_t, const char*, VRInputComponentHandle_t* h) override { *h = next++; return VRInputError_None; }
    EVRInputError UpdateEyeTrackingComponent(VRInputComponentHandle_t, const VREyeTrackingData_t*, double) override { return VRInputError_None; }
};

class FakeProps : public IVRProperties {
public:
    ETrackedPropertyError ReadPropertyBatch(PropertyContainerHandle_t c, PropertyRead_t* b, uint32_t n) override {
        for (uint32_t i = 0; i < n; i++) {
            PropertyRead_t& r = b[i];
            const char* s = nullptr; int32_t iv = 0; bool isInt = false;
            if (r.prop == Prop_SerialNumber_String) s = c == 7 ? "TEST LEFT" : "TEST_RIGHT";
            else if (r.prop == Prop_ModelNumber_String) s = c == 7 ? "Oculus Rift S (Left Controller)" : "Oculus Rift S (Right Controller)";
            else if (r.prop == Prop_ControllerRoleHint_Int32) { iv = c == 7 ? 1 : 2; isInt = true; }
            if (s) {
                uint32_t need = (uint32_t)strlen(s) + 1;
                r.unRequiredBufferSize = need; r.unTag = k_unStringPropertyTag;
                if (r.pvBuffer && r.unBufferSize >= need) { memcpy(r.pvBuffer, s, need); r.eError = TrackedProp_Success; }
                else r.eError = TrackedProp_BufferTooSmall;
            } else if (isInt) {
                r.unRequiredBufferSize = 4; r.unTag = k_unInt32PropertyTag;
                if (r.pvBuffer && r.unBufferSize >= 4) { memcpy(r.pvBuffer, &iv, 4); r.eError = TrackedProp_Success; }
            } else r.eError = TrackedProp_UnknownProperty;
        }
        return TrackedProp_Success;
    }
    ETrackedPropertyError WritePropertyBatch(PropertyContainerHandle_t, PropertyWrite_t*, uint32_t) override { return TrackedProp_Success; }
    const char* GetPropErrorNameFromEnum(ETrackedPropertyError) override { return "err"; }
    PropertyContainerHandle_t TrackedDeviceToPropertyContainer(TrackedDeviceIndex_t i) override { return i; }
};

class FakeLog : public IVRDriverLog {
public:
    void Log(const char* m) override { printf("  [driver] %s\n", m); }
};

class FakeHost : public IVRServerDriverHost {
public:
    bool TrackedDeviceAdded(const char*, ETrackedDeviceClass, ITrackedDeviceServerDriver*) override { return true; }
    void TrackedDevicePoseUpdated(uint32_t, const DriverPose_t&, uint32_t) override { poses++; }
    void VsyncEvent(double) override {}
    void VendorSpecificEvent(uint32_t, EVREventType, const VREvent_Data_t&, double) override {}
    bool IsExiting() override { return false; }
    bool PollNextEvent(VREvent_t*, uint32_t) override { return false; }
    void GetRawTrackedDevicePoses(float, TrackedDevicePose_t*, uint32_t) override {}
    void RequestRestart(const char*, const char*, const char*, const char*) override {}
    uint32_t GetFrameTimings(Compositor_FrameTiming*, uint32_t) override { return 0; }
    void SetDisplayEyeToHead(uint32_t, const HmdMatrix34_t&, const HmdMatrix34_t&) override {}
    void SetDisplayProjectionRaw(uint32_t, const HmdRect2_t&, const HmdRect2_t&) override {}
    void SetRecommendedRenderTargetSize(uint32_t, uint32_t, uint32_t) override {}
    int poses = 0;
};
static FakeHost g_host;
static FakeInput g_input;
static FakeProps g_props;
static FakeLog g_log;

class FakeCtx : public IVRDriverContext {
public:
    void* GetGenericInterface(const char* v, EVRInitError* e) override {
        if (e) *e = VRInitError_None;
        if (!strcmp(v, IVRDriverInput_Version)) return &g_input;
        if (!strcmp(v, IVRProperties_Version)) return &g_props;
        if (!strcmp(v, IVRDriverLog_Version)) return &g_log;
        if (!strcmp(v, IVRServerDriverHost_Version)) return &g_host;
        // required by InitServer, never called by our driver
        static char dummy[64];
        if (!strcmp(v, IVRSettings_Version) ||
            !strcmp(v, IVRDriverManager_Version) || !strcmp(v, IVRResources_Version)) return dummy;
        if (e) *e = VRInitError_Init_InterfaceNotFound;
        return nullptr;
    }
    DriverHandle_t GetDriverHandle() override { return 1; }
};

#pragma pack(push, 4)
struct SharedStick { char serial[48]; char model[48]; int32_t role; float rawX, rawY, outX, outY; uint32_t updates; int32_t fixed; };
struct SharedBlock { uint32_t magic, version, count, heartbeat; SharedStick sticks[8]; };
#pragma pack(pop)

static float last(VRInputComponentHandle_t h) {
    return g_have[h & 255] ? g_last[h & 255] : NAN;
}

int main(int argc, char** argv) {
    setvbuf(stdout, nullptr, _IONBF, 0);
    if (argc < 2) { printf("usage: fake_steamvr <dll> [stream_secs]\n"); return 2; }
    int streamSecs = argc > 2 ? atoi(argv[2]) : 0;

    // config path, back up user's file
    wchar_t* ad = nullptr; SHGetKnownFolderPath(FOLDERID_RoamingAppData, 0, nullptr, &ad);
    std::wstring dir = std::wstring(ad) + L"\\BubbyStick"; CoTaskMemFree(ad);
    CreateDirectoryW(dir.c_str(), nullptr);
    std::wstring cfg = dir + L"\\vr_fix.cfg", bak = dir + L"\\vr_fix.cfg.testbak";
    bool hadCfg = MoveFileExW(cfg.c_str(), bak.c_str(), MOVEFILE_REPLACE_EXISTING) != 0;

    HMODULE m = LoadLibraryA(argv[1]);
    CHECK(m != nullptr, "load dll");
    if (!m) return 1;
    auto factory = (void* (*)(const char*, int*))GetProcAddress(m, "HmdDriverFactory");
    CHECK(factory != nullptr, "HmdDriverFactory export");
    int err = 0;
    auto prov = (IServerTrackedDeviceProvider*)factory(IServerTrackedDeviceProvider_Version, &err);
    CHECK(prov != nullptr, "provider returned");
    CHECK(factory("bogus", &err) == nullptr, "bad interface rejected");

    FakeCtx ours, oculus;
    CHECK(prov->Init(&ours) == VRInitError_None, "driver Init");

    // "oculus driver" loads after us, asks for input
    auto in = (IVRDriverInput*)oculus.GetGenericInterface(IVRDriverInput_Version, nullptr);
    VRInputComponentHandle_t lx, ly, rx, ry, trig;
    in->CreateScalarComponent(7, "/input/joystick/x", &lx, VRScalarType_Absolute, VRScalarUnits_NormalizedTwoSided);
    in->CreateScalarComponent(7, "/input/joystick/y", &ly, VRScalarType_Absolute, VRScalarUnits_NormalizedTwoSided);
    in->CreateScalarComponent(8, "/input/joystick/x", &rx, VRScalarType_Absolute, VRScalarUnits_NormalizedTwoSided);
    in->CreateScalarComponent(8, "/input/joystick/y", &ry, VRScalarType_Absolute, VRScalarUnits_NormalizedTwoSided);
    in->CreateScalarComponent(7, "/input/trigger/value", &trig, VRScalarType_Absolute, VRScalarUnits_NormalizedOneSided);

    HANDLE map = OpenFileMappingW(FILE_MAP_READ, FALSE, L"Local\\BubbyStickVR");
    CHECK(map != nullptr, "shared memory exists");
    auto sh = (const SharedBlock*)MapViewOfFile(map, FILE_MAP_READ, 0, 0, sizeof(SharedBlock));
    CHECK(sh && sh->magic == 0x52565342, "shared memory magic");
    if (!sh) return 1;

    // no config: passthrough
    in->UpdateScalarComponent(lx, 0.25f, 0); in->UpdateScalarComponent(ly, 0.03f, 0);
    CHECK(fabsf(last(lx) - 0.25f) < 1e-6 && fabsf(last(ly) - 0.03f) < 1e-6, "no fix = untouched (%.3f %.3f)", last(lx), last(ly));
    in->UpdateScalarComponent(trig, 0.7f, 0);
    CHECK(fabsf(last(trig) - 0.7f) < 1e-6, "trigger untouched");
    CHECK(sh->count == 2, "2 sticks seen (%u)", sh->count);
    CHECK(!strcmp(sh->sticks[0].serial, "TEST_LEFT"), "serial read, spaces -> _ (%s)", sh->sticks[0].serial);
    CHECK(sh->sticks[0].role == 1, "left role");

    // write fix for left stick: center (0.2,0), deadzone 0.1
    FILE* f = _wfopen(cfg.c_str(), L"w");
    fprintf(f, "enabled 1\nstick TEST_LEFT 0.2000 0.0000 0.1000 1.0000\n"); fclose(f);
    Sleep(1100);
    in->UpdateScalarComponent(lx, 0.25f, 0); in->UpdateScalarComponent(ly, 0.03f, 0);
    CHECK(last(lx) == 0.0f && last(ly) == 0.0f, "drift inside deadzone -> 0 (%.3f %.3f)", last(lx), last(ly));
    CHECK(sh->sticks[0].fixed == 1, "shared shows fixed");
    CHECK(fabsf(sh->sticks[0].rawX - 0.25f) < 1e-6, "shared raw still raw");
    in->UpdateScalarComponent(lx, 1.0f, 0); in->UpdateScalarComponent(ly, 0.0f, 0);
    CHECK(fabsf(last(lx) - 0.778f) < 0.01f, "push right scaled (%.3f)", last(lx));
    in->UpdateScalarComponent(lx, -1.0f, 0);
    CHECK(last(lx) <= -0.999f, "full left = -1 (%.3f)", last(lx));
    in->UpdateScalarComponent(rx, 0.25f, 0);
    CHECK(fabsf(last(rx) - 0.25f) < 1e-6, "right stick no fix = untouched");

    // rescue modes (5 old fields still work above; new 8-field lines)
    auto setcfg = [&](const char* line) { FILE* g = _wfopen(cfg.c_str(), L"w"); fprintf(g, "enabled 1\n%s\n", line); fclose(g); Sleep(1100); };
    auto push = [&](float x, float y) { in->UpdateScalarComponent(lx, x, 0); in->UpdateScalarComponent(ly, y, 0); };
    setcfg("stick TEST_LEFT 0 0 0.2 1 1 0 0");
    push(0.0f, -1.0f);
    CHECK(last(lx) == 0.0f && last(ly) == 0.0f, "forward only: back drift blocked (%.3f %.3f)", last(lx), last(ly));
    push(0.7f, 1.0f);
    CHECK(last(lx) == 0.0f && fabsf(last(ly) - 1.0f) < 1e-5, "forward only: forward full, side dropped (%.3f %.3f)", last(lx), last(ly));
    setcfg("stick TEST_LEFT 0 0 0.2 1 2 0 0");
    push(-1.0f, 0.5f);
    CHECK(fabsf(last(lx) + 1.0f) < 1e-5 && last(ly) == 0.0f, "turn only (%.3f %.3f)", last(lx), last(ly));
    setcfg("stick TEST_LEFT 0 0 0.1 1 3 -1.5708 0.785");
    push(0.2f, -0.9f);
    CHECK(last(lx) == 0.0f && last(ly) == 0.0f, "block drift side: drift blocked (%.3f %.3f)", last(lx), last(ly));
    push(-1.0f, 0.0f);
    CHECK(fabsf(last(lx) + 1.0f) < 1e-5 && fabsf(last(ly)) < 1e-5, "block drift side: strafe works (%.3f %.3f)", last(lx), last(ly));
    setcfg("stick TEST_LEFT 0 0 0.5 1 4 0 0");
    push(0.3f, 0.3f);
    CHECK(last(lx) == 0.0f && last(ly) == 0.0f, "push to go: small ignored");
    push(0.6f, 0.0f);
    CHECK(fabsf(last(lx) - 1.0f) < 1e-5, "push to go: hard push full (%.3f)", last(lx));
    setcfg("stick TEST_LEFT 0 0 0.2 1 99 nan 7");
    push(0.0f, -1.0f);
    CHECK(fabsf(last(ly) + 1.0f) < 1e-5, "bad mode -> normal (%.3f)", last(ly));

    // ---------- walk mode (arm swing -> left stick) ----------
    {
        auto host = (IVRServerDriverHost*)oculus.GetGenericInterface(IVRServerDriverHost_Version, nullptr);
        auto pose = [&](uint32_t dev, double x, double y, double z) {
            DriverPose_t p{};
            p.qWorldFromDriverRotation.w = 1; p.qDriverFromHeadRotation.w = 1; p.qRotation.w = 1;
            p.vecPosition[0] = x; p.vecPosition[1] = y; p.vecPosition[2] = z;
            p.poseIsValid = true; p.deviceIsConnected = true; p.result = TrackingResult_Running_OK;
            host->TrackedDevicePoseUpdated(dev, p, sizeof p);
        };
        setcfg("stick TEST_LEFT 0 0 0.1 1 0 0 0\nwalk 1 0 0 0 1.0 1.0");
        push(0.0f, 0.0f);
        LARGE_INTEGER f0, t0, tn; QueryPerformanceFrequency(&f0); QueryPerformanceCounter(&t0);
        auto run = [&](double secs, double amp) {
            double start = -1, maxY = 0;
            for (;;) {
                QueryPerformanceCounter(&tn);
                double t = (double)(tn.QuadPart - t0.QuadPart) / f0.QuadPart;
                if (start < 0) start = t;
                if (t - start > secs) break;
                double ph = t * 2 * 3.14159265 * 1.6;
                pose(7, -0.2, 1.0 + 0.5 * amp * sin(ph), -0.2 - amp * sin(ph));
                pose(8, 0.2, 1.0 - 0.5 * amp * sin(ph), -0.2 + amp * sin(ph));
                pose(0, 0, 1.6, 0);
                if (g_have[ly & 255] && last(ly) > maxY) maxY = last(ly);
                Sleep(10);
            }
            return maxY;
        };
        int before = g_host.poses;
        double m = run(0.6, 0);
        CHECK(g_host.poses > before, "walk: real pose updates still reach SteamVR (%d)", g_host.poses - before);
        CHECK(m == 0, "walk: standing still = left stick 0 (%.3f)", m);
        run(2.0, 0.25);
        CHECK(last(ly) > 0.4f, "walk: swinging arms pushes left stick forward (%.2f)", last(ly));
        CHECK(fabsf(last(lx)) < 0.05f, "walk: no sideways drift (%.3f)", last(lx));
        CHECK(sh->sticks[0].outY > 0.4f, "walk: app sees walking in shared memory (%.2f)", sh->sticks[0].outY);
        in->UpdateScalarComponent(rx, 0.3f, 0);
        CHECK(fabsf(last(rx) - 0.3f) < 1e-6, "walk: right stick untouched");
        run(1.3, 0);
        CHECK(last(ly) == 0, "walk: stop swinging = stop (%.3f)", last(ly));
        setcfg("stick TEST_LEFT 0 0 0.1 1 0 0 0\nwalk 0 0 0 0 1.0 1.0");
        m = run(1.0, 0.4);
        CHECK(m == 0, "walk: off = nothing (%.3f)", m);
    }

    // disable
    f = _wfopen(cfg.c_str(), L"w"); fprintf(f, "enabled 0\nstick TEST_LEFT 0.2 0 0.1 1\n"); fclose(f);
    Sleep(1100);
    in->UpdateScalarComponent(lx, 0.25f, 0);
    CHECK(fabsf(last(lx) - 0.25f) < 1e-6, "enabled 0 = passthrough");

    // garbage config must not break
    f = _wfopen(cfg.c_str(), L"w"); fprintf(f, "enabled 1\nstick TEST_LEFT nan x\nstick TEST_LEFT 5 5 5 5\njunk\n"); fclose(f);
    Sleep(1100);
    in->UpdateScalarComponent(lx, 0.25f, 0);
    CHECK(fabsf(last(lx) - 0.25f) < 1e-6, "bad config ignored");

    // stream for app test: left stick drifts, fix on
    if (streamSecs > 0) {
        f = _wfopen(cfg.c_str(), L"w"); fclose(f); // empty: app writes its own later
        printf("  streaming fake drift for %d s...\n", streamSecs);
        ULONGLONG end = GetTickCount64() + streamSecs * 1000ULL;
        int i = 0;
        while (GetTickCount64() < end) {
            float t = i * 0.011f, n = sinf(i * 1.7f) * 0.02f;
            // phase script mimics a person following the scan tutorial loosely
            float x = 0.18f + n, y = -0.09f + cosf(i * 2.3f) * 0.02f;
            int sec = (int)(t) % 30;
            if ((sec >= 6 && sec < 12) || (sec >= 15 && sec < 20)) { x = cosf(t * 5) ; y = sinf(t * 5); }
            in->UpdateScalarComponent(lx, x, 0); in->UpdateScalarComponent(ly, y, 0);
            in->UpdateScalarComponent(rx, 0.01f + n * 0.5f, 0); in->UpdateScalarComponent(ry, -0.01f, 0);
            Sleep(11); i++;
        }
    }

    prov->Cleanup();
    // after cleanup, hooks gone: values pass straight
    in->UpdateScalarComponent(lx, 0.33f, 0);
    CHECK(fabsf(last(lx) - 0.33f) < 1e-6, "unhooked after Cleanup");
    if (sh) UnmapViewOfFile(sh);
    if (map) CloseHandle(map);
    FreeLibrary(m);

    DeleteFileW(cfg.c_str());
    if (hadCfg) MoveFileExW(bak.c_str(), cfg.c_str(), MOVEFILE_REPLACE_EXISTING);
    printf(g_fail ? "\n%d FAILED\n" : "\nALL PASSED\n", g_fail);
    return g_fail ? 1 : 0;
}

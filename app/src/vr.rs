//! VR side: talk to BubbyStick SteamVR driver.
//! Driver shares raw stick values in shared memory "Local\BubbyStickVR".
//! Fix settings go to %APPDATA%\BubbyStick\vr_fix.cfg (driver reloads it live).

use crate::fix::StickFix;
use std::path::PathBuf;
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const NO_WINDOW: u32 = 0x0800_0000;
const MAGIC: u32 = 0x5256_5342;

/// Driver dll, packed inside exe so app is one file.
static DRIVER_DLL: &[u8] = include_bytes!("../../driver/00bubbystick/bin/win64/driver_00bubbystick.dll");
static DRIVER_MANIFEST: &[u8] = include_bytes!("../../driver/00bubbystick/driver.vrdrivermanifest");
/// OpenXR layer: fixes sticks in OpenXR games on Meta/Oculus runtime (no SteamVR).
static XR_DLL: &[u8] = include_bytes!("../../driver/xr/bin/bubbystick_xr_layer.dll");
static XR_JSON: &[u8] = include_bytes!("../../driver/xr/bubbystick_xr_layer.json");
const XR_KEY: &str = r"HKCU\Software\Khronos\OpenXR\1\ApiLayers\Implicit";

#[repr(C, packed(4))]
#[derive(Clone, Copy)]
struct RawStick {
    serial: [u8; 48],
    model: [u8; 48],
    role: i32,
    raw_x: f32,
    raw_y: f32,
    out_x: f32,
    out_y: f32,
    updates: u32,
    fixed: i32,
}

#[repr(C, packed(4))]
#[derive(Clone, Copy)]
struct RawBlock {
    magic: u32,
    version: u32,
    count: u32,
    heartbeat: u32,
    sticks: [RawStick; 8],
}

#[derive(Clone, Debug, PartialEq)]
pub struct VrStick {
    pub serial: String,
    pub model: String,
    pub role: i32,
    pub raw: (f32, f32),
    pub out: (f32, f32),
    pub fixed: bool,
}

fn cstr(b: &[u8]) -> String {
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..n]).into_owned()
}

/// Open view on driver shared memory. Kept open; closed on drop.
pub struct VrLink {
    #[cfg(windows)]
    map: windows_sys::Win32::Foundation::HANDLE,
    #[cfg(windows)]
    view: *const RawBlock,
    last_beat: u32,
    stale_polls: u32,
}

// view is read-only memory owned by this struct
unsafe impl Send for VrLink {}

impl VrLink {
    #[cfg(windows)]
    pub fn open() -> Option<Self> {
        use windows_sys::Win32::System::Memory::*;
        let name: Vec<u16> = "Local\\BubbyStickVR\0".encode_utf16().collect();
        unsafe {
            let map = OpenFileMappingW(FILE_MAP_READ, 0, name.as_ptr());
            if map.is_null() {
                return None;
            }
            let view = MapViewOfFile(map, FILE_MAP_READ, 0, 0, std::mem::size_of::<RawBlock>());
            if view.Value.is_null() {
                windows_sys::Win32::Foundation::CloseHandle(map);
                return None;
            }
            Some(Self { map, view: view.Value as *const RawBlock, last_beat: 0, stale_polls: 0 })
        }
    }

    #[cfg(not(windows))]
    pub fn open() -> Option<Self> {
        None
    }

    /// Read sticks. None if driver gone (SteamVR closed).
    pub fn read(&mut self) -> Option<Vec<VrStick>> {
        #[cfg(windows)]
        unsafe {
            let b = std::ptr::read_volatile(self.view);
            if b.magic != MAGIC {
                return None;
            }
            if b.heartbeat == self.last_beat {
                self.stale_polls += 1;
            } else {
                self.stale_polls = 0;
                self.last_beat = b.heartbeat;
            }
            let n = (b.count as usize).min(8);
            let mut out = Vec::with_capacity(n);
            for s in &b.sticks[..n] {
                let serial = cstr(&s.serial);
                if serial.is_empty() {
                    continue;
                }
                out.push(VrStick {
                    serial,
                    model: cstr(&s.model),
                    role: s.role,
                    raw: (s.raw_x, s.raw_y),
                    out: (s.out_x, s.out_y),
                    fixed: s.fixed != 0,
                });
            }
            return Some(out);
        }
        #[allow(unreachable_code)]
        None
    }

    /// True if driver stopped updating for a long while (SteamVR closed, view stale).
    pub fn is_stale(&self) -> bool {
        self.stale_polls > 600
    }
}

impl Drop for VrLink {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Memory::*;
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.view as *mut _ });
            windows_sys::Win32::Foundation::CloseHandle(self.map);
        }
    }
}

/// Tests set BUBBYSTICK_DATA to a temp folder. Then no registry, no SteamVR, no web.
pub fn test_mode() -> bool {
    std::env::var_os("BUBBYSTICK_DATA").is_some()
}

pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("BUBBYSTICK_DATA") {
        return PathBuf::from(d);
    }
    dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("BubbyStick")
}

fn driver_dir() -> PathBuf {
    dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("BubbyStick").join("00bubbystick")
}

/// SteamVR install folder from openvrpaths.vrpath.
pub fn steamvr_dir() -> Option<PathBuf> {
    let p = dirs::data_local_dir()?.join("openvr").join("openvrpaths.vrpath");
    let txt = std::fs::read_to_string(p).ok()?;
    let v: serde_json::Value = serde_json::from_str(&txt).ok()?;
    v["runtime"].as_array()?.iter().filter_map(|r| r.as_str()).map(PathBuf::from).find(|d| d.join("bin").exists())
}

fn registered_drivers() -> Vec<String> {
    let Some(p) = dirs::data_local_dir().map(|d| d.join("openvr").join("openvrpaths.vrpath")) else { return vec![] };
    let Ok(txt) = std::fs::read_to_string(p) else { return vec![] };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) else { return vec![] };
    v["external_drivers"]
        .as_array()
        .map(|a| a.iter().filter_map(|s| s.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default()
}

/// Installed add-on is from older BubbyStick (needs update for new features).
pub fn driver_outdated() -> bool {
    let dll = driver_dir().join("bin/win64/driver_00bubbystick.dll");
    match std::fs::metadata(&dll) {
        Ok(m) if m.len() != DRIVER_DLL.len() as u64 => true,
        Ok(_) => std::fs::read(&dll).map(|b| b != DRIVER_DLL).unwrap_or(false),
        Err(_) => false,
    }
}

pub fn driver_installed() -> bool {
    let me = driver_dir();
    registered_drivers().iter().any(|d| PathBuf::from(d) == me) && me.join("bin/win64/driver_00bubbystick.dll").exists()
}

fn vrpathreg(args: &[&str]) -> Result<(), String> {
    let dir = steamvr_dir().ok_or("SteamVR not found. Install SteamVR from Steam and run it once.")?;
    let exe = dir.join("bin").join("win64").join("vrpathreg.exe");
    let mut c = Command::new(&exe);
    c.args(args);
    #[cfg(windows)]
    c.creation_flags(NO_WINDOW);
    let out = c.output().map_err(|e| format!("Could not run vrpathreg: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("vrpathreg failed: {}", String::from_utf8_lossy(&out.stderr)))
    }
}

/// Copy driver out of exe and register it with SteamVR.
pub fn install_driver() -> Result<(), String> {
    let d = driver_dir();
    let bin = d.join("bin").join("win64");
    std::fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
    std::fs::write(d.join("driver.vrdrivermanifest"), DRIVER_MANIFEST).map_err(|e| e.to_string())?;
    // dll may be locked if SteamVR running with old copy; skip if same bytes
    let dll = bin.join("driver_00bubbystick.dll");
    if std::fs::read(&dll).ok().as_deref() != Some(DRIVER_DLL) {
        if std::fs::write(&dll, DRIVER_DLL).is_err() {
            // old copy locked by running SteamVR: close it, retry
            if !test_mode() {
                kill_steamvr();
            }
            let mut last = Ok(());
            for _ in 0..12 {
                std::thread::sleep(std::time::Duration::from_millis(500));
                last = std::fs::write(&dll, DRIVER_DLL);
                if last.is_ok() {
                    break;
                }
            }
            last.map_err(|e| format!("Close SteamVR first, then try again. ({e})"))?;
        }
    }
    vrpathreg(&["adddriver", &d.to_string_lossy()])
}

pub fn uninstall_driver() -> Result<(), String> {
    let d = driver_dir();
    let r = vrpathreg(&["removedriver", &d.to_string_lossy()]);
    let _ = std::fs::remove_file(data_dir().join("vr_fix.cfg"));
    let _ = std::fs::remove_dir_all(&d); // fails if SteamVR has it loaded; fine
    r
}

/// Write fixes for driver. Driver picks it up within ~1s.
pub fn write_config(enabled: bool, fixes: &[(String, StickFix)], hands: &[(i32, StickFix)], walk: &crate::config::WalkSettings) -> Result<(), String> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut s = format!("enabled {}\n", enabled as i32);
    for (serial, f) in fixes {
        let f = f.sane();
        let serial: String = serial.chars().map(|c| if c.is_whitespace() { '_' } else { c }).take(47).collect();
        s.push_str(&format!(
            "stick {serial} {:.4} {:.4} {:.4} {:.4} {} {:.4} {:.4}\n",
            f.cx, f.cy, f.deadzone, f.outer, f.mode.code(), f.angle, f.width
        ));
    }
    // per hand copy for OpenXR layer (it can't see serials)
    for (hand, f) in hands {
        let f = f.sane();
        s.push_str(&format!(
            "hand {hand} {:.4} {:.4} {:.4} {:.4} {} {:.4} {:.4}\n",
            f.cx, f.cy, f.deadzone, f.outer, f.mode.code(), f.angle, f.width
        ));
    }
    s.push_str(&walk.line());
    let tmp = dir.join("vr_fix.cfg.tmp");
    std::fs::write(&tmp, s).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, dir.join("vr_fix.cfg")).map_err(|e| e.to_string())
}

pub fn steamvr_running() -> bool {
    // walk process list (no child process, no stutter)
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return false;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = false;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok {
            let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            if String::from_utf16_lossy(&e.szExeFile[..n]).eq_ignore_ascii_case("vrserver.exe") {
                found = true;
                break;
            }
            ok = Process32NextW(snap, &mut e) != 0;
        }
        windows_sys::Win32::Foundation::CloseHandle(snap);
        return found;
    }
    #[allow(unreachable_code)]
    false
}

/// Close SteamVR and start it again so driver loads.
pub fn restart_steamvr() {
    if test_mode() {
        return;
    }
    std::thread::spawn(|| {
        kill_steamvr();
        std::thread::sleep(std::time::Duration::from_secs(3));
        let _ = open::that("steam://run/250820");
    });
}

fn xr_dir() -> PathBuf {
    dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("BubbyStick").join("xr_layer")
}

fn reg(args: &[&str]) -> bool {
    let mut c = Command::new("reg");
    c.args(args);
    #[cfg(windows)]
    c.creation_flags(NO_WINDOW);
    c.output().map(|o| o.status.success()).unwrap_or(false)
}

/// OpenXR layer files present, current, and registered.
pub fn xr_layer_installed() -> bool {
    let d = xr_dir();
    let json = d.join("bubbystick_xr_layer.json");
    std::fs::read(d.join("bubbystick_xr_layer.dll")).ok().as_deref() == Some(XR_DLL)
        && json.exists()
        && reg(&["query", XR_KEY, "/v", &json.to_string_lossy()])
}

/// Install/refresh OpenXR layer (per user, no admin). Safe to call often.
pub fn install_xr_layer() -> Result<(), String> {
    if test_mode() {
        return Ok(());
    }
    let d = xr_dir();
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let dll = d.join("bubbystick_xr_layer.dll");
    if std::fs::read(&dll).ok().as_deref() != Some(XR_DLL) {
        // locked while a VR game runs: keep old copy, retry next start
        std::fs::write(&dll, XR_DLL).map_err(|e| format!("Close VR games, then try again. ({e})"))?;
    }
    let json = d.join("bubbystick_xr_layer.json");
    std::fs::write(&json, XR_JSON).map_err(|e| e.to_string())?;
    if reg(&["add", XR_KEY, "/v", &json.to_string_lossy(), "/t", "REG_DWORD", "/d", "0", "/f"]) {
        Ok(())
    } else {
        Err("Could not register OpenXR layer.".into())
    }
}

pub fn uninstall_xr_layer() {
    if test_mode() {
        return;
    }
    let d = xr_dir();
    let _ = reg(&["delete", XR_KEY, "/v", &d.join("bubbystick_xr_layer.json").to_string_lossy(), "/f"]);
    let _ = std::fs::remove_dir_all(&d);
}

fn kill_steamvr() {
    for name in ["vrmonitor.exe", "vrserver.exe", "vrcompositor.exe", "vrdashboard.exe"] {
        let mut c = Command::new("taskkill");
        c.args(["/IM", name, "/F"]);
        #[cfg(windows)]
        c.creation_flags(NO_WINDOW);
        let _ = c.output();
    }
}

pub fn role_name(role: i32) -> &'static str {
    match role {
        1 => "Left",
        2 => "Right",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_matches_driver() {
        // driver: 48+48+4+4*4+4+4 = 124 per stick, 16 + 8*124 block
        assert_eq!(std::mem::size_of::<RawStick>(), 124);
        assert_eq!(std::mem::size_of::<RawBlock>(), 16 + 8 * 124);
    }

    #[test]
    fn cstr_stops_at_nul() {
        let mut b = [0u8; 48];
        b[..3].copy_from_slice(b"abc");
        assert_eq!(cstr(&b), "abc");
    }
}

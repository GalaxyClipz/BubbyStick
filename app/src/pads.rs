//! Normal controllers (Xbox, PlayStation, generic). Any pad gilrs sees.
//! Fix path: read real pad -> fix sticks -> send to virtual Xbox pad (ViGEmBus).
//! HidHide hides real pad from games so they only see fixed one.

use crate::fix::StickFix;
use gilrs::{Axis, Button, GamepadId, GilrsBuilder};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;
const NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug)]
pub struct PadInfo {
    /// Stable id: uuid of pad model. Same pad = same id next launch.
    pub key: String,
    pub name: String,
    pub vid: u16,
    pub pid: u16,
    pub left: (f32, f32),
    pub right: (f32, f32),
    pub fixing: bool,
}

#[derive(Default)]
pub struct PadShared {
    pub pads: Vec<PadInfo>,
    /// stick id ("pad:<key>:L") -> fix
    pub fixes: HashMap<String, StickFix>,
    pub enabled: bool,
    pub vigem_ok: Option<bool>,
    pub error: Option<String>,
}

pub type Shared = Arc<Mutex<PadShared>>;

pub struct Engine {
    pub shared: Shared,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Engine {
    pub fn start(repaint: impl Fn() + Send + 'static) -> Self {
        let shared: Shared = Arc::new(Mutex::new(PadShared { enabled: true, ..Default::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        let (s2, st2) = (shared.clone(), stop.clone());
        let thread = std::thread::Builder::new()
            .name("bubbystick-pads".into())
            .spawn(move || run(s2, st2, repaint))
            .ok();
        Self { shared, stop, thread }
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn stick_id(key: &str, left: bool) -> String {
    format!("pad:{key}:{}", if left { "L" } else { "R" })
}

struct Virtual {
    target: vigem_client::Xbox360Wired<Arc<vigem_client::Client>>,
}

fn run(shared: Shared, stop: Arc<AtomicBool>, repaint: impl Fn()) {
    let mut gilrs = match GilrsBuilder::new().with_default_filters(false).set_update_state(true).build() {
        Ok(g) => g,
        Err(e) => {
            shared.lock().unwrap().error = Some(format!("Controller input failed to start: {e}"));
            return;
        }
    };
    let mut client: Option<Arc<vigem_client::Client>> = None;
    let mut virtuals: HashMap<GamepadId, Virtual> = HashMap::new();
    // our own virtual pads show up as new pads; ignore them
    let mut ignore: HashSet<GamepadId> = HashSet::new();
    let mut expect_virtual_until: Option<Instant> = None;
    let mut known: HashSet<GamepadId> = gilrs.gamepads().map(|(id, _)| id).collect();
    let mut last_pub = Instant::now();
    let mut pads: Vec<PadInfo> = Vec::new();

    while !stop.load(Ordering::Relaxed) {
        let mut changed = false;
        // wait for input, max 8 ms
        let mut ev = gilrs.next_event_blocking(Some(Duration::from_millis(8)));
        while let Some(e) = ev {
            changed = true;
            if let gilrs::EventType::Connected = e.event {
                if !known.contains(&e.id) {
                    known.insert(e.id);
                    if expect_virtual_until.is_some_and(|t| Instant::now() < t) {
                        ignore.insert(e.id);
                        expect_virtual_until = None;
                    }
                }
            }
            ev = gilrs.next_event();
        }

        let (fixes, enabled) = {
            let s = shared.lock().unwrap();
            (s.fixes.clone(), s.enabled)
        };

        pads.clear();
        for (id, gp) in gilrs.gamepads() {
            if ignore.contains(&id) || !gp.is_connected() {
                continue;
            }
            let key = uuid_hex(gp.uuid());
            let ax = |a: Axis| gp.axis_data(a).map(|d| d.value()).unwrap_or(0.0);
            let left = (ax(Axis::LeftStickX), ax(Axis::LeftStickY));
            let right = (ax(Axis::RightStickX), ax(Axis::RightStickY));
            let fl = fixes.get(&stick_id(&key, true)).copied();
            let fr = fixes.get(&stick_id(&key, false)).copied();
            let want = enabled && (fl.is_some() || fr.is_some());

            if want && !virtuals.contains_key(&id) {
                if client.is_none() {
                    match vigem_client::Client::connect() {
                        Ok(c) => client = Some(Arc::new(c)),
                        Err(_) => {
                            shared.lock().unwrap().vigem_ok = Some(false);
                        }
                    }
                }
                if let Some(c) = &client {
                    let mut t = vigem_client::Xbox360Wired::new(c.clone(), vigem_client::TargetId::XBOX360_WIRED);
                    if t.plugin().is_ok() && t.wait_ready().is_ok() {
                        expect_virtual_until = Some(Instant::now() + Duration::from_secs(3));
                        virtuals.insert(id, Virtual { target: t });
                        shared.lock().unwrap().vigem_ok = Some(true);
                    }
                }
            } else if !want {
                virtuals.remove(&id); // drop unplugs virtual pad
            }

            if let Some(v) = virtuals.get_mut(&id) {
                let l = fl.map(|f| f.apply(left.0, left.1)).unwrap_or(left);
                let r = fr.map(|f| f.apply(right.0, right.1)).unwrap_or(right);
                let state = to_xgamepad(&gp, l, r);
                let _ = v.target.update(&state);
            }

            pads.push(PadInfo {
                key,
                name: gp.name().to_string(),
                vid: gp.vendor_id().unwrap_or(0),
                pid: gp.product_id().unwrap_or(0),
                left,
                right,
                fixing: virtuals.contains_key(&id),
            });
        }
        // pads gone -> drop their virtual
        virtuals.retain(|id, _| gilrs.connected_gamepad(*id).is_some());

        // publish ~120 Hz max
        if changed || last_pub.elapsed() > Duration::from_millis(100) {
            if last_pub.elapsed() >= Duration::from_millis(8) {
                let mut s = shared.lock().unwrap();
                std::mem::swap(&mut s.pads, &mut pads);
                drop(s);
                last_pub = Instant::now();
                repaint();
            }
        }
    }
    // drop virtual pads before exit
    virtuals.clear();
}

fn uuid_hex(u: [u8; 16]) -> String {
    u.iter().map(|b| format!("{b:02x}")).collect()
}

fn to_i16(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

fn to_xgamepad(gp: &gilrs::Gamepad, l: (f32, f32), r: (f32, f32)) -> vigem_client::XGamepad {
    let map: [(Button, u16); 15] = [
        (Button::DPadUp, 0x0001),
        (Button::DPadDown, 0x0002),
        (Button::DPadLeft, 0x0004),
        (Button::DPadRight, 0x0008),
        (Button::Start, 0x0010),
        (Button::Select, 0x0020),
        (Button::LeftThumb, 0x0040),
        (Button::RightThumb, 0x0080),
        (Button::LeftTrigger, 0x0100),
        (Button::RightTrigger, 0x0200),
        (Button::Mode, 0x0400),
        (Button::South, 0x1000),
        (Button::East, 0x2000),
        (Button::West, 0x4000),
        (Button::North, 0x8000),
    ];
    let mut raw = 0u16;
    for (b, bit) in map {
        if gp.is_pressed(b) {
            raw |= bit;
        }
    }
    let trig = |b: Button| (gp.button_data(b).map(|d| d.value()).unwrap_or(0.0).clamp(0.0, 1.0) * 255.0) as u8;
    vigem_client::XGamepad {
        buttons: vigem_client::XButtons { raw },
        left_trigger: trig(Button::LeftTrigger2),
        right_trigger: trig(Button::RightTrigger2),
        thumb_lx: to_i16(l.0),
        thumb_ly: to_i16(l.1),
        thumb_rx: to_i16(r.0),
        thumb_ry: to_i16(r.1),
    }
}

// ---------- driver checks / HidHide ----------

pub fn vigem_installed() -> bool {
    vigem_client::Client::connect().is_ok()
}

fn hidhide_cli() -> Option<PathBuf> {
    let base = std::env::var_os("ProgramFiles").map(PathBuf::from)?;
    let p = base.join("Nefarius Software Solutions").join("HidHide").join("x64").join("HidHideCLI.exe");
    p.exists().then_some(p)
}

pub fn hidhide_installed() -> bool {
    hidhide_cli().is_some()
}

fn hh(args: &[&str]) -> Result<String, String> {
    if crate::vr::test_mode() {
        return Err("test mode".into());
    }
    let cli = hidhide_cli().ok_or("HidHide not installed")?;
    let mut c = Command::new(cli);
    c.args(args);
    #[cfg(windows)]
    c.creation_flags(NO_WINDOW);
    let o = c.output().map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

fn collect_paths(v: &serde_json::Value, needle: &str, out: &mut Vec<String>) {
    match v {
        serde_json::Value::Object(m) => {
            for (k, val) in m {
                if k == "deviceInstancePath" {
                    if let Some(s) = val.as_str() {
                        if s.to_uppercase().contains(needle) {
                            out.push(s.to_string());
                        }
                    }
                } else {
                    collect_paths(val, needle, out);
                }
            }
        }
        serde_json::Value::Array(a) => a.iter().for_each(|x| collect_paths(x, needle, out)),
        _ => {}
    }
}

/// Hide real pad from games. BubbyStick itself still sees it.
pub fn hide_pad(vid: u16, pid: u16) -> Result<Vec<String>, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    hh(&["--app-reg", &exe.to_string_lossy()])?;
    let list: serde_json::Value = serde_json::from_str(&hh(&["--dev-gaming"])?).map_err(|e| e.to_string())?;
    let mut paths = Vec::new();
    collect_paths(&list, &format!("VID_{vid:04X}&PID_{pid:04X}"), &mut paths);
    if paths.is_empty() {
        return Err("HidHide could not find this pad (Xbox pads on XInput may not be hideable).".into());
    }
    for p in &paths {
        hh(&["--dev-hide", p])?;
    }
    hh(&["--cloak-on"])?;
    Ok(paths)
}

pub fn unhide(paths: &[String]) {
    for p in paths {
        let _ = hh(&["--dev-unhide", p]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i16_range() {
        assert_eq!(to_i16(1.0), 32767);
        assert_eq!(to_i16(-1.0), -32767);
        assert_eq!(to_i16(5.0), 32767);
        assert_eq!(to_i16(0.0), 0);
    }

    #[test]
    fn finds_hidhide_paths() {
        let j: serde_json::Value = serde_json::from_str(
            r#"[{"friendlyName":"Pad","devices":[{"deviceInstancePath":"HID\\VID_054C&PID_09CC\\7&1"},{"deviceInstancePath":"HID\\VID_1234&PID_0001\\1"}]}]"#,
        )
        .unwrap();
        let mut out = vec![];
        collect_paths(&j, "VID_054C&PID_09CC", &mut out);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn stick_ids() {
        assert_eq!(stick_id("ab", true), "pad:ab:L");
        assert_eq!(stick_id("ab", false), "pad:ab:R");
    }
}

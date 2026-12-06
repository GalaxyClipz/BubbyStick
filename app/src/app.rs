//! Main window: device list, scan tutorial, results, settings.

use crate::config::{self, Config, SavedFix};
use crate::draw::{self, ACCENT, ACCENT2, BAD, BG, CARD, CARD_HI, GOOD, TEXT_DIM, WARN};
use crate::fix::{self, Hand, Mode, Phase, Rating, Samples, ScanResult, StickFix};
use crate::pads::{self, Engine};
use crate::vr::{self, VrLink, VrStick};
use eframe::egui::{self, vec2, Align, Color32, CornerRadius, Frame, Layout, Margin, RichText, Ui};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Vr,
    Pad,
}

#[derive(Clone, Debug)]
pub struct LiveStick {
    pub id: String,
    pub name: String,
    pub raw: (f32, f32),
}

#[derive(Clone, Debug)]
pub struct Device {
    pub key: String,
    pub title: String,
    pub model: String,
    pub kind: Kind,
    pub vid: u16,
    pub pid: u16,
    pub fixing: bool,
    pub sticks: Vec<LiveStick>,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Page {
    Home,
    Scan,
    Results,
    Settings,
    Walk,
}

struct Step {
    phase: Phase,
    secs: f32,
    title: &'static str,
    hint: &'static str,
}

const STEPS: [Step; 5] = [
    Step { phase: Phase::Rest, secs: 4.0, title: "Hands off", hint: "Set controller down. Don't touch the sticks." },
    Step { phase: Phase::Spin, secs: 6.0, title: "Spin full circles", hint: "Roll each stick around the edge. Push all the way out." },
    Step { phase: Phase::Release, secs: 2.5, title: "Let go!", hint: "Let the sticks snap back. Hands off." },
    Step { phase: Phase::Spin, secs: 5.0, title: "Spin again", hint: "Full circles again, other direction if you like." },
    Step { phase: Phase::Release, secs: 2.5, title: "Let go!", hint: "Let go and don't touch." },
];

struct Scan {
    device: Device,
    step: Option<usize>, // None = intro
    step_start: Instant,
    samples: HashMap<String, Samples>,
}

pub struct ScanOutcome {
    pub id: String,
    pub full_name: String,
    pub model: String,
    /// false = worn stick, waiting for "Apply anyway"
    pub applied: bool,
    /// fix in use (normal or rescue mode)
    pub chosen: StickFix,
    pub name: String,
    pub result: ScanResult,
}

pub struct App {
    pub cfg: Config,
    engine: Engine,
    vr: Option<VrLink>,
    vr_sticks: Vec<VrStick>,
    vr_driver: bool,
    /// installed SteamVR add-on older than this app
    vr_outdated: bool,
    /// OpenXR layer (fix for Meta-runtime games) installed
    xr_layer: bool,
    steamvr_dir: bool,
    steamvr_on: bool,
    last_slow_check: Instant,
    vigem: bool,
    hidhide: bool,
    page: Page,
    scan: Option<Scan>,
    results: Vec<ScanOutcome>,
    results_model: String,
    trails: HashMap<String, VecDeque<(f32, f32)>>,
    toast: Option<(String, Color32, Instant)>,
    confirm_revert: bool,
    pub visible: Arc<AtomicBool>,
    pub quit: Arc<AtomicBool>,
    pub start_hidden: bool,
    first_frame: bool,
    /// tests: fake VR sticks instead of driver
    pub test_vr: Option<Vec<VrStick>>,
    /// tests: scan step speed multiplier
    pub speed: f32,
    /// last web page opened (tests check it)
    pub last_url: Option<String>,
}

impl App {
    pub fn new(ctx: &egui::Context, start_hidden: bool, visible: Arc<AtomicBool>, quit: Arc<AtomicBool>) -> Self {
        style(ctx);
        let ctx = ctx.clone();
        let vis = visible.clone();
        let engine = Engine::start(move || {
            if vis.load(Ordering::Relaxed) {
                ctx.request_repaint();
            }
        });
        let cfg = Config::load();
        let mut app = Self {
            cfg,
            engine,
            vr: None,
            vr_sticks: vec![],
            vr_driver: vr::driver_installed(),
            vr_outdated: vr::driver_outdated(),
            xr_layer: false,
            steamvr_dir: vr::steamvr_dir().is_some(),
            steamvr_on: false,
            last_slow_check: Instant::now() - Duration::from_secs(60),
            vigem: pads::vigem_installed(),
            hidhide: pads::hidhide_installed(),
            page: Page::Home,
            scan: None,
            results: vec![],
            results_model: String::new(),
            trails: HashMap::new(),
            toast: None,
            confirm_revert: false,
            visible,
            quit,
            start_hidden,
            first_frame: true,
            test_vr: None,
            speed: 1.0,
            last_url: None,
        };
        // autostart must point at this (installed) exe
        if app.cfg.autostart {
            config::set_autostart(true);
        }
        // keep OpenXR layer current so Meta-runtime games get the fix too
        if !vr::test_mode() && (app.vr_driver || !app.cfg.vr_fixes().is_empty()) {
            app.xr_layer = vr::xr_layer_installed() || vr::install_xr_layer().is_ok();
        }
        app.push_fixes();
        app
    }

    /// Send saved fixes to driver + pad engine.
    fn push_fixes(&mut self) {
        // always write: turning things OFF must reach driver/layer too
        {
            let _ = vr::write_config(self.cfg.enabled, &self.cfg.vr_fixes(), &self.cfg.vr_hand_fixes(), &self.cfg.walk);
        }
        let mut s = self.engine.shared.lock().unwrap();
        s.enabled = self.cfg.enabled;
        s.fixes = self.cfg.fixes.iter().filter(|(k, _)| k.starts_with("pad:")).map(|(k, v)| (k.clone(), v.fix)).collect();
    }

    /// Which scan step is running (for tests / fake input).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn scan_phase(&self) -> Option<Phase> {
        self.scan.as_ref().and_then(|s| s.step).map(|i| STEPS[i].phase)
    }

    fn open_url(&mut self, url: String) {
        if !crate::vr::test_mode() {
            let _ = open::that(&url);
        }
        self.last_url = Some(url);
    }

    fn toast(&mut self, msg: impl Into<String>, col: Color32) {
        self.toast = Some((msg.into(), col, Instant::now()));
    }

    fn poll(&mut self) {
        if let Some(t) = &self.test_vr {
            self.vr_sticks = t.clone();
            return;
        }
        // slow checks every 3 s
        if self.last_slow_check.elapsed() > Duration::from_secs(3) {
            self.last_slow_check = Instant::now();
            self.steamvr_on = vr::steamvr_running();
            self.steamvr_dir = vr::steamvr_dir().is_some();
            self.vr_driver = vr::driver_installed();
            self.vr_outdated = self.vr_driver && vr::driver_outdated();
            if self.vr.is_none() {
                self.vr = VrLink::open();
            }
        }
        let mut drop_link = false;
        if let Some(l) = &mut self.vr {
            match l.read() {
                Some(v) => self.vr_sticks = v,
                None => self.vr_sticks.clear(),
            }
            // driver gone (SteamVR closed): let go of old memory
            drop_link = l.is_stale() && !self.steamvr_on;
        }
        if drop_link {
            self.vr = None;
            self.vr_sticks.clear();
        }
    }

    fn devices(&self) -> Vec<Device> {
        let mut out = vec![];
        if !self.vr_sticks.is_empty() {
            let model = self.vr_sticks.iter().map(|s| s.model.clone()).find(|m| !m.is_empty()).unwrap_or_else(|| "VR controllers".into());
            let mut sticks: Vec<LiveStick> = self
                .vr_sticks
                .iter()
                .map(|s| LiveStick {
                    id: format!("vr:{}", s.serial),
                    name: match vr::role_name(s.role) {
                        "" => s.serial.clone(),
                        r => format!("{r} controller"),
                    },
                    raw: s.raw,
                })
                .collect();
            sticks.sort_by(|a, b| a.name.cmp(&b.name));
            out.push(Device { key: "vr".into(), title: nice_vr_title(&model), model, kind: Kind::Vr, vid: 0, pid: 0, fixing: false, sticks });
        }
        for p in &self.engine.shared.lock().unwrap().pads {
            out.push(Device {
                key: format!("pad:{}", p.key),
                title: p.name.clone(),
                model: p.name.clone(),
                kind: Kind::Pad,
                vid: p.vid,
                pid: p.pid,
                fixing: p.fixing,
                sticks: vec![
                    LiveStick { id: pads::stick_id(&p.key, true), name: "Left stick".into(), raw: p.left },
                    LiveStick { id: pads::stick_id(&p.key, false), name: "Right stick".into(), raw: p.right },
                ],
            });
        }
        out
    }

    fn fix_for(&self, id: &str) -> Option<StickFix> {
        if !self.cfg.enabled {
            return None;
        }
        self.cfg.fixes.get(id).map(|f| f.fix)
    }

    fn record_trails(&mut self, devs: &[Device]) {
        for d in devs {
            for s in &d.sticks {
                let t = self.trails.entry(s.id.clone()).or_default();
                if t.len() >= 90 {
                    t.pop_front();
                }
                t.push_back(s.raw);
            }
        }
        // forget sticks gone for good
        if self.trails.len() > 32 {
            let live: Vec<&str> = devs.iter().flat_map(|d| d.sticks.iter().map(|s| s.id.as_str())).collect();
            self.trails.retain(|k, _| live.contains(&k.as_str()));
        }
    }

    // ---------------- scan ----------------

    fn start_scan(&mut self, d: Device) {
        self.scan = Some(Scan { device: d, step: None, step_start: Instant::now(), samples: HashMap::new() });
        self.page = Page::Scan;
    }

    fn tick_scan(&mut self, devs: &[Device]) {
        let Some(scan) = &mut self.scan else { return };
        let Some(i) = scan.step else { return };
        let st = &STEPS[i];
        let t = scan.step_start.elapsed().as_secs_f32() / self.speed;
        let live = devs.iter().find(|d| d.key == scan.device.key);
        // release: only keep last 1.5 s (stick has settled)
        let keep = st.phase != Phase::Release || t > st.secs - 1.5;
        if let (Some(d), true) = (live, keep) {
            for s in &d.sticks {
                scan.samples.entry(s.id.clone()).or_default().push(st.phase, s.raw);
            }
        }
        if t >= st.secs {
            if i + 1 < STEPS.len() {
                scan.step = Some(i + 1);
                scan.step_start = Instant::now();
            } else {
                self.finish_scan();
            }
        }
    }

    fn finish_scan(&mut self) {
        let Some(scan) = self.scan.take() else { return };
        self.results.clear();
        self.results_model = scan.device.model.clone();
        let mut hid_paths: Vec<String> = vec![];
        let mut hide_err = None;
        let mut any_pad_fix = false;
        for s in &scan.device.sticks {
            let res = fix::analyze(scan.samples.get(&s.id).unwrap_or(&Samples::default()), Hand::from_name(&s.name));
            // worn stick: use best rescue mode if one blocks the drift,
            // else big deadzone could make stick feel dead, so user decides
            let chosen = recommended(&res);
            let apply = res.rating != Rating::Unfixable || chosen.mode != Mode::Normal;
            if !apply || res.rating == Rating::NoDrift || chosen == StickFix::default() {
                if let Some(old) = self.cfg.fixes.remove(&s.id) {
                    pads::unhide(&old.hidden);
                }
            } else {
                any_pad_fix |= scan.device.kind == Kind::Pad;
                let hidden = self.cfg.fixes.get(&s.id).map(|f| f.hidden.clone()).unwrap_or_default();
                self.cfg.fixes.insert(
                    s.id.clone(),
                    SavedFix { name: format!("{} - {}", scan.device.title, s.name), model: scan.device.model.clone(), fix: chosen, result: res.clone(), hidden },
                );
            }
            let applied = apply && res.rating != Rating::NoDrift;
            self.results.push(ScanOutcome {
                id: s.id.clone(),
                full_name: format!("{} - {}", scan.device.title, s.name),
                model: scan.device.model.clone(),
                applied,
                chosen,
                name: s.name.clone(),
                result: res,
            });
        }
        // normal pad: hide real one so games only see fixed virtual pad
        if any_pad_fix && self.hidhide && self.vigem {
            match pads::hide_pad(scan.device.vid, scan.device.pid) {
                Ok(p) => hid_paths = p,
                Err(e) => hide_err = Some(e),
            }
            for s in &scan.device.sticks {
                if let Some(f) = self.cfg.fixes.get_mut(&s.id) {
                    f.hidden = hid_paths.clone();
                }
            }
        }
        if any_pad_fix && !self.cfg.autostart {
            self.cfg.autostart = true;
            config::set_autostart(true);
        }
        self.cfg.save();
        self.push_fixes();
        if let Some(e) = hide_err {
            self.toast(e, WARN);
        }
        self.page = Page::Results;
    }

    fn remove_fix(&mut self, ids: &[String]) {
        for id in ids {
            if let Some(f) = self.cfg.fixes.remove(id) {
                pads::unhide(&f.hidden);
            }
        }
        if !self.cfg.has_pad_fixes() && self.cfg.autostart {
            self.cfg.autostart = false;
            config::set_autostart(false);
        }
        self.cfg.save();
        self.push_fixes();
    }

    fn revert_all(&mut self) {
        let ids: Vec<String> = self.cfg.fixes.keys().cloned().collect();
        self.remove_fix(&ids);
        let mut msg = "Everything reverted. Sticks back to stock.".to_string();
        if self.vr_driver {
            if let Err(e) = vr::uninstall_driver() {
                msg = format!("Fixes removed. VR part: {e}");
            }
            self.vr_driver = vr::driver_installed();
        }
        vr::uninstall_xr_layer();
        self.xr_layer = false;
        config::set_autostart(false);
        self.cfg = Config::default();
        self.cfg.save();
        self.push_fixes();
        self.toast(msg, GOOD);
    }

    // ---------------- UI ----------------

    fn header(&mut self, ui: &mut Ui) {
        let r = ui.max_rect();
        let band = egui::Rect::from_min_size(r.min, vec2(r.width(), 64.0));
        draw::h_gradient(ui.painter(), band, Color32::from_rgb(34, 24, 74), Color32::from_rgb(12, 40, 70));
        ui.allocate_ui_with_layout(vec2(r.width(), 64.0), Layout::left_to_right(Align::Center), |ui| {
            ui.add_space(18.0);
            draw::logo(ui, 34.0);
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.add_space(12.0);
                ui.label(RichText::new("BubbyStick").size(22.0).strong().color(Color32::WHITE));
                ui.label(RichText::new("Stick drift fixer · made for Rift S, works with any controller").size(11.5).color(TEXT_DIM));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(18.0);
                for (p, name) in [(Page::Settings, "Settings"), (Page::Walk, "Walk mode"), (Page::Home, "Controllers")] {
                    let on = self.page == p || (p == Page::Home && matches!(self.page, Page::Scan | Page::Results));
                    if ui.add(egui::Button::selectable(on, RichText::new(name).size(14.0))).clicked() && self.scan.is_none() {
                        self.page = p;
                    }
                }
                ui.add_space(12.0);
                let mut en = self.cfg.enabled;
                let label = if en { "Fix ON" } else { "Fix OFF" };
                if toggle(ui, &mut en, label).changed() {
                    self.cfg.enabled = en;
                    self.cfg.save();
                    self.push_fixes();
                }
            });
        });
    }

    fn home(&mut self, ui: &mut Ui, devs: &[Device]) {
        // VR status line
        if !self.steamvr_dir {
            banner(ui, WARN, "SteamVR not found", "Install SteamVR from Steam and start it once. Needed for the VR fix.", None::<fn(&mut Ui)>);
        } else if !self.vr_driver {
            let mut clicked = false;
            banner(ui, ACCENT2, "Set up VR fix", "Adds the BubbyStick helper to SteamVR. It reads your VR sticks and fixes drift for every SteamVR game.", Some(|ui: &mut Ui| {
                clicked = ui.add(primary("Set up VR")).clicked();
            }));
            if clicked {
                self.xr_layer = vr::install_xr_layer().is_ok();
                match vr::install_driver() {
                    Ok(()) => {
                        self.vr_driver = true;
                        let _ = vr::write_config(self.cfg.enabled, &self.cfg.vr_fixes(), &self.cfg.vr_hand_fixes(), &self.cfg.walk);
                        if self.steamvr_on {
                            vr::restart_steamvr();
                            self.toast("VR helper added. Restarting SteamVR...", GOOD);
                        } else {
                            self.toast("VR helper added. Start SteamVR to see your controllers.", GOOD);
                        }
                    }
                    Err(e) => self.toast(e, BAD),
                }
            }
        } else if self.vr_outdated {
            let mut clicked = false;
            banner(ui, ACCENT2, "Update VR fix", "This BubbyStick has new features (like Rescue mode). Update the SteamVR helper. SteamVR restarts if open.", Some(|ui: &mut Ui| {
                clicked = ui.add(primary("Update")).clicked();
            }));
            if clicked {
                let was_on = self.steamvr_on;
                match vr::install_driver() {
                    Ok(()) => {
                        self.vr_outdated = false;
                        if was_on {
                            vr::restart_steamvr();
                        }
                        self.toast("VR helper updated.", GOOD);
                    }
                    Err(e) => self.toast(e, BAD),
                }
            }
        } else if !self.steamvr_on {
            let mut clicked = false;
            banner(ui, TEXT_DIM, "SteamVR is off", "Start SteamVR to see your VR controllers. Saved VR fixes still work without this app.", Some(|ui: &mut Ui| {
                clicked = ui.add(secondary("Start SteamVR")).clicked();
            }));
            if clicked {
                let _ = open::that("steam://run/250820");
            }
        } else if self.vr_sticks.is_empty() {
            let mut clicked = false;
            banner(ui, TEXT_DIM, "Waiting for VR controllers", "Wake controllers (press a button). Just set up? Restart SteamVR once.", Some(|ui: &mut Ui| {
                clicked = ui.add(secondary("Restart SteamVR")).clicked();
            }));
            if clicked {
                vr::restart_steamvr();
            }
        }
        if self.cfg.has_pad_fixes() && !self.vigem {
            banner(ui, WARN, "Normal controller fix needs ViGEmBus + HidHide", "Free drivers. Install both, then reopen BubbyStick.", Some(|ui: &mut Ui| {
                if ui.add(secondary("Get ViGEmBus")).clicked() {
                    let _ = open::that("https://github.com/nefarius/ViGEmBus/releases");
                }
                if ui.add(secondary("Get HidHide")).clicked() {
                    let _ = open::that("https://github.com/nefarius/HidHide/releases");
                }
            }));
        }

        if devs.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                draw::stick(ui, 150.0, (0.0, 0.0), (0.0, 0.0), None, &[]);
                ui.add_space(8.0);
                ui.label(RichText::new("No controllers yet").size(20.0).strong());
                ui.label(RichText::new("Plug in a controller, or start SteamVR with your Rift S on.").color(TEXT_DIM));
            });
            return;
        }

        let mut scan_dev = None;
        let mut remove: Option<Vec<String>> = None;
        let mut parts: Option<String> = None;
        for d in devs {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(if d.kind == Kind::Vr { "VR" } else { "PAD" }).size(11.0).strong().color(ACCENT2));
                    ui.label(RichText::new(&d.title).size(17.0).strong());
                    if d.fixing {
                        draw::pill(ui, "fixed pad live", GOOD);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(primary("Scan drift")).clicked() {
                            scan_dev = Some(d.clone());
                        }
                        let ids: Vec<String> = d.sticks.iter().map(|s| s.id.clone()).filter(|i| self.cfg.fixes.contains_key(i)).collect();
                        if !ids.is_empty() && ui.add(secondary("Remove fix")).clicked() {
                            remove = Some(ids);
                        }
                    });
                });
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    for s in &d.sticks {
                        let fix = self.fix_for(&s.id);
                        let out = fix.map(|f| f.apply(s.raw.0, s.raw.1)).unwrap_or(s.raw);
                        let trail: Vec<(f32, f32)> = self.trails.get(&s.id).map(|t| t.iter().copied().collect()).unwrap_or_default();
                        Frame::new().fill(CARD_HI).corner_radius(CornerRadius::same(12)).inner_margin(Margin::same(10)).show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width(200.0);
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&s.name).strong());
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| match self.cfg.fixes.get(&s.id) {
                                        Some(f) if f.fix.mode != Mode::Normal => draw::pill(ui, "rescue", ACCENT2),
                                        Some(f) if f.result.rating == Rating::Unfixable => draw::pill(ui, "worn", BAD),
                                        Some(f) => draw::pill(ui, &format!("fixed {:.0}%", f.result.percent_fixed), GOOD),
                                        None => draw::pill(ui, "stock", TEXT_DIM),
                                    });
                                });
                                draw::stick(ui, 200.0, s.raw, out, fix, &trail);
                                if let Some(f) = self.cfg.fixes.get(&s.id).filter(|f| f.fix.mode != Mode::Normal) {
                                    ui.label(RichText::new(format!("Rescue mode: {}", f.fix.mode.label())).size(12.0).color(ACCENT2))
                                        .on_hover_text(f.fix.mode.blurb());
                                }
                                ui.label(RichText::new(format!("raw  {:+.2} {:+.2}", s.raw.0, s.raw.1)).monospace().size(11.0).color(BAD));
                                ui.label(RichText::new(format!("game {:+.2} {:+.2}", out.0, out.1)).monospace().size(11.0).color(GOOD));
                                if self.cfg.fixes.get(&s.id).is_some_and(|f| f.result.rating == Rating::Unfixable) && ui.small_button("Find parts online").clicked() {
                                    parts = Some(d.model.clone());
                                }
                            });
                        });
                    }
                });
                ui.add_space(4.0);
                let note = if d.kind == Kind::Vr {
                    "VR fix works in SteamVR games and OpenXR games on Meta's runtime. This app can stay closed."
                } else {
                    "Normal controller fix runs in BubbyStick. Keep it in the tray (starts with Windows)."
                };
                ui.label(RichText::new(note).size(11.5).color(TEXT_DIM));
            });
        }
        if let Some(d) = scan_dev {
            self.start_scan(d);
        }
        if let Some(ids) = remove {
            self.remove_fix(&ids);
            self.toast("Fix removed. Stick back to stock.", GOOD);
        }
        if let Some(m) = parts {
            self.open_url(parts_query(&m));
        }
    }

    fn scan_page(&mut self, ui: &mut Ui, devs: &[Device]) {
        let Some(scan) = &self.scan else { return };
        let title = scan.device.title.clone();
        let live = devs.iter().find(|d| d.key == scan.device.key).cloned();
        let step = scan.step;
        let elapsed = scan.step_start.elapsed().as_secs_f32() / self.speed;
        let mut start = false;
        let mut cancel = false;

        card(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(format!("Scanning {title}")).size(13.0).color(TEXT_DIM));
                match step {
                    None => {
                        ui.label(RichText::new("Quick drift test").size(26.0).strong());
                        ui.add_space(6.0);
                        ui.label("About 20 seconds. Follow the steps on screen:");
                        ui.add_space(4.0);
                        for (i, s) in STEPS.iter().enumerate() {
                            ui.label(RichText::new(format!("{}. {} - {}", i + 1, s.title, s.hint)).color(TEXT_DIM));
                        }
                        if scan.device.kind == Kind::Vr {
                            ui.add_space(4.0);
                            ui.label(RichText::new("Do both controllers at the same time.").color(ACCENT2));
                        }
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.add_space((ui.available_width() - 230.0).max(0.0) / 2.0);
                            start = ui.add(primary("Start test")).clicked();
                            cancel = ui.add(secondary("Cancel")).clicked();
                        });
                    }
                    Some(i) => {
                        let st = &STEPS[i];
                        let left = (st.secs - elapsed).max(0.0);
                        ui.label(RichText::new(format!("Step {} of {}", i + 1, STEPS.len())).color(ACCENT2));
                        ui.label(RichText::new(st.title).size(30.0).strong().color(if st.phase == Phase::Spin { ACCENT2 } else { Color32::WHITE }));
                        ui.label(RichText::new(st.hint).size(15.0));
                        ui.add_space(6.0);
                        let total: f32 = STEPS.iter().map(|s| s.secs).sum();
                        let done: f32 = STEPS[..i].iter().map(|s| s.secs).sum::<f32>() + elapsed.min(st.secs);
                        ui.add(egui::ProgressBar::new(done / total).desired_width(420.0).fill(ACCENT).text(format!("{left:.1}s")));
                        ui.add_space(4.0);
                        cancel = ui.add(secondary("Cancel")).clicked();
                    }
                }
            });
        });
        if let Some(d) = live {
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.add_space(((ui.available_width() - d.sticks.len() as f32 * 236.0) / 2.0).max(0.0));
                for s in &d.sticks {
                    let trail: Vec<(f32, f32)> = self.trails.get(&s.id).map(|t| t.iter().copied().collect()).unwrap_or_default();
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&s.name).strong());
                        draw::stick(ui, 220.0, s.raw, s.raw, None, &trail);
                    });
                }
            });
        } else {
            ui.colored_label(WARN, "Controller not seen right now. Wake it up (press a button).");
        }
        if start {
            if let Some(s) = &mut self.scan {
                s.step = Some(0);
                s.step_start = Instant::now();
            }
        }
        if cancel {
            self.scan = None;
            self.page = Page::Home;
        }
    }

    fn results_page(&mut self, ui: &mut Ui) {
        let mut back = false;
        let mut parts = false;
        let any_bad = self.results.iter().any(|r| r.result.rating == Rating::Unfixable);
        let any_rescue = self.results.iter().any(|r| r.applied && r.chosen.mode != Mode::Normal);
        // (index, fix) user picked: normal, a rescue mode, or "apply anyway"
        let mut pick: Option<(usize, StickFix)> = None;
        ui.label(RichText::new("Scan done").size(26.0).strong());
        ui.label(RichText::new("Fixes are applied already. Try them in a game. You can rescan or remove any time.").color(TEXT_DIM));
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            for (idx, r) in self.results.iter().enumerate() {
                let res = &r.result;
                let rescue_on = r.applied && r.chosen.mode != Mode::Normal;
                let col = if rescue_on {
                    ACCENT2
                } else {
                    match res.rating {
                        Rating::NoDrift | Rating::Great => GOOD,
                        Rating::Good => ACCENT2,
                        Rating::Tradeoff => WARN,
                        Rating::Unfixable => BAD,
                    }
                };
                card(ui, |ui| {
                    ui.set_width(300.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new(&r.name).size(16.0).strong());
                        let opt = res.rescue.iter().find(|o| o.fix.mode == r.chosen.mode && rescue_on);
                        let (frac, big, small) = if res.rating == Rating::NoDrift {
                            (1.0, "OK".to_string(), "no drift found".to_string())
                        } else if let Some(o) = opt {
                            (o.blocked / 100.0, format!("{:.0}%", o.blocked), "of drift blocked".to_string())
                        } else {
                            (res.percent_fixed / 100.0, format!("{:.0}%", res.percent_fixed), "of drift fixed".to_string())
                        };
                        draw::ring(ui, 170.0, frac, col, &big, &small);
                        let pill = if rescue_on {
                            format!("Rescue mode: {}", r.chosen.mode.label())
                        } else if res.rating == Rating::Unfixable && !r.applied {
                            "Too worn - not applied".into()
                        } else {
                            res.rating.label().into()
                        };
                        draw::pill(ui, &pill, col);
                        ui.add_space(4.0);
                        if rescue_on {
                            ui.label(RichText::new("Too worn for a normal fix, so Rescue mode is on.").size(12.5));
                            ui.label(RichText::new(r.chosen.mode.blurb()).size(12.5).color(ACCENT2));
                        } else {
                            ui.label(RichText::new(&res.note).size(12.5));
                        }
                        ui.add_space(4.0);
                        let mut rows = vec![
                            ("Drift at rest", format!("{:.0}%", res.drift * 100.0)),
                            ("Deadzone used", format!("{:.0}%", r.chosen.deadzone * 100.0)),
                        ];
                        match opt {
                            Some(o) => rows.push(("Directions kept", format!("{:.0}%", o.keeps))),
                            None => rows.push(("Full reach", if res.full_range { "yes".into() } else { "no".into() })),
                        }
                        grid_kv(ui, &rows);
                        if !res.rescue.is_empty() {
                            ui.add_space(6.0);
                            ui.label(RichText::new(if rescue_on { "Other modes:" } else { "Still drifting? Try Rescue mode:" }).size(12.0).color(TEXT_DIM));
                            if let Some(f) = mode_picker(ui, res, if r.applied { Some(r.chosen) } else { None }) {
                                pick = Some((idx, f));
                            }
                        }
                        if res.rating == Rating::Unfixable && !r.applied {
                            ui.add_space(4.0);
                            ui.label(RichText::new(format!("Not applied: it needs a {:.0}% deadzone, stick may feel dead.", res.fix.deadzone * 100.0)).size(12.0).color(WARN));
                            if res.rescue.is_empty() && ui.add(secondary("Apply anyway")).clicked() {
                                pick = Some((idx, res.fix));
                            }
                        }
                    });
                });
            }
        });
        if any_bad {
            ui.add_space(6.0);
            let body = if any_rescue {
                "Rescue mode keeps you playing for now. For a real fix, replace the thumbstick module or controller."
            } else {
                "Software fixed what it could. For a real fix, replace the thumbstick module or controller."
            };
            banner(ui, BAD, "Time for new sticks", body, Some(|ui: &mut Ui| {
                parts = ui.add(primary("Find Parts Online")).clicked();
            }));
        }
        ui.add_space(8.0);
        if ui.add(primary("Done")).clicked() {
            back = true;
        }
        if parts {
            self.open_url(parts_query(&self.results_model));
        }
        if let Some((i, f)) = pick {
            let r = &mut self.results[i];
            r.applied = true;
            r.chosen = f;
            let hidden = self.cfg.fixes.get(&r.id).map(|x| x.hidden.clone()).unwrap_or_default();
            self.cfg.fixes.insert(r.id.clone(), SavedFix { name: r.full_name.clone(), model: r.model.clone(), fix: f, result: r.result.clone(), hidden });
            let worn_normal = f.mode == Mode::Normal && r.result.rating == Rating::Unfixable;
            self.cfg.save();
            self.push_fixes();
            let msg = if f.mode == Mode::Normal { "Normal fix applied.".to_string() } else { format!("Rescue mode: {}.", f.mode.label()) };
            self.toast(msg, if worn_normal { WARN } else { GOOD });
        }
        if back {
            self.page = Page::Home;
        }
    }

    fn walk_page(&mut self, ui: &mut Ui) {
        let mut w = self.cfg.walk;
        ui.label(RichText::new("Walk mode").size(26.0).strong());
        ui.label(
            RichText::new("Walk in VR by swinging your arms or running in place. BubbyStick turns it into left stick movement, so it works in any game with smooth walking.")
                .color(TEXT_DIM),
        );
        ui.add_space(6.0);
        card(ui, |ui| {
            ui.horizontal(|ui| {
                let label = if w.on { "Walk mode ON" } else { "Walk mode OFF" };
                toggle(ui, &mut w.on, label);
                ui.add_space(12.0);
                ui.label(RichText::new(if w.on { "Put on your headset and try it." } else { "Turn on to start." }).color(TEXT_DIM));
            });
        });
        ui.add_enabled_ui(w.on, |ui| {
            card(ui, |ui| {
                ui.label(RichText::new("How do you want to walk?").size(16.0).strong());
                choice(ui, &mut w.method, &[
                    (0, "Swing arms", "Swing your arms like jogging. Faster swing = run."),
                    (1, "Run in place", "Jog on the spot. Your head bounce sets the speed."),
                ]);
            });
            card(ui, |ui| {
                ui.label(RichText::new("When should it work?").size(16.0).strong());
                choice(ui, &mut w.activation, &[
                    (0, "Always", "Just move. Punches, sword swings, ducking and two-hand moves never walk you."),
                    (1, "Hold left grip", "Only while you hold the left grip button."),
                    (2, "Hold right grip", "Only while you hold the right grip button."),
                ]);
            });
            card(ui, |ui| {
                ui.label(RichText::new("Which way do you go?").size(16.0).strong());
                choice(ui, &mut w.direction, &[
                    (0, "Where you look", "You walk toward where your head faces."),
                    (1, "Where hands point", "Look around freely while walking straight."),
                ]);
            });
            card(ui, |ui| {
                ui.label(RichText::new("Speed").size(16.0).strong());
                ui.add(egui::Slider::new(&mut w.sensitivity, 0.3..=3.0).text("Sensitivity (higher = less effort)").custom_formatter(|v, _| format!("{v:.1}x")));
                ui.add(egui::Slider::new(&mut w.max_speed, 0.2..=1.0).text("Top speed").custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
                if ui.small_button("Reset to defaults").clicked() {
                    w = crate::config::WalkSettings { on: w.on, ..Default::default() };
                }
            });
        });
        ui.label(
            RichText::new("Works in SteamVR games and in OpenXR games on Meta's runtime. Your real left stick still works on top. The Fix ON/OFF switch turns this off too.")
                .size(12.0)
                .color(TEXT_DIM),
        );
        if w != self.cfg.walk {
            self.cfg.walk = w;
            self.cfg.save();
            self.push_fixes();
        }
    }

    fn settings_page(&mut self, ui: &mut Ui) {
        let mut changed = false;
        card(ui, |ui| {
            ui.label(RichText::new("App").size(17.0).strong());
            if ui.checkbox(&mut self.cfg.close_to_tray, "Closing window keeps BubbyStick in tray").changed() {
                changed = true;
            }
            if ui.checkbox(&mut self.cfg.autostart, "Start with Windows (only needed for normal controllers)").changed() {
                config::set_autostart(self.cfg.autostart);
                changed = true;
            }
            ui.add_space(4.0);
            ui.label(RichText::new(format!(
                "VR helper: {}   ·   Meta/OpenXR games: {}   ·   ViGEmBus: {}   ·   HidHide: {}",
                if self.vr_driver { "installed" } else { "not installed" },
                if self.xr_layer { "fixed too" } else { "off" },
                if self.vigem { "yes" } else { "no" },
                if self.hidhide { "yes" } else { "no" }
            )).color(TEXT_DIM).size(12.0));
        });

        card(ui, |ui| {
            ui.label(RichText::new("Fine tune").size(17.0).strong());
            if self.cfg.fixes.is_empty() {
                ui.label(RichText::new("No fixes yet. Scan a controller first.").color(TEXT_DIM));
            }
            let mut remove = None;
            for (id, f) in self.cfg.fixes.iter_mut() {
                egui::CollapsingHeader::new(RichText::new(&f.name).strong()).id_salt(id).show(ui, |ui| {
                    if !f.result.rescue.is_empty() {
                        ui.label(RichText::new("Mode").size(12.0).color(TEXT_DIM));
                        if let Some(nf) = mode_picker(ui, &f.result, Some(f.fix)) {
                            f.fix = nf;
                            changed = true;
                        }
                        ui.label(RichText::new(f.fix.mode.blurb()).size(12.0).color(ACCENT2));
                    }
                    let mut fx = f.fix;
                    let mut c = false;
                    c |= ui.add(egui::Slider::new(&mut fx.deadzone, 0.0..=0.8).text("Deadzone").custom_formatter(|v, _| format!("{:.0}%", v * 100.0))).changed();
                    if fx.mode != Mode::PushToGo {
                        c |= ui.add(egui::Slider::new(&mut fx.outer, 0.5..=1.0).text("Full push at").custom_formatter(|v, _| format!("{:.0}%", v * 100.0))).changed();
                    }
                    if fx.mode == Mode::BlockDrift {
                        let mut deg = fx.width.to_degrees() * 2.0;
                        if ui.add(egui::Slider::new(&mut deg, 30.0..=180.0).text("Blocked slice").custom_formatter(|v, _| format!("{v:.0}°"))).changed() {
                            fx.width = (deg / 2.0).to_radians();
                            c = true;
                        }
                    }
                    if fx.mode == Mode::Normal {
                        c |= ui.add(egui::Slider::new(&mut fx.cx, -0.6..=0.6).text("Center X")).changed();
                        c |= ui.add(egui::Slider::new(&mut fx.cy, -0.6..=0.6).text("Center Y")).changed();
                    }
                    if c {
                        f.fix = fx.sane();
                        changed = true;
                    }
                    ui.horizontal(|ui| {
                        if ui.small_button("Reset to scan").clicked() {
                            f.fix = recommended(&f.result);
                            changed = true;
                        }
                        if ui.small_button("Remove fix").clicked() {
                            remove = Some(id.clone());
                        }
                    });
                });
            }
            if let Some(id) = remove {
                self.remove_fix(&[id]);
            }
        });

        card(ui, |ui| {
            ui.label(RichText::new("Revert").size(17.0).strong());
            ui.label(RichText::new("Removes all fixes, the SteamVR helper, hidden pads and autostart. Sticks go back to stock.").color(TEXT_DIM));
            if !self.confirm_revert {
                if ui.add(danger("Revert everything")).clicked() {
                    self.confirm_revert = true;
                }
            } else {
                ui.horizontal(|ui| {
                    ui.colored_label(WARN, "Sure?");
                    if ui.add(danger("Yes, revert")).clicked() {
                        self.confirm_revert = false;
                        self.revert_all();
                    }
                    if ui.add(secondary("No")).clicked() {
                        self.confirm_revert = false;
                    }
                });
            }
        });
        card(ui, |ui| {
            ui.label(RichText::new(format!("BubbyStick {}", env!("CARGO_PKG_VERSION"))).strong());
            ui.label(RichText::new("Made for Oculus Rift S stick drift. Works with any controller.").color(TEXT_DIM));
        });
        if changed {
            self.cfg.save();
            self.push_fixes();
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, root: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(root);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.engine.stop();
    }
}

impl App {
    pub fn draw(&mut self, root: &mut Ui) {
        let ctx = &root.ctx().clone();
        if self.first_frame {
            self.first_frame = false;
            if self.start_hidden {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                self.visible.store(false, Ordering::Relaxed);
            }
        }
        if self.quit.load(Ordering::Relaxed) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        // close button -> tray (if wanted)
        if ctx.input(|i| i.viewport().close_requested()) && !self.quit.load(Ordering::Relaxed) && self.cfg.close_to_tray {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.visible.store(false, Ordering::Relaxed);
            self.trails.clear();
            return;
        }
        if !self.visible.load(Ordering::Relaxed) {
            return;
        }

        self.poll();
        let devs = self.devices();
        self.record_trails(&devs);
        self.tick_scan(&devs);

        egui::CentralPanel::default().frame(Frame::new().fill(BG)).show(root, |ui| {
            self.header(ui);
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                Frame::new().inner_margin(Margin::symmetric(18, 12)).show(ui, |ui| match self.page {
                    Page::Home => self.home(ui, &devs),
                    Page::Scan => self.scan_page(ui, &devs),
                    Page::Results => self.results_page(ui),
                    Page::Settings => self.settings_page(ui),
                    Page::Walk => self.walk_page(ui),
                });
            });
        });

        if let Some((msg, col, at)) = &self.toast {
            if at.elapsed() > Duration::from_secs(5) {
                self.toast = None;
            } else {
                egui::Area::new(root.scope_id().with("toast")).anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -20.0)).show(ctx, |ui| {
                    Frame::new().fill(CARD_HI).stroke(egui::Stroke::new(1.0, *col)).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
                        ui.colored_label(*col, msg.as_str());
                    });
                });
            }
        }

        // live sticks need smooth redraw; idle = slow
        let live = self.page == Page::Scan || !devs.is_empty() || self.toast.is_some();
        ctx.request_repaint_after(if live { Duration::from_millis(16) } else { Duration::from_millis(500) });
    }
}

// ---------------- helpers ----------------

fn nice_vr_title(model: &str) -> String {
    let m = model.to_lowercase();
    if m.contains("rift s") {
        "Oculus Rift S controllers".into()
    } else if m.contains("quest") {
        "Meta Quest controllers".into()
    } else if m.contains("oculus") || m.contains("touch") {
        "Oculus Touch controllers".into()
    } else if m.contains("knuckles") || m.contains("index") {
        "Valve Index controllers".into()
    } else {
        format!("{model} (VR)")
    }
}

pub fn parts_query(model: &str) -> String {
    let m = model.to_lowercase();
    let base = if m.contains("rift s") || m.contains("oculus") || m.contains("touch") {
        "Oculus Rift S Touch controller thumbstick joystick replacement repair".to_string()
    } else if model.trim().is_empty() {
        "controller joystick replacement repair".to_string()
    } else {
        format!("{model} joystick replacement repair")
    };
    let enc: String = base
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            b' ' => "+".into(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    format!("https://www.google.com/search?q={enc}")
}

fn style(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = CARD;
    v.extreme_bg_color = Color32::from_rgb(10, 11, 20);
    v.selection.bg_fill = ACCENT;
    v.hyperlink_color = ACCENT2;
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = CornerRadius::same(8);
    }
    v.widgets.inactive.weak_bg_fill = CARD_HI;
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(44, 48, 80);
    v.widgets.active.weak_bg_fill = ACCENT;
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 6.0);
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(14.0));
        s.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
    });
}

fn card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(CARD)
        .stroke(egui::Stroke::new(1.0, Color32::from_rgb(40, 44, 72)))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::same(16))
        .shadow(egui::epaint::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(90) })
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width().min(260.0));
            add(ui)
        });
    ui.add_space(10.0);
}

fn banner(ui: &mut Ui, col: Color32, title: &str, body: &str, extra: Option<impl FnOnce(&mut Ui)>) {
    Frame::new()
        .fill(col.gamma_multiply(0.10))
        .stroke(egui::Stroke::new(1.0, col.gamma_multiply(0.6)))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(title).strong().color(col));
                    ui.label(RichText::new(body).size(12.5));
                });
                if let Some(f) = extra {
                    ui.with_layout(Layout::right_to_left(Align::Center), f);
                }
            });
        });
    ui.add_space(8.0);
}

fn primary(t: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(t.to_string()).strong().color(Color32::WHITE)).fill(ACCENT).corner_radius(CornerRadius::same(10))
}

fn secondary(t: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(t.to_string())).fill(CARD_HI).corner_radius(CornerRadius::same(10))
}

fn danger(t: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(t.to_string()).strong().color(Color32::WHITE)).fill(Color32::from_rgb(170, 50, 75)).corner_radius(CornerRadius::same(10))
}

/// Fix the scan picks: rescue mode for worn sticks when one works, else normal.
fn recommended(res: &ScanResult) -> StickFix {
    match res.rescue.first() {
        Some(o) if res.rating == Rating::Unfixable => o.fix,
        _ => res.fix,
    }
}

/// Row of mode buttons (Normal + rescue modes that work). Returns new pick.
fn mode_picker(ui: &mut Ui, res: &ScanResult, current: Option<StickFix>) -> Option<StickFix> {
    let mut out = None;
    let opts = std::iter::once((res.fix, "Normal".to_string())).chain(res.rescue.iter().map(|o| (o.fix, o.fix.mode.label().to_string())));
    ui.horizontal_wrapped(|ui| {
        for (f, label) in opts {
            let on = current.is_some_and(|c| c.mode == f.mode);
            let b = egui::Button::selectable(on, RichText::new(label).size(12.5)).corner_radius(CornerRadius::same(10));
            if ui.add(b).on_hover_text(f.mode.blurb()).clicked() && !on {
                out = Some(f);
            }
        }
    });
    out
}

/// Big option buttons with a short explainer under the picked one.
fn choice(ui: &mut Ui, val: &mut u8, opts: &[(u8, &str, &str)]) {
    ui.horizontal_wrapped(|ui| {
        for (v, label, _) in opts {
            let b = egui::Button::selectable(*val == *v, RichText::new(*label).size(14.5)).min_size(vec2(150.0, 34.0)).corner_radius(CornerRadius::same(10));
            if ui.add(b).clicked() {
                *val = *v;
            }
        }
    });
    if let Some((_, _, help)) = opts.iter().find(|o| o.0 == *val) {
        ui.label(RichText::new(*help).size(12.5).color(ACCENT2));
    }
}

fn grid_kv(ui: &mut Ui, rows: &[(&str, String)]) {
    egui::Grid::new(ui.next_auto_id()).num_columns(2).spacing(vec2(18.0, 2.0)).show(ui, |ui| {
        for (k, v) in rows {
            ui.label(RichText::new(*k).color(TEXT_DIM).size(12.0));
            ui.label(RichText::new(v).size(12.0).strong());
            ui.end_row();
        }
    });
}

/// iOS style switch.
fn toggle(ui: &mut Ui, on: &mut bool, label: &str) -> egui::Response {
    let size = vec2(44.0, 24.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, egui::Sense::click());
    // text is clickable too
    let text = ui.add(egui::Label::new(RichText::new(label).strong().color(if *on { GOOD } else { TEXT_DIM })).sense(egui::Sense::click()));
    if resp.clicked() || text.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let p = ui.painter();
    p.rect_filled(rect, 12.0, if *on { GOOD.gamma_multiply(0.85) } else { CARD_HI });
    let x = egui::lerp(rect.left() + 12.0..=rect.right() - 12.0, t);
    p.circle_filled(egui::pos2(x, rect.center().y), 9.0, Color32::WHITE);
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_url_rift() {
        let u = parts_query("Oculus Rift S (Left Controller)");
        assert!(u.starts_with("https://www.google.com/search?q=Oculus+Rift+S"));
        assert!(!u.contains(' '));
    }

    #[test]
    fn parts_url_pad_encodes() {
        let u = parts_query("Xbox Controller & Co");
        assert!(u.contains("%26"));
    }

    #[test]
    fn vr_titles() {
        assert_eq!(nice_vr_title("Oculus Rift S (Left Controller)"), "Oculus Rift S controllers");
        assert_eq!(nice_vr_title("Knuckles Left"), "Valve Index controllers");
    }

    // ---------- headless UI test: full flow like a user ----------
    // UI tests share BUBBYSTICK_DATA env var: run one at a time
    static UI_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    use egui_kittest::kittest::Queryable;
    use egui_kittest::Harness;

    fn vr_stick(serial: &str, role: i32, raw: (f32, f32)) -> VrStick {
        VrStick { serial: serial.into(), model: "Oculus Rift S (Left Controller)".into(), role, raw, out: raw, fixed: false }
    }

    /// Fake hands: drifting left stick, healthy right stick. Spins when tutorial says spin.
    fn feed(app: &mut App, frame: u32) {
        feed_rest(app, frame, (0.18, -0.09));
    }

    fn feed_rest(app: &mut App, frame: u32, rest: (f32, f32)) {
        let n = ((frame as f32) * 1.7).sin() * 0.02;
        let (l, r) = match app.scan_phase() {
            Some(Phase::Spin) => {
                let a = frame as f32 * 0.35;
                ((a.cos(), a.sin()), (a.cos(), a.sin()))
            }
            _ => ((rest.0 + n, rest.1 + n * 0.5), (0.01 * n, -0.005)),
        };
        app.test_vr = Some(vec![vr_stick("TEST_LEFT", 1, l), vr_stick("TEST_RIGHT", 2, r)]);
    }

    fn run_frames(h: &mut Harness<'_, App>, n: u32, start: &mut u32) {
        for _ in 0..n {
            *start += 1;
            let f = *start;
            feed(h.state_mut(), f);
            h.step();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn ui_full_flow() {
        let _g = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("bubbystick_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // SAFETY: only this test reads/writes this var
        unsafe { std::env::set_var("BUBBYSTICK_DATA", &dir) };

        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, false, Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
        app.speed = 0.05; // 20 s scan -> 1 s
        app.steamvr_dir = true;
        app.vr_driver = true;
        app.steamvr_on = true;
        app.test_vr = Some(vec![]); // no real SteamVR checks on first frame
        let mut h = Harness::builder().with_size(vec2(1000.0, 900.0)).build_ui_state(|ui, a: &mut App| a.draw(ui), app);
        let mut f = 0;
        run_frames(&mut h, 3, &mut f);

        // home: device card shows
        h.get_by_label("Oculus Rift S controllers");
        h.get_by_label("Left controller");
        h.get_by_label("Right controller");
        assert_eq!(h.get_all_by_label("stock").count(), 2);

        // start scan
        h.get_by_label("Scan drift").click();
        run_frames(&mut h, 2, &mut f);
        h.get_by_label("Quick drift test");
        h.get_by_label("Start test").click();
        run_frames(&mut h, 2, &mut f);
        assert!(h.state().scan_phase().is_some(), "scan started");
        h.get_by_label("Hands off");

        // let it run (1 s fast scan)
        let t = Instant::now();
        while h.state().page != Page::Results && t.elapsed() < Duration::from_secs(10) {
            run_frames(&mut h, 5, &mut f);
        }
        assert!(h.state().page == Page::Results, "scan finished");
        h.get_by_label("Scan done");
        h.get_by_label_contains("of drift fixed");
        h.get_by_label_contains("no drift found");
        let res = &h.state().results;
        assert_eq!(res.len(), 2);
        let left = res.iter().find(|r| r.name == "Left controller").unwrap();
        assert!(left.result.percent_fixed > 95.0, "left fixed {:?}", left.result);
        assert!(matches!(left.result.rating, Rating::Great | Rating::Good), "{:?}", left.result);

        // fix saved + written for driver
        let cfg = Config::load();
        assert!(cfg.fixes.contains_key("vr:TEST_LEFT"));
        assert!(!cfg.fixes.contains_key("vr:TEST_RIGHT"));
        let drv = std::fs::read_to_string(dir.join("vr_fix.cfg")).unwrap();
        assert!(drv.contains("enabled 1") && drv.contains("stick TEST_LEFT"), "{drv}");
        // OpenXR layer copy by hand (left = 1), right healthy = no line
        assert!(drv.lines().any(|l| l.starts_with("hand 1 ")), "{drv}");
        assert!(!drv.lines().any(|l| l.starts_with("hand 2 ")), "{drv}");

        // back home: pill shows fix
        h.get_by_label("Done").click();
        run_frames(&mut h, 3, &mut f);
        h.get_by_label_contains("fixed ");
        assert_eq!(h.get_all_by_label("stock").count(), 1);

        // master switch off -> driver config disabled
        h.get_by_label("Fix ON").click();
        run_frames(&mut h, 3, &mut f);
        h.get_by_label("Fix OFF");
        assert!(std::fs::read_to_string(dir.join("vr_fix.cfg")).unwrap().contains("enabled 0"));
        h.get_by_label("Fix OFF").click();
        run_frames(&mut h, 3, &mut f);
        assert!(std::fs::read_to_string(dir.join("vr_fix.cfg")).unwrap().contains("enabled 1"));

        // settings: fine tune listed, revert all
        h.get_by_label("Settings").click();
        run_frames(&mut h, 3, &mut f);
        h.get_by_label("Fine tune");
        h.get_by_label_contains("Left controller");
        h.get_by_label("Revert everything").click();
        run_frames(&mut h, 2, &mut f);
        h.get_by_label("Yes, revert").click();
        run_frames(&mut h, 2, &mut f);
        assert!(h.state().cfg.fixes.is_empty());
        assert!(Config::load().fixes.is_empty());
        h.get_by_label("No fixes yet. Scan a controller first.");

        // memory: trails stay bounded after many frames
        h.get_by_label("Controllers").click();
        run_frames(&mut h, 300, &mut f);
        assert!(h.state().trails.values().all(|t| t.len() <= 90));

        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ui_unfixable_shows_parts_button() {
        let _g = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("bubbystick_test2_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        unsafe { std::env::set_var("BUBBYSTICK_DATA", &dir) };
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, false, Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
        // pretend scan already ran: worn stick
        app.results = vec![ScanOutcome {
            id: "vr:TEST_LEFT".into(),
            full_name: "Rift S - Left controller".into(),
            model: "Oculus Rift S (Left Controller)".into(),
            applied: false,
            chosen: StickFix::default(),
            name: "Left controller".into(),
            result: ScanResult {
                fix: StickFix { cx: 0.5, cy: 0.0, deadzone: 0.5, outer: 1.0, ..Default::default() },
                rating: Rating::Unfixable,
                drift: 0.6,
                percent_fixed: 80.0,
                full_range: true,
                note: "worn".into(),
                rescue: vec![],
            },
        }];
        app.results_model = "Oculus Rift S (Left Controller)".into();
        app.page = Page::Results;
        let mut h = Harness::builder().with_size(vec2(1000.0, 900.0)).build_ui_state(|ui, a: &mut App| a.draw(ui), app);
        h.run_steps(3);
        h.get_by_label("Time for new sticks");
        h.get_by_label("Find Parts Online").click();
        h.run_steps(2);
        let url = h.state().last_url.clone().unwrap();
        assert!(url.contains("google.com/search?q=Oculus+Rift+S"), "{url}");
        // worn fix not applied until user asks
        assert!(h.state().cfg.fixes.is_empty());
        h.get_by_label("Apply anyway").click();
        h.run_steps(2);
        assert!(h.state().cfg.fixes.contains_key("vr:TEST_LEFT"));
    }

    /// Broken stick that rests at full back (like dev's Rift S): scan picks
    /// Rescue mode by itself, driver gets it, user can switch modes.
    #[test]
    fn ui_rescue_flow() {
        let _g = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("bubbystick_test3_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        unsafe { std::env::set_var("BUBBYSTICK_DATA", &dir) };
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, false, Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
        app.speed = 0.05;
        app.steamvr_dir = true;
        app.vr_driver = true;
        app.vr_outdated = false;
        app.steamvr_on = true;
        app.test_vr = Some(vec![]); // no real SteamVR checks on first frame
        let mut h = Harness::builder().with_size(vec2(1000.0, 1000.0)).build_ui_state(|ui, a: &mut App| a.draw(ui), app);
        let mut f = 0u32;
        let stuck = (0.0, -0.95);
        let run = |h: &mut Harness<'_, App>, n: u32, f: &mut u32| {
            for _ in 0..n {
                *f += 1;
                feed_rest(h.state_mut(), *f, stuck);
                h.step();
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        run(&mut h, 3, &mut f);
        h.get_by_label("Scan drift").click();
        run(&mut h, 2, &mut f);
        h.get_by_label("Start test").click();
        let t = Instant::now();
        while h.state().page != Page::Results && t.elapsed() < Duration::from_secs(10) {
            run(&mut h, 5, &mut f);
        }
        assert!(h.state().page == Page::Results);
        let left = h.state().results.iter().find(|r| r.name == "Left controller").unwrap();
        assert_eq!(left.result.rating, Rating::Unfixable, "{:?}", left.result);
        assert!(left.applied, "rescue auto applied");
        assert_eq!(left.chosen.mode, Mode::BlockDrift, "{:?}", left.result.rescue);
        h.get_by_label("Rescue mode: Block drift side");
        h.get_by_label_contains("of drift blocked");
        h.get_by_label("Time for new sticks");
        let drv = std::fs::read_to_string(dir.join("vr_fix.cfg")).unwrap();
        let line = drv.lines().find(|l| l.starts_with("stick TEST_LEFT")).expect("left in driver cfg");
        assert_eq!(line.split_whitespace().count(), 9, "{line}");
        assert_eq!(line.split_whitespace().nth(6), Some("3"), "{line}");

        // user wants forward only
        h.get_by_label("Forward only").click();
        run(&mut h, 3, &mut f);
        assert_eq!(h.state().cfg.fixes["vr:TEST_LEFT"].fix.mode, Mode::Forward);
        h.get_by_label("Rescue mode: Forward only");
        let drv = std::fs::read_to_string(dir.join("vr_fix.cfg")).unwrap();
        assert!(drv.lines().any(|l| l.starts_with("stick TEST_LEFT") && l.split_whitespace().nth(6) == Some("1")), "{drv}");
        assert!(drv.lines().any(|l| l.starts_with("hand 1 ") && l.split_whitespace().nth(6) == Some("1")), "layer gets forward only too: {drv}");
        // stuck stick now gives nothing to game, forward push walks
        let fx = h.state().cfg.fixes["vr:TEST_LEFT"].fix;
        assert_eq!(fx.apply(0.0, -0.95), (0.0, 0.0));
        assert!(fx.apply(0.0, 1.0).1 > 0.95);

        // home pill + settings picker
        h.get_by_label("Done").click();
        run(&mut h, 3, &mut f);
        h.get_by_label("Rescue mode: Forward only");
        h.get_by_label("rescue");
        h.get_by_label("Settings").click();
        run(&mut h, 3, &mut f);
        h.get_by_label_contains("Left controller").click();
        run(&mut h, 10, &mut f);
        h.get_by_label("Normal").click();
        run(&mut h, 3, &mut f);
        assert_eq!(h.state().cfg.fixes["vr:TEST_LEFT"].fix.mode, Mode::Normal);
        h.get_by_label("Reset to scan").click();
        run(&mut h, 3, &mut f);
        assert_eq!(h.state().cfg.fixes["vr:TEST_LEFT"].fix.mode, Mode::BlockDrift);
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Walk mode page: toggles + choices reach driver/layer config.
    #[test]
    fn ui_walk_page() {
        let _g = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("bubbystick_test4_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        unsafe { std::env::set_var("BUBBYSTICK_DATA", &dir) };
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, false, Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
        app.test_vr = Some(vec![]);
        let mut h = Harness::builder().with_size(vec2(1000.0, 1000.0)).build_ui_state(|ui, a: &mut App| a.draw(ui), app);
        h.run_steps(2);
        h.get_by_label("Walk mode").click();
        h.run_steps(2);
        h.get_by_label("Walk mode OFF").click();
        h.run_steps(2);
        assert!(h.state().cfg.walk.on);
        let cfg = || std::fs::read_to_string(dir.join("vr_fix.cfg")).unwrap_or_default();
        assert!(cfg().contains("walk 1 0 0 0 1.00 1.00"), "{}", cfg());
        h.get_by_label("Run in place").click();
        h.run_steps(2);
        h.get_by_label("Hold left grip").click();
        h.run_steps(2);
        h.get_by_label("Where hands point").click();
        h.run_steps(2);
        assert!(cfg().contains("walk 1 1 1 1 1.00 1.00"), "{}", cfg());
        h.get_by_label_contains("Jog on the spot");
        assert_eq!(Config::load().walk.method, 1, "saved to config.json");
        h.get_by_label("Reset to defaults").click();
        h.run_steps(2);
        assert!(cfg().contains("walk 1 0 0 0 1.00 1.00"), "{}", cfg());
        // master switch off -> driver/layer see enabled 0 (walk stops too)
        h.get_by_label("Fix ON").click();
        h.run_steps(2);
        assert!(cfg().contains("enabled 0"));
        h.get_by_label("Walk mode ON").click();
        h.run_steps(2);
        assert!(cfg().contains("walk 0 "), "{}", cfg());
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Renders every page to docs/screenshots (run: cargo test ui_screenshots -- --ignored)
    #[test]
    #[ignore]
    fn ui_screenshots() {
        let _g = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/screenshots");
        std::fs::create_dir_all(&out).unwrap();
        let dir = std::env::temp_dir().join(format!("bubbystick_shots_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        unsafe { std::env::set_var("BUBBYSTICK_DATA", &dir) };
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, false, Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
        app.speed = 0.15;
        app.steamvr_dir = true;
        app.vr_driver = true;
        app.steamvr_on = true;
        app.test_vr = Some(vec![]); // no real SteamVR checks on first frame
        let mut h = Harness::builder().with_size(vec2(1000.0, 760.0)).wgpu().build_ui_state(|ui, a: &mut App| a.draw(ui), app);
        let mut f = 0;
        let shot = |h: &mut Harness<'_, App>, name: &str| {
            let img = h.render().expect("render");
            img.save(out.join(format!("{name}.png"))).unwrap();
        };
        run_frames(&mut h, 60, &mut f);
        shot(&mut h, "1_home_drift");
        h.get_by_label("Scan drift").click();
        run_frames(&mut h, 3, &mut f);
        shot(&mut h, "2_scan_intro");
        h.get_by_label("Start test").click();
        while h.state().scan_phase() != Some(Phase::Spin) {
            run_frames(&mut h, 1, &mut f);
        }
        run_frames(&mut h, 40, &mut f);
        shot(&mut h, "3_scan_spin");
        while h.state().page != Page::Results {
            run_frames(&mut h, 5, &mut f);
        }
        run_frames(&mut h, 5, &mut f);
        shot(&mut h, "4_results");
        h.get_by_label("Done").click();
        run_frames(&mut h, 60, &mut f);
        shot(&mut h, "5_home_fixed");
        h.get_by_label("Settings").click();
        run_frames(&mut h, 3, &mut f);
        h.get_by_label_contains("Left controller").click();
        run_frames(&mut h, 10, &mut f);
        shot(&mut h, "6_settings");
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Rescue screens to docs/screenshots (run: cargo test ui_screenshots_rescue -- --ignored)
    #[test]
    #[ignore]
    fn ui_screenshots_rescue() {
        let _g = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/screenshots");
        let dir = std::env::temp_dir().join(format!("bubbystick_shots2_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        unsafe { std::env::set_var("BUBBYSTICK_DATA", &dir) };
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, false, Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
        app.speed = 0.15;
        app.steamvr_dir = true;
        app.vr_driver = true;
        app.vr_outdated = false;
        app.steamvr_on = true;
        app.test_vr = Some(vec![]); // no real SteamVR checks on first frame
        let mut h = Harness::builder().with_size(vec2(1000.0, 860.0)).wgpu().build_ui_state(|ui, a: &mut App| a.draw(ui), app);
        let mut f = 0u32;
        let run = |h: &mut Harness<'_, App>, n: u32, f: &mut u32| {
            for _ in 0..n {
                *f += 1;
                feed_rest(h.state_mut(), *f, (0.03, -0.93));
                h.step();
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        let shot = |h: &mut Harness<'_, App>, name: &str| h.render().expect("render").save(out.join(format!("{name}.png"))).unwrap();
        run(&mut h, 3, &mut f);
        h.get_by_label("Scan drift").click();
        run(&mut h, 3, &mut f);
        h.get_by_label("Start test").click();
        while h.state().page != Page::Results {
            run(&mut h, 5, &mut f);
        }
        run(&mut h, 5, &mut f);
        shot(&mut h, "7_rescue_results");
        h.get_by_label("Done").click();
        run(&mut h, 60, &mut f);
        shot(&mut h, "8_home_rescue");
        h.get_by_label("Settings").click();
        run(&mut h, 3, &mut f);
        h.get_by_label_contains("Left controller").click();
        run(&mut h, 10, &mut f);
        shot(&mut h, "9_settings_rescue");
        h.get_by_label("Walk mode").click();
        run(&mut h, 3, &mut f);
        h.get_by_label("Walk mode OFF").click();
        run(&mut h, 10, &mut f);
        shot(&mut h, "10_walk_mode");
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

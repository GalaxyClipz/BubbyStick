//! Saved settings: %APPDATA%\BubbyStick\config.json

use crate::fix::{ScanResult, StickFix};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedFix {
    pub name: String,
    pub model: String,
    pub fix: StickFix,
    pub result: ScanResult,
    /// HidHide paths we hid for this pad (to undo later)
    #[serde(default)]
    pub hidden: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub enabled: bool,
    pub close_to_tray: bool,
    pub autostart: bool,
    /// stick id -> fix. ids: "vr:<serial>", "pad:<key>:L"
    pub fixes: BTreeMap<String, SavedFix>,
}

impl Default for Config {
    fn default() -> Self {
        Self { enabled: true, close_to_tray: true, autostart: false, fixes: BTreeMap::new() }
    }
}

impl Config {
    fn path() -> std::path::PathBuf {
        crate::vr::data_dir().join("config.json")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let dir = crate::vr::data_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let tmp = dir.join("config.json.tmp");
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(tmp, Self::path());
            }
        }
    }

    pub fn vr_fixes(&self) -> Vec<(String, StickFix)> {
        self.fixes
            .iter()
            .filter_map(|(k, v)| k.strip_prefix("vr:").map(|s| (s.to_string(), v.fix)))
            .collect()
    }

    /// VR fixes by hand (1 left, 2 right) for OpenXR layer. Hand from stick name.
    pub fn vr_hand_fixes(&self) -> Vec<(i32, StickFix)> {
        use crate::fix::Hand;
        let mut out: Vec<(i32, StickFix)> = vec![];
        for (k, v) in &self.fixes {
            if !k.starts_with("vr:") {
                continue;
            }
            let stick = v.name.rsplit(" - ").next().unwrap_or("");
            let hand = match Hand::from_name(stick) {
                Hand::Left => 1,
                Hand::Right => 2,
                Hand::Unknown => continue,
            };
            if !out.iter().any(|(h, _)| *h == hand) {
                out.push((hand, v.fix));
            }
        }
        out
    }

    pub fn has_pad_fixes(&self) -> bool {
        self.fixes.keys().any(|k| k.starts_with("pad:"))
    }
}

/// Start with Windows (needed only for normal controller fixes).
pub fn set_autostart(on: bool) {
    if crate::vr::test_mode() {
        return;
    }
    use std::os::windows::process::CommandExt;
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    let mut c = std::process::Command::new("reg");
    if on {
        let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        c.args(["add", key, "/v", "BubbyStick", "/t", "REG_SZ", "/d", &format!("\"{exe}\" --tray"), "/f"]);
    } else {
        c.args(["delete", key, "/v", "BubbyStick", "/f"]);
    }
    c.creation_flags(0x0800_0000);
    let _ = c.output();
}

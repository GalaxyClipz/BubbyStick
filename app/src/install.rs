#![cfg_attr(debug_assertions, allow(dead_code))] // install runs only in release builds
//! Install BubbyStick like a normal Windows app (per user, no admin):
//! %LOCALAPPDATA%\Programs\BubbyStick\BubbyStick.exe + Start menu + Desktop
//! shortcut + entry in Settings > Apps (with Uninstall).

use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const NO_WINDOW: u32 = 0x0800_0000;
const DETACHED: u32 = 0x0000_0008;
const UNINSTALL_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\BubbyStick";

pub fn install_dir() -> PathBuf {
    dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("Programs").join("BubbyStick")
}

pub fn installed_exe() -> PathBuf {
    install_dir().join("BubbyStick.exe")
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// Running from the installed copy?
pub fn is_installed_copy() -> bool {
    std::env::current_exe().map(|e| same_path(&e, &installed_exe())).unwrap_or(false)
}

fn run_hidden(exe: &str, args: &[&str]) -> bool {
    let mut c = Command::new(exe);
    c.args(args);
    #[cfg(windows)]
    c.creation_flags(NO_WINDOW);
    c.output().map(|o| o.status.success()).unwrap_or(false)
}

fn shortcut(lnk: &Path, target: &Path) {
    let ps = format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}');$s.TargetPath='{}';$s.IconLocation='{},0';$s.Description='Stick drift fixer + Walk mode';$s.Save()",
        lnk.display().to_string().replace('\'', "''"),
        target.display().to_string().replace('\'', "''"),
        target.display().to_string().replace('\'', "''")
    );
    run_hidden("powershell", &["-NoProfile", "-NonInteractive", "-Command", &ps]);
}

fn start_menu_lnk() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join(r"Microsoft\Windows\Start Menu\Programs\BubbyStick.lnk"))
}

fn desktop_lnk() -> Option<PathBuf> {
    dirs::desktop_dir().map(|d| d.join("BubbyStick.lnk"))
}

pub enum Outcome {
    /// copied/updated: start installed copy (true = first install)
    Installed(PathBuf, bool),
    /// installed copy is running and older: user must quit it first
    Busy,
}

/// Copy this exe into Programs and register it. Safe to call on every launch of
/// a downloaded copy (updates the installed one).
pub fn install() -> Result<Outcome, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = install_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let dst = installed_exe();
    let bytes = std::fs::read(&me).map_err(|e| e.to_string())?;
    let first = !dst.exists();
    if std::fs::read(&dst).ok().as_deref() != Some(&bytes[..]) && std::fs::write(&dst, &bytes).is_err() {
        return Ok(Outcome::Busy);
    }
    if let Some(l) = start_menu_lnk() {
        shortcut(&l, &dst);
    }
    if first {
        // desktop icon only on first install (user may delete it)
        if let Some(l) = desktop_lnk() {
            shortcut(&l, &dst);
        }
    }
    let exe = dst.display().to_string();
    let kb = (bytes.len() / 1024).to_string();
    let uninstall = format!("\"{exe}\" --uninstall");
    let dirs = dir.display().to_string();
    for (name, kind, val) in [
        ("DisplayName", "REG_SZ", "BubbyStick"),
        ("DisplayVersion", "REG_SZ", env!("CARGO_PKG_VERSION")),
        ("Publisher", "REG_SZ", "GalaxyClipz"),
        ("DisplayIcon", "REG_SZ", exe.as_str()),
        ("InstallLocation", "REG_SZ", dirs.as_str()),
        ("UninstallString", "REG_SZ", uninstall.as_str()),
        ("URLInfoAbout", "REG_SZ", "https://github.com/GalaxyClipz/BubbyStick"),
        ("NoModify", "REG_DWORD", "1"),
        ("NoRepair", "REG_DWORD", "1"),
        ("EstimatedSize", "REG_DWORD", kb.as_str()),
    ] {
        run_hidden("reg", &["add", UNINSTALL_KEY, "/v", name, "/t", kind, "/d", val, "/f"]);
    }
    Ok(Outcome::Installed(dst, first))
}

/// Remove everything BubbyStick added, then the app itself.
pub fn uninstall() -> String {
    // stop other running copies (tray) so files are free
    let me = std::process::id().to_string();
    run_hidden("taskkill", &["/F", "/FI", "IMAGENAME eq BubbyStick.exe", "/FI", &format!("PID ne {me}")]);
    std::thread::sleep(std::time::Duration::from_millis(500));
    let cfg = crate::config::Config::load();
    for f in cfg.fixes.values() {
        crate::pads::unhide(&f.hidden);
    }
    let mut msg = "BubbyStick was removed. Your sticks are back to stock.".to_string();
    if let Err(e) = crate::vr::uninstall_driver() {
        if crate::vr::driver_installed() {
            msg = format!("BubbyStick was removed, but the SteamVR part could not be removed: {e}");
        }
    }
    crate::vr::uninstall_xr_layer();
    crate::config::set_autostart(false);
    let _ = std::fs::remove_dir_all(crate::vr::data_dir());
    for l in [start_menu_lnk(), desktop_lnk()].into_iter().flatten() {
        let _ = std::fs::remove_file(l);
    }
    run_hidden("reg", &["delete", UNINSTALL_KEY, "/f"]);
    msg
}

/// Exe can't delete itself while running: remove the folder 2 s after we exit.
pub fn delete_app_folder_after_exit() {
    let d = install_dir().display().to_string();
    let mut c = Command::new("cmd");
    c.args(["/d", "/c"]);
    #[cfg(windows)]
    {
        // raw: cmd.exe needs plain quotes, not Rust's escaped ones
        c.raw_arg(format!("ping 127.0.0.1 -n 3 >nul & rmdir /s /q \"{d}\""));
        c.creation_flags(NO_WINDOW | DETACHED);
    }
    let _ = c.spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_look_right() {
        let e = installed_exe();
        assert!(e.ends_with(r"Programs\BubbyStick\BubbyStick.exe"), "{e:?}");
        assert!(start_menu_lnk().unwrap().ends_with(r"Start Menu\Programs\BubbyStick.lnk"));
    }

    #[test]
    fn test_binary_is_not_installed_copy() {
        assert!(!is_installed_copy());
    }
}

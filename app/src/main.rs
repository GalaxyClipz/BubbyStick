#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! BubbyStick: find stick drift, measure it, fix it.

mod app;
mod config;
mod draw;
mod fix;
mod install;
mod pads;
mod vr;

use eframe::egui;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const TITLE: &str = "BubbyStick";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn find_window() -> windows_sys::Win32::Foundation::HWND {
    let t = wide(TITLE);
    unsafe { FindWindowW(std::ptr::null(), t.as_ptr()) }
}

fn show_window() {
    let h = find_window();
    if !h.is_null() {
        unsafe {
            ShowWindow(h, SW_SHOW);
            ShowWindow(h, SW_RESTORE);
            SetForegroundWindow(h);
        }
    }
}

fn message(text: &str, warn: bool) {
    let (t, c) = (wide(text), wide(TITLE));
    unsafe { MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), if warn { MB_ICONWARNING } else { MB_ICONINFORMATION }) };
}

fn main() -> eframe::Result<()> {
    let start_hidden = std::env::args().any(|a| a == "--tray");

    if std::env::args().any(|a| a == "--uninstall") {
        // close running copy first (it holds files)
        let msg = install::uninstall();
        message(&msg, false);
        install::delete_app_folder_after_exit();
        return Ok(());
    }

    // downloaded exe: install as a normal app, then run the installed copy
    #[cfg(not(debug_assertions))]
    if !vr::test_mode() && std::env::var_os("BUBBYSTICK_NO_INSTALL").is_none() && !install::is_installed_copy() {
        match install::install() {
            Ok(install::Outcome::Installed(exe, first)) => {
                if first {
                    message("BubbyStick is installed!

Find it in the Start menu, on your Desktop, and in Settings > Apps (uninstall there anytime).

You can delete the file you downloaded.", false);
                }
                let args: Vec<String> = std::env::args().skip(1).collect();
                if std::process::Command::new(&exe).args(&args).spawn().is_ok() {
                    return Ok(());
                }
            }
            Ok(install::Outcome::Busy) => {
                message("BubbyStick is already running (check the tray near the clock).\n\nQuit it there (right-click > Quit), then open this file again to update.", true);
                show_window();
                return Ok(());
            }
            Err(_) => {} // can't install: just run from here
        }
    }

    // headless commands (scripts / support): exit code 0 = ok
    if let Some(cmd) = std::env::args().nth(1).filter(|a| a.starts_with("--") && a != "--tray") {
        let r = match cmd.as_str() {
            "--uninstall" => Ok(()),
            "--install-vr" => vr::install_driver(),
            "--uninstall-vr" => vr::uninstall_driver(),
            _ => Err(format!("unknown option {cmd}. Options: --tray --install-vr --uninstall-vr --uninstall")),
        };
        if let Err(e) = &r {
            eprintln!("{e}");
        }
        std::process::exit(if r.is_ok() { 0 } else { 1 });
    }

    // one copy only: second launch just shows first window
    let name = wide("Local\\BubbyStickSingleInstance");
    let _mutex = unsafe { windows_sys::Win32::System::Threading::CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if unsafe { windows_sys::Win32::Foundation::GetLastError() } == windows_sys::Win32::Foundation::ERROR_ALREADY_EXISTS {
        show_window();
        return Ok(());
    }

    let icon = egui::IconData { rgba: draw::icon_rgba(64), width: 64, height: 64 };
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_inner_size([1000.0, 720.0])
            .with_min_inner_size([720.0, 520.0])
            .with_icon(Arc::new(icon)),
        ..Default::default()
    };

    let visible = Arc::new(AtomicBool::new(!start_hidden));
    let quit = Arc::new(AtomicBool::new(false));

    eframe::run_native(
        TITLE,
        opts,
        Box::new(move |cc| {
            // tray lives on UI thread (needs its message loop)
            let menu = Menu::new();
            let open_i = MenuItem::new("Open BubbyStick", true, None);
            let quit_i = MenuItem::new("Quit", true, None);
            let _ = menu.append_items(&[&open_i, &PredefinedMenuItem::separator(), &quit_i]);
            let tray_icon = tray_icon::Icon::from_rgba(draw::icon_rgba(32), 32, 32).ok();
            let mut b = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip("BubbyStick - stick drift fixer");
            if let Some(i) = tray_icon {
                b = b.with_icon(i);
            }
            let tray = b.build().ok();

            let (open_id, quit_id) = (open_i.id().clone(), quit_i.id().clone());
            let (ctx, vis, q) = (cc.egui_ctx.clone(), visible.clone(), quit.clone());
            let wake = move |ctx: &egui::Context, vis: &AtomicBool| {
                vis.store(true, Ordering::Relaxed);
                show_window();
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.request_repaint();
            };
            let (ctx2, vis2) = (ctx.clone(), vis.clone());
            MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
                if e.id == open_id {
                    wake(&ctx, &vis);
                } else if e.id == quit_id {
                    q.store(true, Ordering::Relaxed);
                    wake(&ctx, &vis);
                }
            })));
            TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
                if let TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } = e {
                    wake(&ctx2, &vis2);
                }
            }));

            let a = app::App::new(&cc.egui_ctx, start_hidden, visible.clone(), quit.clone());
            Ok(Box::new(WithTray { app: a, _tray: tray }) as Box<dyn eframe::App>)
        }),
    )
}

/// Holds tray icon so it lives as long as the app.
struct WithTray {
    app: app::App,
    _tray: Option<tray_icon::TrayIcon>,
}

impl eframe::App for WithTray {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        eframe::App::ui(&mut self.app, ui, frame);
    }
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        eframe::App::on_exit(&mut self.app, _gl);
    }
}

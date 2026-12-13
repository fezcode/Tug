//! Tug: hold a key and drag anywhere in a window to move or resize it.
#![windows_subsystem = "windows"]

mod autostart;
mod config;
mod geom;
mod hook;
mod log;
mod settings;
mod ui;
mod win;
mod worker;

use std::ptr::null;
use std::sync::mpsc;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const HELP: &str = "Tug - hold a key and drag anywhere in a window to move or resize it.

  tug              start as administrator (one instance; a second start does nothing)
  tug --quit       stop the running instance
  tug --settings   open the settings window of the running instance
  tug --reload     make the running instance re-read its settings
  tug --autostart on|off   start with Windows (needs an administrator prompt)
  tug --diag       print what Tug sees on this machine and exit
  tug --version    print the version
";

/// Named mutex that marks the running instance. Returns None if another instance holds it.
fn acquire_instance(retry_ms: u32) -> Option<HANDLE> {
    let name = win::wide("Local\\fezcode.Tug.instance");
    let mut waited = 0;
    loop {
        unsafe {
            let m = CreateMutexW(null(), 0, name.as_ptr());
            if !m.is_null() && GetLastError() != ERROR_ALREADY_EXISTS {
                return Some(m);
            }
            if !m.is_null() {
                CloseHandle(m);
            }
        }
        if waited >= retry_ms {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        waited += 100;
    }
}

fn post_to_running(msg: u32) -> bool {
    unsafe {
        let h = FindWindowW(win::wide(ui::MAIN_CLASS).as_ptr(), null());
        // let the running instance bring its settings window to the front
        AllowSetForegroundWindow(u32::MAX);
        !h.is_null() && PostMessageW(h, msg, 0, 0) != 0
    }
}

fn diag() {
    println!("Tug {}", env!("CARGO_PKG_VERSION"));
    println!("elevated: {}", win::is_elevated());
    println!("settings: {}", config::path().display());
    match config::load() {
        Ok(c) => println!("settings ok: modifier={:?} snap={:?}", c.general.modifier, c.snap.mode),
        Err(e) => println!("settings ERROR: {e}"),
    }
    println!("hooks install: {}", if hook::probe() { "ok" } else { "FAILED" });
    let running = unsafe { !FindWindowW(win::wide(ui::MAIN_CLASS).as_ptr(), null()).is_null() };
    println!("instance running: {running}");
    for (i, (mon, work)) in win::all_monitors().iter().enumerate() {
        println!("monitor {i}: {mon:?} work {work:?}");
    }
    for h in win::top_level_windows().into_iter().filter(|&h| win::is_normal_window(h)) {
        println!(
            "window {:#x} [{}] {} frame {:?} insets {:?}{}{}",
            h,
            win::class_name(h),
            win::process_name(h),
            win::frame_rect(h).unwrap_or_default(),
            win::insets(h),
            if win::is_zoomed(h) { " maximized" } else { "" },
            if win::is_fullscreen(h) { " fullscreen" } else { "" },
        );
    }
}

fn main() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = args.first().map(String::as_str).unwrap_or("");
    match arg {
        "--version" | "-V" => return println!("{}", env!("CARGO_PKG_VERSION")),
        "--help" | "-h" | "/?" => return print!("{HELP}"),
        "--diag" => return diag(),
        "--shot" => {
            // developer aid: draw a settings page into a .bmp, nothing appears on screen
            if let Ok(c) = config::load() {
                config::set(c);
            }
            let page = args.get(1).and_then(|p| p.parse().ok()).unwrap_or(0);
            let ok = args.get(2).map_or(false, |f| settings::shot(page, f));
            std::process::exit(if ok { 0 } else { 1 });
        }
        "--quit" => {
            if !post_to_running(ui::WM_TUG_QUIT) {
                println!("Tug is not running.");
                std::process::exit(1);
            }
            // return only once it has really gone, so an installer can replace the file
            for _ in 0..100 {
                if unsafe { FindWindowW(win::wide(ui::MAIN_CLASS).as_ptr(), null()).is_null() } {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            std::process::exit(1);
        }
        "--autostart" => {
            // used by the installer and uninstaller, which already run as administrator
            let on = match args.get(1).map(String::as_str) {
                Some("on") => true,
                Some("off") => false,
                _ => {
                    println!("use: tug --autostart on|off");
                    std::process::exit(2);
                }
            };
            if on && !win::is_elevated() {
                println!("Run this as administrator, or tick \"Start Tug with Windows\" in the settings window.");
                std::process::exit(1);
            }
            if let Err(e) = autostart::set(on) {
                println!("{e}");
                std::process::exit(1);
            }
            return;
        }
        "--reload" => {
            if !post_to_running(ui::WM_TUG_RELOAD) {
                println!("Tug is not running.");
                std::process::exit(1);
            }
            return;
        }
        "--settings" => {
            if !post_to_running(ui::WM_TUG_SETTINGS) {
                println!("Tug is not running.");
                std::process::exit(1);
            }
            return;
        }
        "" | "--restart" => {}
        other => {
            print!("unknown option {other}\n\n{HELP}");
            std::process::exit(2);
        }
    }

    // Tug always runs as administrator: otherwise Windows hides all input over elevated
    // windows from it and it would work on some windows and silently not on others.
    if !win::is_elevated() {
        // Starting Tug while it is already running opens its settings window.
        if post_to_running(ui::WM_TUG_SETTINGS) {
            return;
        }
        if !win::relaunch_elevated() {
            log::init();
            log!("not started: administrator rights were declined");
        }
        return;
    }

    // --restart is used when handing over to an elevated copy: give the old one time to leave.
    let Some(_instance) = acquire_instance(if arg == "--restart" { 5000 } else { 0 }) else {
        post_to_running(ui::WM_TUG_SETTINGS);
        return;
    };
    let first_run = !config::path().exists();

    log::init();
    std::panic::set_hook(Box::new(|info| crate::log!("panic: {info}")));
    log!(
        "Tug {} started{}",
        env!("CARGO_PKG_VERSION"),
        if win::is_elevated() { " as administrator" } else { "" }
    );

    let config_ok = ui::reload_config(false);

    let (tx, rx) = mpsc::channel();
    let worker = std::thread::Builder::new().name("worker".into()).spawn(move || worker::run(rx));
    let hook_tx = tx.clone();
    let hooks = std::thread::Builder::new().name("hooks".into()).spawn(move || hook::run(hook_tx));
    if worker.is_err() || hooks.is_err() {
        log!("could not start threads");
        return;
    }

    // The tray icon exists only once ui::run is pumping, so report a bad settings file from a
    // short-lived helper thread after the icon is up.
    if !config_ok {
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(2));
            ui::notify(
                "Tug: settings not applied",
                "settings.toml has a mistake; defaults are in use. See the log from the tray menu.",
            );
        });
    }

    ui::run(first_run);

    hook::request_quit();
    let _ = tx.send(worker::Cmd::Quit);
    if let Ok(h) = hooks {
        let _ = h.join();
    }
    log!("Tug stopped");
}

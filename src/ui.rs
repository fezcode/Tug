//! The UI thread: hidden main window, tray icon, the screen-zone preview, and the watchdog.

use crate::geom::Rect;
use crate::win::wide;
use crate::{autostart, config, hook};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::SystemTime;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::RemoteDesktop::*;
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const MAIN_CLASS: &str = "TugMainWindow";
const OVERLAY_CLASS: &str = "TugOverlay";
const CURSOR_CLASS: &str = "TugCursor";

const WM_TRAY: u32 = WM_APP + 10;
const WM_OVERLAY: u32 = WM_APP + 11;
const WM_CURSOR: u32 = WM_APP + 14;
const WM_LABEL: u32 = WM_APP + 15;
pub const WM_TUG_QUIT: u32 = WM_APP + 12;
pub const WM_TUG_RELOAD: u32 = WM_APP + 13;
/// Open the settings window; wParam is the page.
pub const WM_TUG_SETTINGS: u32 = WM_APP + 16;

const TIMER_WATCH: usize = 1;

const ID_ENABLED: usize = 100;
const ID_AUTOSTART: usize = 101;
const ID_SETTINGS: usize = 103;
const ID_HELP: usize = 104;
const ID_LOG: usize = 105;
const ID_EXIT: usize = 106;

static MAIN: AtomicIsize = AtomicIsize::new(0);
static OVERLAY: AtomicIsize = AtomicIsize::new(0);
static CURSOR_WIN: AtomicIsize = AtomicIsize::new(0);
static LABEL_WIN: AtomicIsize = AtomicIsize::new(0);
/// Visible frame of the window being resized, for the size readout.
static LABEL_RECT: Mutex<Option<Rect>> = Mutex::new(None);
/// Cursor to show during a drag: 0 none, 1 move, 2 left-right, 3 up-down, 4 "\", 5 "/".
static CURSOR_KIND: AtomicU32 = AtomicU32::new(0);
static OVERLAY_RECT: Mutex<Option<Rect>> = Mutex::new(None);
static CONFIG_MTIME: Mutex<Option<SystemTime>> = Mutex::new(None);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static REINSTALLS: AtomicU32 = AtomicU32::new(0);

/// Ask the UI thread to show the preview rectangle (callable from any thread).
pub fn overlay_show(r: Rect) {
    if let Ok(mut g) = OVERLAY_RECT.lock() {
        *g = Some(r);
    }
    post_main(WM_OVERLAY);
}

pub fn overlay_hide() {
    if let Ok(mut g) = OVERLAY_RECT.lock() {
        *g = None;
    }
    post_main(WM_OVERLAY);
}

/// Show a move/resize cursor for the duration of a drag (callable from any thread).
///
/// Another program's window decides its own cursor, so the only way to change it is to put a
/// window of ours under the pointer: an all-but-invisible sheet over the whole desktop. It is
/// only ever up while a mouse button is held for a drag.
pub fn cursor_set(kind: u32) {
    if CURSOR_KIND.swap(kind, Relaxed) != kind {
        post_main(WM_CURSOR);
    }
}

/// Show "width x height" in the middle of the window being resized; None hides it.
pub fn size_label(frame: Option<Rect>) {
    if let Ok(mut g) = LABEL_RECT.lock() {
        if *g == frame {
            return;
        }
        *g = frame;
    }
    post_main(WM_LABEL);
}

fn apply_label() {
    let h = LABEL_WIN.load(Relaxed) as HWND;
    if h.is_null() {
        return;
    }
    let rect = LABEL_RECT.lock().ok().and_then(|g| *g);
    unsafe {
        match rect {
            Some(r) => {
                // sized for the monitor the window is on
                let dpi = crate::win::monitor_dpi(r) as i32;
                let (w, hgt) = (170 * dpi / 96, 44 * dpi / 96);
                SetWindowPos(
                    h,
                    HWND_TOPMOST,
                    r.l + (r.w() - w) / 2,
                    r.t + (r.h() - hgt) / 2,
                    w,
                    hgt,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                InvalidateRect(h, null(), 0);
                UpdateWindow(h);
            }
            None => {
                ShowWindow(h, SW_HIDE);
            }
        }
    }
}

unsafe extern "system" fn label_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(h, &mut ps);
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(h, &mut rc);
            let bg = CreateSolidBrush(0x0030_2A26);
            FillRect(dc, &rc, bg);
            DeleteObject(bg);
            if let Some(r) = LABEL_RECT.lock().ok().and_then(|g| *g) {
                let font = CreateFontW(
                    -(rc.bottom * 46 / 100),
                    0,
                    0,
                    0,
                    600,
                    0,
                    0,
                    0,
                    1,
                    0,
                    0,
                    5,
                    0,
                    wide("Segoe UI").as_ptr(),
                );
                let old = SelectObject(dc, font);
                SetBkMode(dc, 1);
                SetTextColor(dc, 0x00FF_FFFF);
                let mut text: Vec<u16> = format!("{} \u{d7} {}", r.w(), r.h()).encode_utf16().collect();
                DrawTextW(dc, text.as_mut_ptr(), text.len() as i32, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                SelectObject(dc, old);
                DeleteObject(font);
            }
            EndPaint(h, &ps);
            0
        }
        WM_ERASEBKGND => 1,
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

fn drag_cursor() -> HCURSOR {
    let id = match CURSOR_KIND.load(Relaxed) {
        2 => IDC_SIZEWE,
        3 => IDC_SIZENS,
        4 => IDC_SIZENWSE,
        5 => IDC_SIZENESW,
        _ => IDC_SIZEALL,
    };
    unsafe { LoadCursorW(null_mut(), id) }
}

fn apply_cursor() {
    let h = CURSOR_WIN.load(Relaxed) as HWND;
    if h.is_null() {
        return;
    }
    unsafe {
        if CURSOR_KIND.load(Relaxed) == 0 {
            ShowWindow(h, SW_HIDE);
        } else {
            SetWindowPos(
                h,
                HWND_TOPMOST,
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            SetCursor(drag_cursor());
        }
    }
}

unsafe extern "system" fn cursor_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SETCURSOR => {
            SetCursor(drag_cursor());
            1
        }
        // During a drag the hooks swallow every button press. One arriving here means no drag
        // is in progress and this sheet has no business being up: get out of the way at once.
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN => {
            CURSOR_KIND.store(0, Relaxed);
            ShowWindow(h, SW_HIDE);
            crate::log!("cursor sheet was up outside a drag; hidden");
            0
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

fn post_main(msg: u32) {
    let h = MAIN.load(Relaxed);
    if h != 0 {
        unsafe {
            PostMessageW(h as HWND, msg, 0, 0);
        }
    }
}

fn accent() -> COLORREF {
    unsafe {
        let (mut argb, mut opaque) = (0u32, 0i32);
        if DwmGetColorizationColor(&mut argb, &mut opaque) == 0 {
            let (r, g, b) = ((argb >> 16) & 0xFF, (argb >> 8) & 0xFF, argb & 0xFF);
            return r | (g << 8) | (b << 16);
        }
        0x00F6_823B // #3B82F6 as BGR
    }
}

fn apply_overlay() {
    let h = OVERLAY.load(Relaxed) as HWND;
    if h.is_null() {
        return;
    }
    let rect = OVERLAY_RECT.lock().ok().and_then(|g| *g);
    unsafe {
        match rect {
            Some(r) => {
                let pad = 6;
                SetWindowPos(
                    h,
                    HWND_TOPMOST,
                    r.l + pad,
                    r.t + pad,
                    (r.w() - 2 * pad).max(1),
                    (r.h() - 2 * pad).max(1),
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                InvalidateRect(h, null(), 1);
            }
            None => {
                ShowWindow(h, SW_HIDE);
            }
        }
    }
}

unsafe extern "system" fn overlay_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(h, &mut ps);
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(h, &mut rc);
            let fill = CreateSolidBrush(accent());
            FillRect(dc, &rc, fill);
            DeleteObject(fill);
            let edge = CreateSolidBrush(0x00FF_FFFF);
            for _ in 0..2 {
                FrameRect(dc, &rc, edge);
                rc.left += 1;
                rc.top += 1;
                rc.right -= 1;
                rc.bottom -= 1;
            }
            DeleteObject(edge);
            EndPaint(h, &ps);
            0
        }
        WM_ERASEBKGND => 1,
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

fn load_icon(id: usize) -> HICON {
    unsafe {
        LoadImageW(
            GetModuleHandleW(null()),
            id as *const u16,
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_SHARED,
        ) as HICON
    }
}

fn copy_to(dst: &mut [u16], s: &str) {
    let w: Vec<u16> = s.encode_utf16().collect();
    let n = w.len().min(dst.len() - 1);
    dst[..n].copy_from_slice(&w[..n]);
    dst[n] = 0;
}

fn tray_data(h: HWND) -> NOTIFYICONDATAW {
    let mut d: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    d.hWnd = h;
    d.uID = 1;
    d
}

fn tray_update(h: HWND, add: bool) {
    let on = hook::ENABLED.load(Relaxed);
    let mut d = tray_data(h);
    d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    d.uCallbackMessage = WM_TRAY;
    d.hIcon = load_icon(if on { 1 } else { 2 });
    copy_to(&mut d.szTip, &format!("Tug - {}", if on { "on" } else { "off" }));
    unsafe {
        if add {
            Shell_NotifyIconW(NIM_ADD, &d);
        } else if Shell_NotifyIconW(NIM_MODIFY, &d) == 0 {
            Shell_NotifyIconW(NIM_ADD, &d);
        }
    }
}

pub fn notify(title: &str, text: &str) {
    balloon(title, text, NIIF_WARNING);
}

/// A plain announcement, without the warning sign.
pub fn announce(title: &str, text: &str) {
    balloon(title, text, NIIF_INFO);
}

fn balloon(title: &str, text: &str, flags: u32) {
    let h = MAIN.load(Relaxed) as HWND;
    if h.is_null() {
        return;
    }
    let mut d = tray_data(h);
    d.uFlags = NIF_INFO;
    copy_to(&mut d.szInfoTitle, title);
    copy_to(&mut d.szInfo, text);
    d.dwInfoFlags = flags;
    unsafe {
        Shell_NotifyIconW(NIM_MODIFY, &d);
    }
}

fn config_mtime() -> Option<SystemTime> {
    std::fs::metadata(config::path()).and_then(|m| m.modified()).ok()
}

/// Load the settings file. On a mistake the previous settings stay in force.
pub fn reload_config(announce_errors: bool) -> bool {
    let result = config::load();
    if let Ok(mut g) = CONFIG_MTIME.lock() {
        *g = config_mtime();
    }
    match result {
        Ok(c) => {
            config::set(c);
            crate::log!("settings loaded");
            true
        }
        Err(e) => {
            crate::log!("settings rejected: {e}");
            if announce_errors {
                let short: String = e.chars().take(220).collect();
                notify("Tug: settings not applied", &short);
            }
            false
        }
    }
}

fn watchdog() {
    // Belt and braces: the cursor sheet must never outlive its drag.
    if CURSOR_KIND.load(Relaxed) == 0 {
        apply_cursor();
    }
    // Settings changed on disk?
    let changed = CONFIG_MTIME.lock().map(|g| *g != config_mtime()).unwrap_or(false);
    if changed {
        reload_config(true);
    }
    // Is the system seeing input that our hooks are not? Then Windows dropped them (or they
    // are blocked by an elevated window, in which case reinstalling is harmless).
    unsafe {
        let mut lii = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        if GetLastInputInfo(&mut lii) == 0 {
            return;
        }
        let seen = hook::LAST_TICK.load(Relaxed);
        let behind = lii.dwTime.wrapping_sub(seen) as i32;
        if behind > 1500 || !hook::INSTALLED.load(Relaxed) {
            hook::LAST_TICK.store(GetTickCount(), Relaxed);
            hook::request_reinstall();
            let n = REINSTALLS.fetch_add(1, Relaxed) + 1;
            if n <= 5 || n % 200 == 0 {
                crate::log!("hooks reinstalled (#{n}): input was {behind} ms ahead of the hooks");
            }
        }
    }
}

pub fn open_in_notepad(path: &std::path::Path) {
    unsafe {
        ShellExecuteW(
            null_mut(),
            wide("open").as_ptr(),
            wide("notepad.exe").as_ptr(),
            wide(&format!("\"{}\"", path.display())).as_ptr(),
            null(),
            SW_SHOWNORMAL,
        );
    }
}

fn show_menu(h: HWND) {
    unsafe {
        let menu = CreatePopupMenu();
        let item = |id: usize, text: &str, flags: u32| {
            AppendMenuW(menu, MF_STRING | flags, id, wide(text).as_ptr());
        };
        let check = |on: bool| if on { MF_CHECKED } else { 0 };
        item(0, concat!("Tug ", env!("CARGO_PKG_VERSION")), MF_GRAYED);
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        item(ID_ENABLED, "Enabled", check(hook::ENABLED.load(Relaxed)));
        item(ID_AUTOSTART, "Start with Windows", check(autostart::is_enabled()));
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        item(ID_SETTINGS, "Settings...", 0);
        item(ID_HELP, "How it works", 0);
        item(ID_LOG, "Open log", 0);
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        item(ID_EXIT, "Exit", 0);

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(h);
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, 0, h, null());
        PostMessageW(h, WM_NULL, 0, 0);
        DestroyMenu(menu);

        match cmd as usize {
            ID_ENABLED => toggle_enabled(h),
            ID_AUTOSTART => {
                let want = !autostart::is_enabled();
                if let Err(e) = autostart::set(want) {
                    crate::log!("autostart: {e}");
                    notify("Tug: start with Windows", &e);
                }
            }
            ID_SETTINGS => crate::settings::show(0),
            ID_HELP => crate::settings::show(crate::settings::PAGE_HELP),
            ID_LOG => open_in_notepad(&crate::log::path()),
            ID_EXIT => {
                DestroyWindow(h);
            }
            _ => {}
        }
    }
}

fn toggle_enabled(h: HWND) {
    let on = !hook::ENABLED.load(Relaxed);
    hook::ENABLED.store(on, Relaxed);
    tray_update(h, false);
    crate::log!("{}", if on { "enabled" } else { "disabled" });
}

unsafe extern "system" fn main_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => {
            match lp as u32 {
                WM_LBUTTONUP => toggle_enabled(h),
                WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(h),
                _ => {}
            }
            0
        }
        WM_OVERLAY => {
            apply_overlay();
            0
        }
        WM_CURSOR => {
            apply_cursor();
            0
        }
        WM_LABEL => {
            apply_label();
            0
        }
        WM_TIMER if wp == TIMER_WATCH => {
            watchdog();
            0
        }
        WM_TUG_QUIT => {
            DestroyWindow(h);
            0
        }
        WM_TUG_SETTINGS => {
            crate::settings::show(wp);
            0
        }
        WM_TUG_RELOAD => {
            reload_config(true);
            0
        }
        // Resume from sleep and unlocking the session are the classic moments hooks get lost.
        WM_POWERBROADCAST => {
            if wp == 0x12 || wp == 0x07 {
                hook::request_reinstall();
                crate::log!("resumed from sleep: hooks reinstalled");
            }
            1
        }
        WM_WTSSESSION_CHANGE => {
            if wp == 0x8 || wp == 0x5 || wp == 0x1 || wp == 0x3 {
                hook::request_reinstall();
                crate::log!("session unlocked or reconnected: hooks reinstalled");
            }
            0
        }
        WM_DESTROY => {
            KillTimer(h, TIMER_WATCH);
            WTSUnRegisterSessionNotification(h);
            Shell_NotifyIconW(NIM_DELETE, &tray_data(h));
            MAIN.store(0, Relaxed);
            PostQuitMessage(0);
            0
        }
        // Explorer restarted: the tray icon is gone and has to be added again.
        m if m != 0 && m == TASKBAR_CREATED.load(Relaxed) => {
            tray_update(h, true);
            0
        }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

/// Create the windows and run the message loop until Exit.
pub fn run(first_run: bool) {
    unsafe {
        let inst = GetModuleHandleW(null());
        let main_class = wide(MAIN_CLASS);
        let overlay_class = wide(OVERLAY_CLASS);

        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(main_proc);
        wc.hInstance = inst;
        wc.lpszClassName = main_class.as_ptr();
        RegisterClassW(&wc);

        let mut oc: WNDCLASSW = std::mem::zeroed();
        oc.lpfnWndProc = Some(overlay_proc);
        oc.hInstance = inst;
        oc.lpszClassName = overlay_class.as_ptr();
        RegisterClassW(&oc);

        let cursor_class = wide(CURSOR_CLASS);
        let mut cc: WNDCLASSW = std::mem::zeroed();
        cc.lpfnWndProc = Some(cursor_proc);
        cc.hInstance = inst;
        cc.lpszClassName = cursor_class.as_ptr();
        RegisterClassW(&cc);
        let sheet = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            cursor_class.as_ptr(),
            null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            inst,
            null(),
        );
        if !sheet.is_null() {
            // alpha 1: invisible to the eye, but still the window "under" the pointer
            SetLayeredWindowAttributes(sheet, 0, 1, LWA_ALPHA);
            CURSOR_WIN.store(sheet as isize, Relaxed);
        }

        let label_class = wide("TugLabel");
        let mut lc: WNDCLASSW = std::mem::zeroed();
        lc.lpfnWndProc = Some(label_proc);
        lc.hInstance = inst;
        lc.lpszClassName = label_class.as_ptr();
        RegisterClassW(&lc);
        let label = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            label_class.as_ptr(),
            null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            inst,
            null(),
        );
        if !label.is_null() {
            SetLayeredWindowAttributes(label, 0, 230, LWA_ALPHA);
            let round = 2i32; // DWMWCP_ROUND
            DwmSetWindowAttribute(label, 33, &round as *const _ as *const _, 4);
            LABEL_WIN.store(label as isize, Relaxed);
        }

        TASKBAR_CREATED.store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()), Relaxed);

        // A real (never shown) top-level window, so it receives broadcasts.
        let main = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            main_class.as_ptr(),
            wide("Tug").as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            inst,
            null(),
        );
        if main.is_null() {
            crate::log!("could not create the main window");
            return;
        }
        MAIN.store(main as isize, Relaxed);

        let overlay = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            overlay_class.as_ptr(),
            null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            inst,
            null(),
        );
        if !overlay.is_null() {
            SetLayeredWindowAttributes(overlay, 0, 88, LWA_ALPHA);
            let round = 2i32; // DWMWCP_ROUND
            DwmSetWindowAttribute(overlay, 33, &round as *const _ as *const _, 4);
            OVERLAY.store(overlay as isize, Relaxed);
        }

        // Let an ordinary command prompt reach the elevated instance with --quit / --reload.
        ChangeWindowMessageFilterEx(main, WM_TUG_QUIT, MSGFLT_ALLOW, null_mut());
        ChangeWindowMessageFilterEx(main, WM_TUG_RELOAD, MSGFLT_ALLOW, null_mut());
        ChangeWindowMessageFilterEx(main, WM_TUG_SETTINGS, MSGFLT_ALLOW, null_mut());

        tray_update(main, true);
        WTSRegisterSessionNotification(main, NOTIFY_FOR_THIS_SESSION);
        SetTimer(main, TIMER_WATCH, 2000, None);

        // Say that Tug is up: the tray icon may be tucked away in the overflow area.
        let key = config::get()
            .general
            .modifier
            .split('+')
            .map(|p| {
                let p = p.trim();
                let mut c = p.chars();
                c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join("+");
        announce(
            "Tug is running",
            &format!("Hold {key} and drag a window to move it. Settings are in the tray icon."),
        );

        if first_run {
            // nothing on screen says Tug is running: introduce it once
            crate::settings::show(crate::settings::PAGE_HELP);
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            // keyboard navigation (Tab, Enter, Escape) inside the settings window
            let settings = crate::settings::hwnd();
            if !settings.is_null() && IsDialogMessageW(settings, &msg) != 0 {
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

//! Thin Win32 helpers. Everything here is safe to call from any thread.

use crate::geom::Rect;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::System::LibraryLoader::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Window handle as a plain integer so it can cross threads.
pub type H = isize;

pub fn hwnd(h: H) -> HWND {
    h as HWND
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_rect(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right, r.bottom)
}

pub fn to_rect(r: Rect) -> RECT {
    RECT { left: r.l, top: r.t, right: r.r, bottom: r.b }
}

pub fn is_window(h: H) -> bool {
    unsafe { IsWindow(hwnd(h)) != 0 }
}

pub fn window_rect(h: H) -> Option<Rect> {
    unsafe {
        let mut r: RECT = std::mem::zeroed();
        (GetWindowRect(hwnd(h), &mut r) != 0).then(|| from_rect(r))
    }
}

/// The rectangle the user actually sees: Windows 10/11 windows carry invisible resize borders
/// that `GetWindowRect` includes.
pub fn frame_rect(h: H) -> Option<Rect> {
    unsafe {
        let mut r: RECT = std::mem::zeroed();
        let hr = DwmGetWindowAttribute(
            hwnd(h),
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            &mut r as *mut _ as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        );
        if hr == 0 && r.right > r.left && r.bottom > r.top {
            Some(from_rect(r))
        } else {
            window_rect(h)
        }
    }
}

/// Invisible border widths `[left, top, right, bottom]` (window rect minus visible frame).
pub fn insets(h: H) -> [i32; 4] {
    match (window_rect(h), frame_rect(h)) {
        (Some(w), Some(f)) => {
            let i = [f.l - w.l, f.t - w.t, w.r - f.r, w.b - f.b];
            // anything outside a sane range means the two rects are not comparable right now
            if i.iter().all(|v| (0..=64).contains(v)) {
                i
            } else {
                [0; 4]
            }
        }
        _ => [0; 4],
    }
}

pub fn class_name(h: H) -> String {
    unsafe {
        let mut buf = [0u16; 256];
        let n = GetClassNameW(hwnd(h), buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }
}

pub fn title(h: H) -> String {
    unsafe {
        let mut buf = [0u16; 512];
        let n = InternalGetWindowText(hwnd(h), buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }
}

pub fn pid(h: H) -> u32 {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd(h), &mut pid);
        pid
    }
}

/// Lowercase executable file name of the window's process, or "" when it cannot be read.
pub fn process_name(h: H) -> String {
    unsafe {
        let p = pid(h);
        if p == 0 {
            return String::new();
        }
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, p);
        if proc.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(proc, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(proc);
        if ok == 0 {
            return String::new();
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        full.rsplit(['\\', '/']).next().unwrap_or("").to_lowercase()
    }
}

pub fn style(h: H) -> u32 {
    unsafe { GetWindowLongPtrW(hwnd(h), GWL_STYLE) as u32 }
}

pub fn ex_style(h: H) -> u32 {
    unsafe { GetWindowLongPtrW(hwnd(h), GWL_EXSTYLE) as u32 }
}

pub fn is_zoomed(h: H) -> bool {
    unsafe { IsZoomed(hwnd(h)) != 0 }
}

pub fn is_hung(h: H) -> bool {
    unsafe { IsHungAppWindow(hwnd(h)) != 0 }
}

pub fn is_cloaked(h: H) -> bool {
    unsafe {
        let mut v = 0u32;
        let hr = DwmGetWindowAttribute(hwnd(h), DWMWA_CLOAKED as u32, &mut v as *mut _ as *mut c_void, 4);
        hr == 0 && v != 0
    }
}

/// True when Windows itself snapped the window (Win+Arrow, drag to edge). Not on older builds.
pub fn is_arranged(h: H) -> bool {
    type F = unsafe extern "system" fn(HWND) -> BOOL;
    unsafe {
        let user32 = GetModuleHandleW(wide("user32.dll").as_ptr());
        if user32.is_null() {
            return false;
        }
        match GetProcAddress(user32, b"IsWindowArranged\0".as_ptr()) {
            Some(f) => std::mem::transmute::<_, F>(f)(hwnd(h)) != 0,
            None => false,
        }
    }
}

/// `(monitor, work area)` for a monitor handle.
fn monitor_info(m: HMONITOR) -> Option<(Rect, Rect)> {
    unsafe {
        if m.is_null() {
            return None;
        }
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        (GetMonitorInfoW(m, &mut mi) != 0).then(|| (from_rect(mi.rcMonitor), from_rect(mi.rcWork)))
    }
}

pub fn monitor_at(x: i32, y: i32) -> Option<(Rect, Rect)> {
    unsafe { monitor_info(MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST)) }
}

pub fn monitor_of_rect(r: Rect) -> Option<(Rect, Rect)> {
    unsafe { monitor_info(MonitorFromRect(&to_rect(r), MONITOR_DEFAULTTONEAREST)) }
}

pub fn monitor_of(h: H) -> Option<(Rect, Rect)> {
    unsafe { monitor_info(MonitorFromWindow(hwnd(h), MONITOR_DEFAULTTONEAREST)) }
}

fn on_any_monitor(x: i32, y: i32) -> bool {
    unsafe { !MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL).is_null() }
}

/// For `[left, top, right, bottom]`: is there no monitor beyond that edge at the cursor?
pub fn open_edges(mon: Rect, x: i32, y: i32) -> [bool; 4] {
    [
        !on_any_monitor(mon.l - 1, y),
        !on_any_monitor(x, mon.t - 1),
        !on_any_monitor(mon.r, y),
        !on_any_monitor(x, mon.b),
    ]
}

pub fn all_monitors() -> Vec<(Rect, Rect)> {
    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
        let v = &mut *(lp as *mut Vec<(Rect, Rect)>);
        if let Some(i) = monitor_info(m) {
            v.push(i);
        }
        1
    }
    let mut v: Vec<(Rect, Rect)> = Vec::new();
    unsafe {
        EnumDisplayMonitors(null_mut(), null(), Some(cb), &mut v as *mut _ as LPARAM);
    }
    v
}

/// A window that covers its whole monitor and has no caption: a game, a video, a kiosk.
pub fn is_fullscreen(h: H) -> bool {
    let (Some(r), Some((mon, _))) = (window_rect(h), monitor_of(h)) else {
        return false;
    };
    let covers = r.l <= mon.l && r.t <= mon.t && r.r >= mon.r && r.b >= mon.b;
    covers && (style(h) & WS_CAPTION) != WS_CAPTION
}

/// An ordinary application window: visible, on this desktop, not a tool palette.
pub fn is_normal_window(h: H) -> bool {
    unsafe {
        if IsWindowVisible(hwnd(h)) == 0 || IsIconic(hwnd(h)) != 0 || is_cloaked(h) {
            return false;
        }
    }
    let ex = ex_style(h);
    if ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0 {
        return false;
    }
    !crate::config::get().class_blocked(&class_name(h))
}

/// Top-level windows in z-order, topmost first.
pub fn top_level_windows() -> Vec<H> {
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
        (&mut *(lp as *mut Vec<H>)).push(h as H);
        1
    }
    let mut v: Vec<H> = Vec::new();
    unsafe {
        EnumWindows(Some(cb), &mut v as *mut _ as LPARAM);
    }
    v
}

/// Visible frames of the other windows a dragged window can stick to.
pub fn snap_windows(exclude: H) -> Vec<Rect> {
    let me = unsafe { GetCurrentProcessId() };
    top_level_windows()
        .into_iter()
        .filter(|&h| h != exclude && is_normal_window(h) && !is_zoomed(h) && pid(h) != me)
        .filter_map(frame_rect)
        .filter(|r| r.w() > 0 && r.h() > 0)
        .collect()
}

pub const MOVE_FLAGS: u32 = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER;

pub fn set_pos(h: H, r: Rect, flags: u32) -> bool {
    unsafe { SetWindowPos(hwnd(h), null_mut(), r.l, r.t, r.w(), r.h(), flags) != 0 }
}

pub fn is_elevated() -> bool {
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut e = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            &mut e as *mut _ as *mut c_void,
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        );
        CloseHandle(token);
        ok != 0 && e.TokenIsElevated != 0
    }
}

pub fn exe_path() -> String {
    std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default()
}

/// Start another copy of Tug as administrator (shows the UAC prompt). False if it was declined.
pub fn relaunch_elevated() -> bool {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    unsafe {
        let r = ShellExecuteW(
            null_mut(),
            wide("runas").as_ptr(),
            wide(&exe_path()).as_ptr(),
            wide("--restart").as_ptr(),
            null(),
            SW_SHOWNORMAL,
        );
        r as usize > 32
    }
}

/// DPI of the monitor a rectangle is on (96 = 100%).
pub fn monitor_dpi(r: Rect) -> u32 {
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    unsafe {
        let m = MonitorFromRect(&to_rect(r), MONITOR_DEFAULTTONEAREST);
        let (mut x, mut y) = (96u32, 96u32);
        if GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut x, &mut y) == 0 && x > 0 {
            x
        } else {
            96
        }
    }
}

//! Low-level keyboard and mouse hooks.
//!
//! Windows silently removes a low-level hook whose callback is slow, and never tells the
//! application. So this thread does nothing but decide "swallow or pass" and hand the real work
//! to the worker thread: it never moves a window, never sends a message to another process and
//! never waits on anything. The UI thread watches `LAST_TICK` and asks for a reinstall if the
//! system is seeing input that the hooks are not.

use crate::config::{self, Action, Config, ScrollAction};
use crate::win::{self, H};
use crate::worker::{self, Cmd, DragKind};
use std::cell::RefCell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::Sender;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Tag on the input Tug itself injects, so the hooks let it through untouched.
pub const MAGIC: usize = 0x5455_4721;
pub const WM_REINSTALL: u32 = WM_APP + 1;

pub static THREAD_ID: AtomicU32 = AtomicU32::new(0);
/// Tick of the last event either hook saw.
pub static LAST_TICK: AtomicU32 = AtomicU32::new(0);
pub static ENABLED: AtomicBool = AtomicBool::new(true);
pub static INSTALLED: AtomicBool = AtomicBool::new(false);
/// Slowest callback so far, in milliseconds (diagnostics).
pub static WORST_MS: AtomicU32 = AtomicU32::new(0);

struct State {
    tx: Sender<Cmd>,
    kb: HHOOK,
    ms: HHOOK,
    /// Buttons whose press we swallowed: the release must be swallowed too, or the application
    /// under the cursor sees a release with no press.
    swallowed: [bool; 5],
    drag: Option<usize>,
    /// Tick at which the menu-suppressing key was last sent for the current modifier hold.
    masked_at: Option<u32>,
    esc_swallowed: bool,
    last_click: Option<(usize, u32, (i32, i32), H)>,
}

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn key_down(vk: u16) -> bool {
    unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

/// Asked of the system each time rather than tracked from key events, so a missed key-up (lock
/// screen, UAC prompt, remote session) can never leave the modifier "stuck".
fn mods_down(cfg: &Config) -> bool {
    !cfg.mods.is_empty() && cfg.mods.iter().all(|g| g.iter().any(|&vk| key_down(vk)))
}

/// The window a modified click should act on, or None to let the click through.
fn pick_target(pt: (i32, i32), cfg: &Config) -> Option<H> {
    unsafe {
        let under = WindowFromPoint(POINT { x: pt.0, y: pt.1 });
        if under.is_null() {
            return None;
        }
        let root = GetAncestor(under, GA_ROOT);
        if root.is_null() || IsWindowVisible(root) == 0 {
            return None;
        }
        let h = root as H;
        if cfg.class_blocked(&win::class_name(h)) {
            return None;
        }
        if cfg.blacklist.fullscreen && win::is_fullscreen(h) {
            return None;
        }
        if !cfg.blacklist.processes.is_empty()
            && config::process_listed(&cfg.blacklist.processes, &win::process_name(h))
        {
            return None;
        }
        if cfg.title_blocked(&win::title(h)) {
            return None;
        }
        if !cfg.blacklist.pause_processes.is_empty() {
            let fg = GetForegroundWindow() as H;
            if fg != 0 && config::process_listed(&cfg.blacklist.pause_processes, &win::process_name(fg)) {
                return None;
            }
        }
        Some(h)
    }
}

impl State {
    fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }

    /// True when the worker should inject the menu-suppressing key for this action.
    fn take_mask(&mut self, now: u32) -> bool {
        let due = self.masked_at.map_or(true, |t| now.wrapping_sub(t) > 2000);
        if due {
            self.masked_at = Some(now);
        }
        due
    }

    fn reset(&mut self) {
        if self.drag.take().is_some() {
            self.send(Cmd::End);
        }
        self.swallowed = [false; 5];
        self.masked_at = None;
        self.esc_swallowed = false;
        self.last_click = None;
    }

    fn on_mouse(&mut self, msg: u32, ms: &MSLLHOOKSTRUCT) -> bool {
        let pt = (ms.pt.x, ms.pt.y);
        let xbutton = || if (ms.mouseData >> 16) as u16 == 1 { 3 } else { 4 };
        match msg {
            WM_MOUSEMOVE => {
                if self.drag.is_some() {
                    worker::post_motion(pt, &self.tx);
                }
                false
            }
            WM_LBUTTONDOWN => self.down(0, pt, ms.time),
            WM_RBUTTONDOWN => self.down(1, pt, ms.time),
            WM_MBUTTONDOWN => self.down(2, pt, ms.time),
            WM_XBUTTONDOWN => self.down(xbutton(), pt, ms.time),
            WM_LBUTTONUP => self.up(0),
            WM_RBUTTONUP => self.up(1),
            WM_MBUTTONUP => self.up(2),
            WM_XBUTTONUP => self.up(xbutton()),
            WM_MOUSEWHEEL => self.wheel(pt, (ms.mouseData >> 16) as i16 as i32, ms.time),
            _ => false,
        }
    }

    fn down(&mut self, b: usize, pt: (i32, i32), time: u32) -> bool {
        if let Some(active) = self.drag {
            if active == b {
                // A second press of the dragging button means its release never reached us.
                // Finish the stale drag instead of dragging forever.
                self.drag = None;
                self.send(Cmd::End);
            }
            self.swallowed[b] = true;
            return true;
        }
        if !ENABLED.load(Relaxed) {
            return false;
        }
        let cfg = config::get();
        if !mods_down(&cfg) {
            return false;
        }
        let action = cfg.action(b);
        if action == Action::Nothing {
            return false;
        }
        let Some(hwnd) = pick_target(pt, &cfg) else {
            return false;
        };
        self.swallowed[b] = true;
        let mask = self.take_mask(time);
        match action {
            Action::Move | Action::Resize => {
                if action == Action::Move {
                    if let Some((lb, lt, lp, lh)) = self.last_click.take() {
                        let (cx, cy) = unsafe {
                            (GetSystemMetrics(SM_CXDOUBLECLK), GetSystemMetrics(SM_CYDOUBLECLK))
                        };
                        if lb == b
                            && lh == hwnd
                            && time.wrapping_sub(lt) <= unsafe { GetDoubleClickTime() }
                            && (pt.0 - lp.0).abs() <= cx
                            && (pt.1 - lp.1).abs() <= cy
                        {
                            self.send(Cmd::Click { action: Action::Maximize, hwnd, mask });
                            return true;
                        }
                    }
                    self.last_click = Some((b, time, pt, hwnd));
                }
                self.drag = Some(b);
                let kind = if action == Action::Move { DragKind::Move } else { DragKind::Resize };
                self.send(Cmd::Start { kind, hwnd, pt, mask });
            }
            other => self.send(Cmd::Click { action: other, hwnd, mask }),
        }
        true
    }

    fn up(&mut self, b: usize) -> bool {
        if !self.swallowed[b] {
            return false;
        }
        self.swallowed[b] = false;
        if self.drag == Some(b) {
            self.drag = None;
            self.send(Cmd::End);
        }
        true
    }

    fn wheel(&mut self, pt: (i32, i32), delta: i32, time: u32) -> bool {
        if self.drag.is_some() || !ENABLED.load(Relaxed) {
            return false;
        }
        let cfg = config::get();
        if cfg.mouse.scroll == ScrollAction::Nothing || !mods_down(&cfg) {
            return false;
        }
        let Some(hwnd) = pick_target(pt, &cfg) else {
            return false;
        };
        let mask = self.take_mask(time);
        self.send(Cmd::Scroll { action: cfg.mouse.scroll, hwnd, pt, delta, mask });
        true
    }

    fn on_key(&mut self, kb: &KBDLLHOOKSTRUCT, down: bool) -> bool {
        let vk = kb.vkCode;
        if !down && config::get().is_mod_vk(vk) {
            let acted = self.masked_at.take().is_some();
            if acted && matches!(vk, 0xA4 | 0xA5 | 0x5B | 0x5C) {
                // Alt (or Win) released after clicks that we swallowed: to the application it
                // looks like the key was tapped on its own, which opens its menu bar (or Start).
                // Replace the release with "dummy key, then the release", in that exact order,
                // so the tap is no longer a lone tap whichever window has the keyboard by now.
                release_masked(kb);
                return true;
            }
        }
        if vk == VK_ESCAPE as u32 {
            if down && self.drag.is_some() {
                // The button is still held: its release stays swallowed, the drag is undone.
                self.drag = None;
                self.send(Cmd::Cancel);
                self.esc_swallowed = true;
                return true;
            }
            if self.esc_swallowed {
                if !down {
                    self.esc_swallowed = false;
                }
                return true;
            }
        }
        false
    }
}

fn release_masked(kb: &KBDLLHOOKSTRUCT) {
    let key = |vk: u16, scan: u16, flags: u32| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: MAGIC },
        },
    };
    let ext = if kb.flags & LLKHF_EXTENDED != 0 { KEYEVENTF_EXTENDEDKEY } else { 0 };
    let inputs = [
        key(0xE8, 0, 0),
        key(0xE8, 0, KEYEVENTF_KEYUP),
        key(kb.vkCode as u16, kb.scanCode as u16, KEYEVENTF_KEYUP | ext),
    ];
    unsafe {
        SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32);
    }
}

fn with_state(f: impl FnOnce(&mut State) -> bool) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        ST.with(|s| match s.try_borrow_mut() {
            Ok(mut g) => g.as_mut().map_or(false, f),
            Err(_) => false,
        })
    }))
    .unwrap_or(false)
}

fn note_duration(t0: u32) {
    let ms = unsafe { GetTickCount() }.wrapping_sub(t0);
    if ms > WORST_MS.load(Relaxed) {
        WORST_MS.store(ms, Relaxed);
        if ms >= 50 {
            crate::log!("hook callback took {ms} ms");
        }
    }
}

unsafe extern "system" fn mouse_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let ms = &*(lp as *const MSLLHOOKSTRUCT);
        if ms.dwExtraInfo != MAGIC {
            let t0 = GetTickCount();
            LAST_TICK.store(t0, Relaxed);
            let swallow = with_state(|st| st.on_mouse(wp as u32, ms));
            if wp as u32 != WM_MOUSEMOVE {
                note_duration(t0);
            }
            if swallow {
                return 1;
            }
        }
    }
    CallNextHookEx(null_mut(), code, wp, lp)
}

unsafe extern "system" fn key_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let kb = &*(lp as *const KBDLLHOOKSTRUCT);
        if kb.dwExtraInfo != MAGIC {
            let t0 = GetTickCount();
            LAST_TICK.store(t0, Relaxed);
            let down = matches!(wp as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            let swallow = with_state(|st| st.on_key(kb, down));
            note_duration(t0);
            if swallow {
                return 1;
            }
        }
    }
    CallNextHookEx(null_mut(), code, wp, lp)
}

fn install(st: &mut State) -> bool {
    unsafe {
        let module = GetModuleHandleW(std::ptr::null());
        st.kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_proc), module, 0);
        st.ms = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), module, 0);
        let ok = !st.kb.is_null() && !st.ms.is_null();
        if !ok {
            crate::log!("installing hooks failed (error {})", GetLastError());
        }
        INSTALLED.store(ok, Relaxed);
        LAST_TICK.store(GetTickCount(), Relaxed);
        ok
    }
}

fn uninstall(st: &mut State) {
    unsafe {
        if !st.kb.is_null() {
            UnhookWindowsHookEx(st.kb);
        }
        if !st.ms.is_null() {
            UnhookWindowsHookEx(st.ms);
        }
    }
    st.kb = null_mut();
    st.ms = null_mut();
    INSTALLED.store(false, Relaxed);
}

/// Install the hooks and pump messages until WM_QUIT. Runs on its own thread.
pub fn run(tx: Sender<Cmd>) {
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        // create the message queue before anyone posts to this thread
        let mut msg: MSG = std::mem::zeroed();
        PeekMessageW(&mut msg, null_mut(), WM_USER, WM_USER, PM_NOREMOVE);
        THREAD_ID.store(GetCurrentThreadId(), Relaxed);

        let mut st = State {
            tx,
            kb: null_mut(),
            ms: null_mut(),
            swallowed: [false; 5],
            drag: None,
            masked_at: None,
            esc_swallowed: false,
            last_click: None,
        };
        install(&mut st);
        ST.with(|s| *s.borrow_mut() = Some(st));

        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if msg.hwnd.is_null() && msg.message == WM_REINSTALL {
                ST.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        uninstall(st);
                        st.reset();
                        install(st);
                    }
                });
            } else {
                DispatchMessageW(&msg);
            }
        }
        ST.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                uninstall(st);
            }
        });
    }
}

pub fn request_reinstall() {
    unsafe {
        let id = THREAD_ID.load(Relaxed);
        if id != 0 {
            PostThreadMessageW(id, WM_REINSTALL, 0, 0);
        }
    }
}

pub fn request_quit() {
    unsafe {
        let id = THREAD_ID.load(Relaxed);
        if id != 0 {
            PostThreadMessageW(id, WM_QUIT, 0, 0);
        }
    }
}

/// Install and remove the hooks once, for `--diag`.
pub fn probe() -> bool {
    unsafe {
        let module = GetModuleHandleW(std::ptr::null());
        let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_proc), module, 0);
        let ms = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), module, 0);
        let ok = !kb.is_null() && !ms.is_null();
        if !kb.is_null() {
            UnhookWindowsHookEx(kb);
        }
        if !ms.is_null() {
            UnhookWindowsHookEx(ms);
        }
        ok
    }
}

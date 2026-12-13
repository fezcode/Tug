//! Everything that touches other applications' windows happens here, off the hook thread.

use crate::config::{self, Action, Config, ScrollAction, SnapMode};
use crate::geom::{self, Limits, Rect, Targets, Zone};
use crate::hook::MAGIC;
use crate::ui;
use crate::win::{self, hwnd, H, MOVE_FLAGS};
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragKind {
    Move,
    Resize,
}

#[derive(Debug)]
pub enum Cmd {
    Start { kind: DragKind, hwnd: H, pt: (i32, i32), mask: bool },
    Motion,
    End,
    Cancel,
    Click { action: Action, hwnd: H, mask: bool },
    Scroll { action: ScrollAction, hwnd: H, pt: (i32, i32), delta: i32, mask: bool },
    Quit,
}

/// Latest cursor position during a drag. The hook overwrites it on every mouse move and queues
/// at most one `Motion`, so a slow window never builds a backlog of stale positions.
static LATEST: AtomicU64 = AtomicU64::new(0);
static MOTION_PENDING: AtomicBool = AtomicBool::new(false);

fn pack(pt: (i32, i32)) -> u64 {
    ((pt.0 as u32 as u64) << 32) | pt.1 as u32 as u64
}

fn latest() -> (i32, i32) {
    let v = LATEST.load(Relaxed);
    ((v >> 32) as u32 as i32, v as u32 as i32)
}

pub fn post_motion(pt: (i32, i32), tx: &Sender<Cmd>) {
    LATEST.store(pack(pt), Relaxed);
    if !MOTION_PENDING.swap(true, Relaxed) {
        let _ = tx.send(Cmd::Motion);
    }
}

/// Size a window had before Tug snapped it to a screen zone.
#[derive(Clone, Copy)]
struct Saved {
    snapped: Rect,
    w: i32,
    h: i32,
}

struct Drag {
    kind: DragKind,
    hwnd: H,
    start: (i32, i32),
    begun: bool,
    /// State to return to on Escape.
    initial: Rect,
    initial_zoomed: bool,
    initial_saved: Option<Saved>,
    /// Window rect the cursor delta is applied to.
    orig: Rect,
    insets: [i32; 4],
    targets: Targets,
    zone: Option<(Zone, Rect)>,
    hx: i32,
    hy: i32,
    center: bool,
    limits: Limits,
}

#[derive(Default)]
struct Worker {
    drag: Option<Drag>,
    saved: HashMap<H, Saved>,
    borderless: HashMap<H, u32>,
    faded: HashMap<H, ()>,
}

fn key_input(vk: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: MAGIC,
            },
        },
    }
}

fn tap(vk: u16) {
    let inputs = [key_input(vk, false), key_input(vk, true)];
    unsafe {
        SendInput(2, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32);
    }
}

/// Alt (or Win) pressed and released with nothing in between opens the window menu (or Start).
/// The click was swallowed, so the system saw nothing in between: tap a key that does nothing.
fn mask_modifier(cfg: &Config, mask: bool) {
    if mask && cfg.needs_mask() {
        tap(0xE8); // unassigned virtual key
    }
}

fn shift_down() -> bool {
    unsafe { (GetAsyncKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0 }
}

fn snapping(cfg: &Config) -> bool {
    (cfg.snap.mode != SnapMode::Off) != shift_down()
}

fn collect_targets(cfg: &Config, exclude: H) -> Targets {
    // With Shift flipping an "off" setting on, behave like the default mode.
    let mode = if cfg.snap.mode == SnapMode::Off { SnapMode::Windows } else { cfg.snap.mode };
    let mut t = Targets { inner: win::all_monitors().into_iter().map(|(_, work)| work).collect(), outer: vec![] };
    if mode != SnapMode::Screen {
        t.outer = win::snap_windows(exclude);
        if mode == SnapMode::All {
            t.inner.extend(t.outer.iter().copied());
        }
    }
    t
}

fn normal_size(h: H) -> Option<(i32, i32)> {
    unsafe {
        let mut wp: WINDOWPLACEMENT = std::mem::zeroed();
        wp.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
        if GetWindowPlacement(hwnd(h), &mut wp) == 0 {
            return None;
        }
        let r = wp.rcNormalPosition;
        let (w, hgt) = (r.right - r.left, r.bottom - r.top);
        (w > 0 && hgt > 0).then_some((w, hgt))
    }
}

/// Take a maximized window back to normal at an exact rectangle, without the flash of it first
/// appearing at its old place.
fn unmaximize_to(h: H, r: Rect) {
    unsafe {
        let mut wp: WINDOWPLACEMENT = std::mem::zeroed();
        wp.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
        if GetWindowPlacement(hwnd(h), &mut wp) == 0 {
            return;
        }
        // rcNormalPosition is in workspace coordinates: shifted by a top or left taskbar
        let mut ws = r;
        if win::ex_style(h) & WS_EX_TOOLWINDOW == 0 {
            if let Some((mon, work)) = win::monitor_of_rect(r) {
                ws = r.offset(mon.l - work.l, mon.t - work.t);
            }
        }
        wp.showCmd = SW_SHOWNORMAL as u32;
        wp.rcNormalPosition = win::to_rect(ws);
        SetWindowPlacement(hwnd(h), &wp);
        win::set_pos(h, r, MOVE_FLAGS);
    }
}

fn query_limits(h: H) -> Limits {
    unsafe {
        let sys = Limits {
            min_w: GetSystemMetrics(SM_CXMINTRACK),
            min_h: GetSystemMetrics(SM_CYMINTRACK),
            max_w: GetSystemMetrics(SM_CXMAXTRACK),
            max_h: GetSystemMetrics(SM_CYMAXTRACK),
        };
        let mut mmi: MINMAXINFO = std::mem::zeroed();
        mmi.ptMinTrackSize = POINT { x: sys.min_w, y: sys.min_h };
        mmi.ptMaxTrackSize = POINT { x: sys.max_w, y: sys.max_h };
        let mut res = 0usize;
        let ok = SendMessageTimeoutW(
            hwnd(h),
            WM_GETMINMAXINFO,
            0,
            &mut mmi as *mut _ as LPARAM,
            SMTO_ABORTIFHUNG,
            80,
            &mut res,
        );
        let l = Limits {
            min_w: mmi.ptMinTrackSize.x,
            min_h: mmi.ptMinTrackSize.y,
            max_w: mmi.ptMaxTrackSize.x,
            max_h: mmi.ptMaxTrackSize.y,
        };
        let sane = ok != 0 && l.min_w >= 0 && l.min_h >= 0 && l.max_w >= l.min_w.max(1) && l.max_h >= l.min_h.max(1);
        if sane {
            Limits { min_w: l.min_w.max(32), min_h: l.min_h.max(32), ..l }
        } else {
            sys
        }
    }
}

fn activate(h: H) {
    unsafe {
        if !win::is_hung(h) {
            SetForegroundWindow(hwnd(h));
        }
    }
}

impl Worker {
    fn saved_for(&mut self, h: H) -> Option<Saved> {
        let s = *self.saved.get(&h)?;
        if win::window_rect(h) == Some(s.snapped) {
            Some(s)
        } else {
            // moved or resized by someone else since: the remembered size no longer applies
            self.saved.remove(&h);
            None
        }
    }

    fn start(&mut self, kind: DragKind, h: H, pt: (i32, i32), mask: bool) {
        let cfg = config::get();
        mask_modifier(&cfg, mask);
        self.finish_drag(false);
        let Some(initial) = win::window_rect(h) else {
            return;
        };
        if kind == DragKind::Resize
            && !cfg.resize.all_windows
            && win::style(h) & WS_THICKFRAME == 0
        {
            return;
        }
        if cfg.general.raise_on_drag {
            activate(h);
        }
        LATEST.store(pack(pt), Relaxed);
        self.drag = Some(Drag {
            kind,
            hwnd: h,
            start: pt,
            begun: false,
            initial,
            initial_zoomed: win::is_zoomed(h),
            initial_saved: self.saved_for(h),
            orig: initial,
            insets: win::insets(h),
            targets: Targets::default(),
            zone: None,
            hx: 0,
            hy: 0,
            center: false,
            limits: Limits { min_w: 32, min_h: 32, max_w: i32::MAX, max_h: i32::MAX },
        });
    }

    /// First real movement of a drag: free the window from maximized/snapped state and work
    /// out what it can stick to. Returns false if the drag cannot proceed.
    fn begin(&mut self, cfg: &Config) -> bool {
        let Some(d) = self.drag.as_mut() else {
            return false;
        };
        let h = d.hwnd;
        // Never make a blocking call into an application that is not responding. A plain move
        // needs none, so a frozen window can still be dragged out of the way.
        let hung = win::is_hung(h);
        if hung && (d.kind == DragKind::Resize || d.initial_zoomed) {
            return false;
        }
        match d.kind {
            DragKind::Move => {
                if d.initial_zoomed {
                    let (w, hgt) = normal_size(h).unwrap_or((d.initial.w() * 2 / 3, d.initial.h() * 2 / 3));
                    let r = geom::restore_under_cursor(d.start, d.initial, w, hgt);
                    unmaximize_to(h, r);
                } else {
                    let size = match d.initial_saved {
                        Some(s) => Some((s.w, s.h)),
                        None if win::is_arranged(h) => normal_size(h),
                        None => None,
                    };
                    if let (Some((w, hgt)), false) = (size, hung) {
                        let r = geom::restore_under_cursor(d.start, d.initial, w, hgt);
                        win::set_pos(h, r, MOVE_FLAGS);
                    }
                }
                self.saved.remove(&h);
            }
            DragKind::Resize => {
                if d.initial_zoomed {
                    if let Some((_, work)) = win::monitor_of(h) {
                        unmaximize_to(h, work);
                        let i = win::insets(h);
                        win::set_pos(h, work.outset(i), MOVE_FLAGS);
                    }
                }
                self.saved.remove(&h);
                d.limits = query_limits(h);
            }
        }
        let Some(now) = win::window_rect(h) else {
            return false;
        };
        d.orig = now;
        d.insets = win::insets(h);
        if d.kind == DragKind::Resize {
            let frame = d.orig.inset(d.insets);
            let (gx, gy) = geom::grid_pos(frame, d.start.0, d.start.1);
            if (gx, gy) == (0, 0) {
                let (qx, qy) = geom::quadrant(frame, d.start.0, d.start.1);
                d.hx = qx;
                d.hy = qy;
                d.center = cfg.resize.center;
            } else {
                d.hx = gx;
                d.hy = gy;
            }
        }
        d.targets = collect_targets(cfg, h);
        d.begun = true;
        true
    }

    fn motion(&mut self) {
        MOTION_PENDING.store(false, Relaxed);
        let cur = latest();
        let cfg = config::get();
        let Some(d) = self.drag.as_ref() else {
            return;
        };
        if !win::is_window(d.hwnd) {
            self.finish_drag(false);
            return;
        }
        if !d.begun {
            let th = cfg.general.drag_threshold;
            if (cur.0 - d.start.0).abs() < th && (cur.1 - d.start.1).abs() < th {
                return;
            }
            if !self.begin(&cfg) {
                self.finish_drag(false);
                return;
            }
            if let Some(d) = self.drag.as_ref() {
                ui::cursor_set(match (d.kind, d.center, d.hx, d.hy) {
                    (DragKind::Move, ..) | (_, true, ..) => 1,
                    (_, _, _, 0) => 2,
                    (_, _, 0, _) => 3,
                    (_, _, x, y) if x == y => 4,
                    _ => 5,
                });
            }
        }
        let Some(d) = self.drag.as_mut() else {
            return;
        };
        let (dx, dy) = (cur.0 - d.start.0, cur.1 - d.start.1);
        let snap = snapping(&cfg);
        let th = cfg.snap.threshold;
        // Move the window directly and wait for it: the call returns once the application has
        // taken the new position, so Tug can never get ahead of it, and every position that
        // arrived meanwhile collapses into the single newest one. Only a frozen application
        // gets its moves posted instead, so that it cannot freeze Tug.
        let pace = if win::is_hung(d.hwnd) { SWP_ASYNCWINDOWPOS } else { 0 };
        match d.kind {
            DragKind::Move => {
                let mut frame = d.orig.offset(dx, dy).inset(d.insets);
                if snap {
                    frame = geom::snap_move(frame, &d.targets, th);
                }
                let r = frame.outset(d.insets);
                let zone = if cfg.snap.aero {
                    win::monitor_at(cur.0, cur.1).and_then(|(mon, work)| {
                        let open = win::open_edges(mon, cur.0, cur.1);
                        geom::aero_zone(cur.0, cur.1, mon, cfg.snap.aero_threshold, open)
                            .map(|z| (z, geom::zone_rect(z, work)))
                    })
                } else {
                    None
                };
                if zone != d.zone {
                    d.zone = zone;
                    match zone {
                        Some((_, zr)) => ui::overlay_show(zr),
                        None => ui::overlay_hide(),
                    }
                }
                win::set_pos(d.hwnd, r, MOVE_FLAGS | SWP_NOSIZE | pace);
            }
            DragKind::Resize => {
                let mut frame = geom::resize(d.orig.inset(d.insets), d.hx, d.hy, d.center, dx, dy);
                if snap && !d.center {
                    frame = geom::snap_resize(frame, d.hx, d.hy, &d.targets, th);
                }
                let r = geom::clamp_size(frame.outset(d.insets), d.hx, d.hy, d.center, &d.limits);
                win::set_pos(d.hwnd, r, MOVE_FLAGS | pace);
                if cfg.resize.show_size {
                    // what the window actually became, which may differ from what was asked
                    ui::size_label(win::frame_rect(d.hwnd).or(Some(r.inset(d.insets))));
                }
            }
        }
    }

    /// End the drag. With `apply_zone`, a window released in a screen-edge zone fills it.
    fn finish_drag(&mut self, apply_zone: bool) {
        let Some(d) = self.drag.take() else {
            return;
        };
        ui::cursor_set(0);
        ui::size_label(None);
        if d.zone.is_some() {
            ui::overlay_hide();
        }
        let (Some((zone, zr)), true, true) = (d.zone, apply_zone, win::is_window(d.hwnd)) else {
            return;
        };
        let h = d.hwnd;
        if zone == Zone::Max {
            unsafe {
                ShowWindowAsync(hwnd(h), SW_MAXIMIZE);
            }
            return;
        }
        let target = zr.outset(win::insets(h));
        win::set_pos(h, target, MOVE_FLAGS | if win::is_hung(h) { SWP_ASYNCWINDOWPOS } else { 0 });
        if let Some(actual) = win::window_rect(h) {
            self.saved.retain(|&k, _| win::is_window(k));
            self.saved.insert(h, Saved { snapped: actual, w: d.orig.w(), h: d.orig.h() });
        }
    }

    fn cancel(&mut self) {
        let Some(d) = self.drag.take() else {
            return;
        };
        ui::cursor_set(0);
        ui::size_label(None);
        if d.zone.is_some() {
            ui::overlay_hide();
        }
        if !d.begun || !win::is_window(d.hwnd) {
            return;
        }
        win::set_pos(d.hwnd, d.initial, MOVE_FLAGS | SWP_ASYNCWINDOWPOS);
        if d.initial_zoomed {
            unsafe {
                ShowWindowAsync(hwnd(d.hwnd), SW_MAXIMIZE);
            }
        } else if let Some(s) = d.initial_saved {
            self.saved.insert(d.hwnd, s);
        }
    }

    fn click(&mut self, action: Action, h: H, mask: bool) {
        let cfg = config::get();
        mask_modifier(&cfg, mask);
        if !win::is_window(h) {
            return;
        }
        unsafe {
            let hw = hwnd(h);
            const NOMOVE: u32 = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
            match action {
                Action::Close => {
                    PostMessageW(hw, WM_SYSCOMMAND, SC_CLOSE as usize, 0);
                }
                Action::Minimize => {
                    PostMessageW(hw, WM_SYSCOMMAND, SC_MINIMIZE as usize, 0);
                }
                Action::Maximize => {
                    ShowWindowAsync(hw, if win::is_zoomed(h) { SW_RESTORE } else { SW_MAXIMIZE });
                }
                Action::Lower => self.lower(h),
                Action::AlwaysOnTop => {
                    let top = win::ex_style(h) & WS_EX_TOPMOST != 0;
                    SetWindowPos(hw, if top { HWND_NOTOPMOST } else { HWND_TOPMOST }, 0, 0, 0, 0, NOMOVE);
                }
                Action::Borderless => {
                    self.borderless.retain(|&k, _| win::is_window(k));
                    let frame_bits = WS_CAPTION | WS_THICKFRAME;
                    let new = match self.borderless.remove(&h) {
                        Some(old) => old,
                        None => {
                            let cur = win::style(h);
                            self.borderless.insert(h, cur);
                            cur & !frame_bits
                        }
                    };
                    SetWindowLongPtrW(hw, GWL_STYLE, new as isize);
                    SetWindowPos(hw, null_mut(), 0, 0, 0, 0, NOMOVE | SWP_NOZORDER | SWP_FRAMECHANGED);
                }
                Action::Center => {
                    if win::is_zoomed(h) {
                        return;
                    }
                    if let (Some(f), Some((_, work))) = (win::frame_rect(h), win::monitor_of(h)) {
                        let l = work.l + (work.w() - f.w()) / 2;
                        let t = work.t + (work.h() - f.h()) / 2;
                        let r = Rect::new(l, t, l + f.w(), t + f.h()).outset(win::insets(h));
                        win::set_pos(h, r, MOVE_FLAGS | SWP_NOSIZE | SWP_ASYNCWINDOWPOS);
                    }
                }
                Action::Kill => {
                    let pid = win::pid(h);
                    let name = win::process_name(h);
                    if pid != 0 && pid != GetCurrentProcessId() && name != "explorer.exe" {
                        let p = OpenProcess(PROCESS_TERMINATE, 0, pid);
                        if !p.is_null() {
                            TerminateProcess(p, 1);
                            CloseHandle(p);
                            crate::log!("killed {name} (pid {pid})");
                        }
                    }
                }
                Action::Move | Action::Resize | Action::Nothing => {}
            }
        }
    }

    fn lower(&mut self, h: H) {
        unsafe {
            let was_active = GetForegroundWindow() as H == h;
            SetWindowPos(
                hwnd(h),
                HWND_BOTTOM,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
            );
            if was_active {
                // a window at the bottom that still has the keyboard is confusing
                if let Some(next) =
                    win::top_level_windows().into_iter().find(|&w| w != h && win::is_normal_window(w))
                {
                    activate(next);
                }
            }
        }
    }

    fn scroll(&mut self, action: ScrollAction, h: H, pt: (i32, i32), delta: i32, mask: bool) {
        let cfg = config::get();
        mask_modifier(&cfg, mask);
        if !win::is_window(h) || delta == 0 {
            return;
        }
        let up = delta > 0;
        unsafe {
            match action {
                ScrollAction::Nothing => {}
                ScrollAction::Volume => tap(if up { VK_VOLUME_UP } else { VK_VOLUME_DOWN }),
                ScrollAction::Lower => {
                    if up {
                        SetWindowPos(
                            hwnd(h),
                            HWND_TOP,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_ASYNCWINDOWPOS,
                        );
                        activate(h);
                    } else {
                        self.lower(h);
                    }
                }
                ScrollAction::HScroll => {
                    let target = WindowFromPoint(POINT { x: pt.0, y: pt.1 });
                    if !target.is_null() {
                        let wp = ((-delta) as i16 as u16 as usize) << 16;
                        let lp = ((pt.1 as u16 as u32) << 16 | pt.0 as u16 as u32) as i32 as isize;
                        PostMessageW(target, WM_MOUSEHWHEEL, wp, lp);
                    }
                }
                ScrollAction::Transparency => {
                    self.faded.retain(|&k, _| win::is_window(k));
                    let ex = win::ex_style(h);
                    let mut alpha = 255u8;
                    if ex & WS_EX_LAYERED != 0 {
                        let (mut key, mut a, mut flags) = (0u32, 0u8, 0u32);
                        if GetLayeredWindowAttributes(hwnd(h), &mut key, &mut a, &mut flags) != 0
                            && flags & LWA_ALPHA != 0
                        {
                            alpha = a;
                        } else if !self.faded.contains_key(&h) {
                            return; // the application draws its own layered window: leave it
                        }
                    }
                    let new = (alpha as i32 + if up { 24 } else { -24 }).clamp(48, 255) as u8;
                    if new == 255 && self.faded.remove(&h).is_some() {
                        SetWindowLongPtrW(hwnd(h), GWL_EXSTYLE, (ex & !WS_EX_LAYERED) as isize);
                        return;
                    }
                    if ex & WS_EX_LAYERED == 0 {
                        SetWindowLongPtrW(hwnd(h), GWL_EXSTYLE, (ex | WS_EX_LAYERED) as isize);
                        self.faded.insert(h, ());
                    }
                    SetLayeredWindowAttributes(hwnd(h), 0, new, LWA_ALPHA);
                }
                ScrollAction::Zoom => {
                    if win::is_zoomed(h) || win::is_hung(h) {
                        return;
                    }
                    let (Some(w), ins) = (win::window_rect(h), win::insets(h)) else {
                        return;
                    };
                    let f = w.inset(ins);
                    let (gx, gy) = ((f.w() / 20).max(8), (f.h() / 20).max(8));
                    let s = if up { 1 } else { -1 };
                    let grown = Rect::new(f.l - gx * s, f.t - gy * s, f.r + gx * s, f.b + gy * s);
                    let r = geom::clamp_size(grown.outset(ins), 1, 1, true, &query_limits(h));
                    self.saved.remove(&h);
                    win::set_pos(h, r, MOVE_FLAGS | SWP_ASYNCWINDOWPOS);
                }
            }
        }
    }

    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Start { kind, hwnd, pt, mask } => self.start(kind, hwnd, pt, mask),
            Cmd::Motion => self.motion(),
            Cmd::End => {
                // apply any movement that arrived after the last processed Motion
                if self.drag.is_some() && MOTION_PENDING.load(Relaxed) {
                    self.motion();
                }
                self.finish_drag(true);
            }
            Cmd::Cancel => self.cancel(),
            Cmd::Click { action, hwnd, mask } => self.click(action, hwnd, mask),
            Cmd::Scroll { action, hwnd, pt, delta, mask } => self.scroll(action, hwnd, pt, delta, mask),
            Cmd::Quit => {}
        }
    }
}

pub fn run(rx: Receiver<Cmd>) {
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    }
    let mut w = Worker::default();
    while let Ok(cmd) = rx.recv() {
        if matches!(cmd, Cmd::Quit) {
            break;
        }
        if catch_unwind(AssertUnwindSafe(|| w.handle(cmd))).is_err() {
            // One bad window must not take the whole tool down: drop the drag and carry on.
            crate::log!("worker recovered from a failure");
            w.drag = None;
            MOTION_PENDING.store(false, Relaxed);
            ui::overlay_hide();
            ui::cursor_set(0);
        ui::size_label(None);
        }
    }
}

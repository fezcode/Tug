//! The settings window: a sidebar of pages, the last of which explains how Tug works.
//! Lives on the UI thread. Saving writes settings.toml and applies it at once.

use crate::config::{self, Action, Config, ScrollAction, SnapMode};
use crate::win::wide;
use crate::{autostart, ui};
use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{InitCommonControlsEx, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: &str = "TugSettings";
pub const PAGE_HELP: usize = 4;

// control styles and messages (stable Win32 values)
const BS_AUTOCHECKBOX: u32 = 0x3;
const BS_DEFPUSHBUTTON: u32 = 0x1;
const ES_MULTILINE: u32 = 0x4;
const ES_AUTOVSCROLL: u32 = 0x40;
const ES_AUTOHSCROLL: u32 = 0x80;
const ES_READONLY: u32 = 0x800;
const ES_WANTRETURN: u32 = 0x1000;
const ES_NUMBER: u32 = 0x2000;
const CBS_DROPDOWNLIST: u32 = 0x3;
const CBS_HASSTRINGS: u32 = 0x200;
const LBS_NOTIFY: u32 = 0x1;
const LBS_NOINTEGRALHEIGHT: u32 = 0x100;
const SS_ETCHEDHORZ: u32 = 0x10;
const SS_NOPREFIX: u32 = 0x80;
const CB_ADDSTRING_: u32 = 0x143;
const CB_GETCURSEL_: u32 = 0x147;
const CB_SETCURSEL_: u32 = 0x14E;
const LB_ADDSTRING_: u32 = 0x180;
const LB_SETCURSEL_: u32 = 0x186;
const LB_GETCURSEL_: u32 = 0x188;
const LB_SETITEMHEIGHT_: u32 = 0x1A0;
const BM_GETCHECK_: u32 = 0xF0;
const BM_SETCHECK_: u32 = 0xF1;
const LBN_SELCHANGE_: u32 = 1;

const ID_NAV: i32 = 1000;
const ID_MODIFIER: i32 = 1101;
const ID_RAISE: i32 = 1102;
const ID_DRAG_TH: i32 = 1103;
const ID_AUTOSTART: i32 = 1104;
const ID_BUTTON0: i32 = 1201; // ..1205 for the five buttons
const ID_SCROLL: i32 = 1206;
const ID_SNAP_MODE: i32 = 1301;
const ID_SNAP_TH: i32 = 1302;
const ID_AERO: i32 = 1303;
const ID_AERO_TH: i32 = 1304;
const ID_CENTER: i32 = 1305;
const ID_ALL_WINDOWS: i32 = 1306;
const ID_SHOW_SIZE: i32 = 1307;
const ID_PROCESSES: i32 = 1401;
const ID_CLASSES: i32 = 1402;
const ID_TITLES: i32 = 1403;
const ID_PAUSE: i32 = 1404;
const ID_FULLSCREEN: i32 = 1405;
const ID_APPLY: i32 = 1601;
const ID_OPEN_FILE: i32 = 1602;
/// Statics with this id are drawn in grey (hints and notes).
const ID_HINT: i32 = 1900;

const PAGES: [&str; 5] = ["General", "Mouse", "Snapping", "Exceptions", "How it works"];

const MODIFIERS: &[(&str, &str)] = &[
    ("Alt", "alt"),
    ("Left Alt", "lalt"),
    ("Right Alt", "ralt"),
    ("Ctrl", "ctrl"),
    ("Win", "win"),
    ("Ctrl + Alt", "ctrl+alt"),
    ("Shift + Alt", "shift+alt"),
    ("Ctrl + Shift", "ctrl+shift"),
    ("Ctrl + Win", "ctrl+win"),
];

const ACTIONS: &[(&str, Action)] = &[
    ("Move the window", Action::Move),
    ("Resize the window", Action::Resize),
    ("Maximize / restore", Action::Maximize),
    ("Minimize", Action::Minimize),
    ("Close", Action::Close),
    ("Send to back", Action::Lower),
    ("Always on top (toggle)", Action::AlwaysOnTop),
    ("Borderless (toggle)", Action::Borderless),
    ("Center on its screen", Action::Center),
    ("Kill the program", Action::Kill),
    ("Nothing", Action::Nothing),
];

const SCROLLS: &[(&str, ScrollAction)] = &[
    ("Nothing", ScrollAction::Nothing),
    ("Change the volume", ScrollAction::Volume),
    ("Change window transparency", ScrollAction::Transparency),
    ("Bring to front / send to back", ScrollAction::Lower),
    ("Grow / shrink the window", ScrollAction::Zoom),
    ("Scroll sideways", ScrollAction::HScroll),
];

const SNAPS: &[(&str, SnapMode)] = &[
    ("Off", SnapMode::Off),
    ("Screen edges", SnapMode::Screen),
    ("Screen edges and other windows", SnapMode::Windows),
    ("Also the inside of other windows", SnapMode::All),
];

const HELP: &str = "THE BASICS\r\n\
Hold Alt, then press a mouse button anywhere inside a window. You never have to aim for the title bar or the thin border.\r\n\
\r\n\
\u{2022}  Alt + left-drag moves the window.\r\n\
\u{2022}  Alt + right-drag resizes it. Tug picks the edge or corner nearest to where you grabbed; grabbing the middle resizes around the centre. The size in pixels is shown while you drag.\r\n\
\u{2022}  Alt + middle-click maximizes or restores.\r\n\
\u{2022}  Alt + double-click (left) also maximizes or restores.\r\n\
\u{2022}  Escape during a drag puts the window back exactly where it was.\r\n\
\r\n\
The key and what every button does can be changed on the General and Mouse pages.\r\n\
\r\n\
MAGNETIC EDGES\r\n\
While you move or resize, the window's edges stick to the screen edges and to other windows when they come close. Hold Shift during a drag to switch this off (or on, if you turned it off) for that one drag. The Snapping page sets how close is close.\r\n\
\r\n\
FILLING PART OF THE SCREEN\r\n\
Drag a window until the pointer touches a screen edge and a coloured preview appears. Let go and the window fills it:\r\n\
\r\n\
\u{2022}  left or right edge: that half of the screen\r\n\
\u{2022}  a corner: that quarter\r\n\
\u{2022}  top edge: maximized\r\n\
\r\n\
The edge between two monitors does not count, so you can drag across freely. Dragging a maximized or filled window away gives it back its earlier size, under the pointer.\r\n\
\r\n\
OTHER ACTIONS\r\n\
Any button can instead close, minimize, send to back, keep on top, remove the border, center, or kill the program. The wheel can change the volume, the window's transparency, its size, bring it to the front or send it back, or scroll sideways.\r\n\
\r\n\
EXCEPTIONS\r\n\
Some programs use Alt + click themselves (drawing and 3D programs, for example). List them on the Exceptions page and Tug passes the click straight through. Fullscreen games and videos are left alone by default. The desktop and the taskbar are never touched.\r\n\
\r\n\
THE TRAY ICON\r\n\
Left-click the icon to switch Tug off and on (it turns grey when off). Right-click for this window, the log and Exit.\r\n\
\r\n\
ADMINISTRATOR\r\n\
Tug runs as administrator. Windows hides the mouse and keyboard from ordinary programs whenever an administrator window (Task Manager, an installer) is under the pointer, so without this Tug would work on some windows and not on others. When you start it by hand Windows asks for permission; with \"Start Tug with Windows\" ticked there is no question at logon.\r\n\
\r\n\
WHY IT KEEPS WORKING\r\n\
Tools like this usually die because Windows quietly disconnects them when they answer too slowly. Tug answers instantly and does the window work elsewhere, checks every two seconds that it is still connected, and reconnects by itself after sleep, unlocking or an Explorer restart. A program that has frozen cannot freeze Tug.\r\n\
\r\n\
IF SOMETHING IS WRONG\r\n\
Open the log from the tray menu: it records every reconnect and anything unexpected. \"Open settings file\" below shows the same settings as text, with a comment on each one.\r\n";

static WINDOW: AtomicIsize = AtomicIsize::new(0);

struct Ui {
    pages: Vec<Vec<isize>>,
    font: HFONT,
    bold: HFONT,
    title: HFONT,
}

thread_local! {
    static STATE: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

pub fn hwnd() -> HWND {
    WINDOW.load(Relaxed) as HWND
}

struct Builder {
    parent: HWND,
    inst: HINSTANCE,
    dpi: i32,
    font: HFONT,
    bold: HFONT,
    title: HFONT,
    page: Option<usize>,
    pages: Vec<Vec<isize>>,
}

impl Builder {
    fn s(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }

    #[allow(clippy::too_many_arguments)]
    fn ctl(&mut self, class: &str, text: &str, style: u32, ex: u32, x: i32, y: i32, w: i32, h: i32, id: i32) -> HWND {
        unsafe {
            let c = CreateWindowExW(
                ex,
                wide(class).as_ptr(),
                wide(text).as_ptr(),
                WS_CHILD | style | if self.page.is_none() { WS_VISIBLE } else { 0 },
                self.s(x),
                self.s(y),
                self.s(w),
                self.s(h),
                self.parent,
                id as usize as HMENU,
                self.inst,
                null(),
            );
            SendMessageW(c, WM_SETFONT, self.font as usize, 1);
            if let Some(p) = self.page {
                self.pages[p].push(c as isize);
            }
            c
        }
    }

    fn header(&mut self, title: &str, hint: &str) {
        let t = self.ctl("STATIC", title, SS_NOPREFIX, 0, X0, 8, CW, 38, -1);
        unsafe {
            SendMessageW(t, WM_SETFONT, self.title as usize, 1);
        }
        self.ctl("STATIC", hint, SS_NOPREFIX, 0, X0, 48, CW, 20, ID_HINT);
    }

    fn label(&mut self, x: i32, y: i32, w: i32, text: &str) {
        self.ctl("STATIC", text, SS_NOPREFIX, 0, x, y + 4, w, 20, -1);
    }

    fn note(&mut self, y: i32, h: i32, text: &str) {
        self.ctl("STATIC", text, SS_NOPREFIX, 0, X0, y, CW, h, ID_HINT);
    }

    fn check(&mut self, y: i32, text: &str, id: i32) {
        self.ctl("BUTTON", text, BS_AUTOCHECKBOX | WS_TABSTOP, 0, X0, y, CW, 22, id);
    }

    fn combo(&mut self, x: i32, y: i32, w: i32, id: i32, items: &[&str]) {
        let c = self.ctl("COMBOBOX", "", CBS_DROPDOWNLIST | CBS_HASSTRINGS | WS_VSCROLL | WS_TABSTOP, 0, x, y, w, 320, id);
        for it in items {
            unsafe {
                SendMessageW(c, CB_ADDSTRING_, 0, wide(it).as_ptr() as LPARAM);
            }
        }
    }

    fn number(&mut self, x: i32, y: i32, id: i32) {
        self.ctl("EDIT", "", ES_NUMBER | ES_AUTOHSCROLL | WS_TABSTOP, WS_EX_CLIENTEDGE, x, y, 56, 24, id);
        self.label(x + 64, y, 60, "pixels");
    }

    fn lines(&mut self, x: i32, y: i32, w: i32, h: i32, id: i32, title: &str) {
        let t = self.ctl("STATIC", title, SS_NOPREFIX, 0, x, y, w, 18, -1);
        unsafe {
            SendMessageW(t, WM_SETFONT, self.bold as usize, 1);
        }
        self.ctl(
            "EDIT",
            "",
            ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN | WS_VSCROLL | WS_TABSTOP,
            WS_EX_CLIENTEDGE,
            x,
            y + 22,
            w,
            h,
            id,
        );
    }
}

// layout, in 96-dpi units
const W: i32 = 660;
const H: i32 = 520;
const X0: i32 = 176; // left edge of the page area
const CW: i32 = 464; // width of the page area
const LABEL_W: i32 = 170;
const FIELD_X: i32 = X0 + 180;

fn build(b: &mut Builder) {
    // sidebar
    let nav = b.ctl("LISTBOX", "", LBS_NOTIFY | LBS_NOINTEGRALHEIGHT | WS_TABSTOP, 0, 12, 14, 146, H - 80, ID_NAV);
    unsafe {
        SendMessageW(nav, LB_SETITEMHEIGHT_, 0, b.s(32) as LPARAM);
        for p in PAGES {
            SendMessageW(nav, LB_ADDSTRING_, 0, wide(&format!("  {p}")).as_ptr() as LPARAM);
        }
    }
    // bottom bar
    b.ctl("STATIC", "", SS_ETCHEDHORZ, 0, 0, H - 56, W, 2, -1);
    b.ctl("BUTTON", "Open settings file", WS_TABSTOP, 0, 12, H - 42, 146, 28, ID_OPEN_FILE);
    b.ctl("BUTTON", "OK", BS_DEFPUSHBUTTON | WS_TABSTOP, 0, W - 290, H - 42, 86, 28, IDOK);
    b.ctl("BUTTON", "Cancel", WS_TABSTOP, 0, W - 198, H - 42, 86, 28, IDCANCEL);
    b.ctl("BUTTON", "Apply", WS_TABSTOP, 0, W - 106, H - 42, 86, 28, ID_APPLY);

    // General
    b.page = Some(0);
    b.header("General", "The key you hold, and how a drag starts.");
    b.label(X0, 82, LABEL_W, "Hold this key");
    let names: Vec<&str> = MODIFIERS.iter().map(|m| m.0).collect();
    b.combo(FIELD_X, 82, 200, ID_MODIFIER, &names);
    b.label(X0, 118, LABEL_W, "Start dragging after");
    b.number(FIELD_X, 118, ID_DRAG_TH);
    b.check(162, "Bring the window to the front when a drag starts", ID_RAISE);
    b.check(192, "Start Tug with Windows", ID_AUTOSTART);
    b.note(
        232,
        60,
        "Tug runs as administrator so that it works on every window. Started with Windows, it does not ask for permission at logon.",
    );

    // Mouse
    b.page = Some(1);
    b.header("Mouse", "What each button does while the key is held.");
    let actions: Vec<&str> = ACTIONS.iter().map(|a| a.0).collect();
    let rows = ["Left button", "Right button", "Middle button", "Button 4 (back)", "Button 5 (forward)"];
    for (i, name) in rows.iter().enumerate() {
        let y = 82 + 36 * i as i32;
        b.label(X0, y, LABEL_W, name);
        b.combo(FIELD_X, y, 240, ID_BUTTON0 + i as i32, &actions);
    }
    b.label(X0, 82 + 36 * 5, LABEL_W, "Wheel");
    let scrolls: Vec<&str> = SCROLLS.iter().map(|a| a.0).collect();
    b.combo(FIELD_X, 82 + 36 * 5, 240, ID_SCROLL, &scrolls);
    b.note(
        82 + 36 * 6 + 10,
        60,
        "Double-click with the Move button to maximize or restore. Press Escape during a drag to put the window back where it was.",
    );

    // Snapping
    b.page = Some(2);
    b.header("Snapping", "How windows stick to edges, fill parts of the screen, and resize.");
    b.label(X0, 82, LABEL_W, "Magnetic edges");
    let snaps: Vec<&str> = SNAPS.iter().map(|a| a.0).collect();
    b.combo(FIELD_X, 82, 260, ID_SNAP_MODE, &snaps);
    b.label(X0, 118, LABEL_W, "Stick distance");
    b.number(FIELD_X, 118, ID_SNAP_TH);
    b.check(162, "Drag to a screen edge or corner to fill that part of the screen", ID_AERO);
    b.label(X0, 194, LABEL_W, "Edge sensitivity");
    b.number(FIELD_X, 194, ID_AERO_TH);
    b.check(240, "Grabbing the middle of a window resizes it around its centre", ID_CENTER);
    b.check(270, "Also resize windows that have no resizable border", ID_ALL_WINDOWS);
    b.check(300, "Show the size in pixels while resizing", ID_SHOW_SIZE);
    b.note(340, 40, "Hold Shift during a drag to switch magnetic edges off or on for that one drag.");

    // Exceptions
    b.page = Some(3);
    b.header("Exceptions", "Windows that Tug should leave alone. One entry per line.");
    let (col, gap) = (224, 16);
    b.lines(X0, 78, col, 108, ID_PROCESSES, "Programs (photoshop.exe)");
    b.lines(X0 + col + gap, 78, col, 108, ID_CLASSES, "Window classes");
    b.lines(X0, 222, col, 108, ID_TITLES, "Titles containing");
    b.lines(X0 + col + gap, 222, col, 108, ID_PAUSE, "Pause Tug while running");
    b.check(368, "Leave fullscreen windows alone (games, video)", ID_FULLSCREEN);
    b.note(
        398,
        40,
        "\"Pause Tug while running\": as long as one of these programs has the active window, Tug does nothing anywhere.",
    );

    // How it works
    b.page = Some(4);
    b.header("How it works", "Everything Tug does, in one place.");
    b.ctl(
        "EDIT",
        HELP,
        ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL | WS_VSCROLL,
        0,
        X0,
        76,
        CW,
        H - 56 - 76 - 10,
        -1,
    );
    b.page = None;
}

unsafe fn item(id: i32) -> HWND {
    GetDlgItem(hwnd(), id)
}

unsafe fn set_text(id: i32, s: &str) {
    SetWindowTextW(item(id), wide(s).as_ptr());
}

unsafe fn get_text(id: i32) -> String {
    let h = item(id);
    let n = GetWindowTextLengthW(h);
    let mut buf = vec![0u16; n as usize + 1];
    let got = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
    String::from_utf16_lossy(&buf[..got.max(0) as usize])
}

unsafe fn set_check(id: i32, on: bool) {
    SendMessageW(item(id), BM_SETCHECK_, on as usize, 0);
}

unsafe fn get_check(id: i32) -> bool {
    SendMessageW(item(id), BM_GETCHECK_, 0, 0) == 1
}

unsafe fn set_sel(id: i32, i: usize) {
    SendMessageW(item(id), CB_SETCURSEL_, i, 0);
}

unsafe fn get_sel(id: i32) -> usize {
    SendMessageW(item(id), CB_GETCURSEL_, 0, 0).max(0) as usize
}

fn pos<T: PartialEq + Copy>(table: &[(&str, T)], v: T) -> usize {
    table.iter().position(|e| e.1 == v).unwrap_or(0)
}

fn normalize_modifier(s: &str) -> String {
    s.to_lowercase().replace(' ', "")
}

/// Fill the controls from the active settings.
unsafe fn load_form() {
    let c = config::get();
    let m = normalize_modifier(&c.general.modifier);
    match MODIFIERS.iter().position(|e| e.1 == m) {
        Some(i) => set_sel(ID_MODIFIER, i),
        None => {
            // a combination typed into the file by hand: offer it as it is
            let i = SendMessageW(item(ID_MODIFIER), CB_ADDSTRING_, 0, wide(&m).as_ptr() as LPARAM);
            set_sel(ID_MODIFIER, i.max(0) as usize);
        }
    }
    set_check(ID_RAISE, c.general.raise_on_drag);
    set_text(ID_DRAG_TH, &c.general.drag_threshold.to_string());
    set_check(ID_AUTOSTART, autostart::is_enabled());
    for i in 0..5 {
        set_sel(ID_BUTTON0 + i as i32, pos(ACTIONS, c.action(i)));
    }
    set_sel(ID_SCROLL, pos(SCROLLS, c.mouse.scroll));
    set_sel(ID_SNAP_MODE, pos(SNAPS, c.snap.mode));
    set_text(ID_SNAP_TH, &c.snap.threshold.to_string());
    set_check(ID_AERO, c.snap.aero);
    set_text(ID_AERO_TH, &c.snap.aero_threshold.to_string());
    set_check(ID_CENTER, c.resize.center);
    set_check(ID_ALL_WINDOWS, c.resize.all_windows);
    set_check(ID_SHOW_SIZE, c.resize.show_size);
    set_text(ID_PROCESSES, &c.blacklist.processes.join("\r\n"));
    set_text(ID_CLASSES, &c.blacklist.classes.join("\r\n"));
    set_text(ID_TITLES, &c.blacklist.titles.join("\r\n"));
    set_text(ID_PAUSE, &c.blacklist.pause_processes.join("\r\n"));
    set_check(ID_FULLSCREEN, c.blacklist.fullscreen);
}

unsafe fn number(id: i32, what: &str, max: i32) -> Result<i32, String> {
    match get_text(id).trim().parse::<i32>() {
        Ok(v) if (0..=max).contains(&v) => Ok(v),
        _ => Err(format!("{what} must be a number from 0 to {max}.")),
    }
}

unsafe fn entries(id: i32) -> Vec<String> {
    get_text(id).lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()
}

/// Read the controls into a configuration.
unsafe fn read_form() -> Result<Config, String> {
    let mut c = Config::default();
    let i = get_sel(ID_MODIFIER);
    c.general.modifier = match MODIFIERS.get(i) {
        Some(m) => m.1.to_string(),
        None => normalize_modifier(&config::get().general.modifier),
    };
    c.general.raise_on_drag = get_check(ID_RAISE);
    c.general.drag_threshold = number(ID_DRAG_TH, "\"Start dragging after\"", 50)?;
    let act = |i: i32| ACTIONS[get_sel(ID_BUTTON0 + i).min(ACTIONS.len() - 1)].1;
    c.mouse.left = act(0);
    c.mouse.right = act(1);
    c.mouse.middle = act(2);
    c.mouse.button4 = act(3);
    c.mouse.button5 = act(4);
    c.mouse.scroll = SCROLLS[get_sel(ID_SCROLL).min(SCROLLS.len() - 1)].1;
    c.snap.mode = SNAPS[get_sel(ID_SNAP_MODE).min(SNAPS.len() - 1)].1;
    c.snap.threshold = number(ID_SNAP_TH, "\"Stick distance\"", 200)?;
    c.snap.aero = get_check(ID_AERO);
    c.snap.aero_threshold = number(ID_AERO_TH, "\"Edge sensitivity\"", 100)?.max(1);
    c.resize.center = get_check(ID_CENTER);
    c.resize.all_windows = get_check(ID_ALL_WINDOWS);
    c.resize.show_size = get_check(ID_SHOW_SIZE);
    c.blacklist.processes = entries(ID_PROCESSES);
    c.blacklist.classes = entries(ID_CLASSES);
    c.blacklist.titles = entries(ID_TITLES);
    c.blacklist.pause_processes = entries(ID_PAUSE);
    c.blacklist.fullscreen = get_check(ID_FULLSCREEN);
    c.finish()?;
    if (0..5).all(|i| !matches!(c.action(i), Action::Move | Action::Resize)) {
        // not an error, but worth a moment's thought before the user wonders why nothing drags
        let text = wide("No button is set to move or resize windows. Save anyway?");
        if MessageBoxW(hwnd(), text.as_ptr(), wide("Tug").as_ptr(), MB_YESNO | MB_ICONQUESTION) != IDYES {
            return Err(String::new());
        }
    }
    Ok(c)
}

fn warn(text: &str) {
    unsafe {
        MessageBoxW(hwnd(), wide(text).as_ptr(), wide("Tug").as_ptr(), MB_OK | MB_ICONWARNING);
    }
}

/// Validate, write settings.toml, apply. False if something needs the user's attention.
unsafe fn save() -> bool {
    let c = match read_form() {
        Ok(c) => c,
        Err(e) => {
            if !e.is_empty() {
                warn(&e);
            }
            return false;
        }
    };
    let _ = std::fs::create_dir_all(config::dir());
    if let Err(e) = std::fs::write(config::path(), config::render(&c)) {
        warn(&format!("The settings could not be saved:\n{e}"));
        return false;
    }
    ui::reload_config(true);
    let want = get_check(ID_AUTOSTART);
    if want != autostart::is_enabled() {
        if let Err(e) = autostart::set(want) {
            crate::log!("autostart: {e}");
            warn(&format!("\"Start Tug with Windows\" could not be changed:\n{e}"));
            set_check(ID_AUTOSTART, autostart::is_enabled());
            return false;
        }
    }
    true
}

unsafe fn show_page(page: usize) {
    let page = page.min(PAGES.len() - 1);
    STATE.with(|s| {
        if let Some(ui) = s.borrow().as_ref() {
            for (i, ctls) in ui.pages.iter().enumerate() {
                for &c in ctls {
                    ShowWindow(c as HWND, if i == page { SW_SHOW } else { SW_HIDE });
                }
            }
        }
    });
    SendMessageW(item(ID_NAV), LB_SETCURSEL_, page, 0);
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let (id, code) = ((wp & 0xFFFF) as i32, ((wp >> 16) & 0xFFFF) as u32);
            match id {
                ID_NAV if code == LBN_SELCHANGE_ => {
                    let sel = SendMessageW(lp as HWND, LB_GETCURSEL_, 0, 0);
                    show_page(sel.max(0) as usize);
                }
                IDOK => {
                    if save() {
                        DestroyWindow(h);
                    }
                }
                IDCANCEL => {
                    DestroyWindow(h);
                }
                ID_APPLY => {
                    save();
                }
                ID_OPEN_FILE => ui::open_in_notepad(&config::path()),
                _ => {}
            }
            0
        }
        // white page: statics, checkboxes and the read-only help text all sit on it
        WM_CTLCOLORSTATIC | WM_CTLCOLORLISTBOX | WM_CTLCOLORBTN => {
            let dc = wp as HDC;
            SetBkColor(dc, 0x00FF_FFFF);
            SetTextColor(dc, if GetDlgCtrlID(lp as HWND) == ID_HINT { 0x0070_6860 } else { 0x0020_1C1A });
            GetStockObject(WHITE_BRUSH) as LRESULT
        }
        WM_CLOSE => {
            DestroyWindow(h);
            0
        }
        WM_DESTROY => {
            WINDOW.store(0, Relaxed);
            STATE.with(|s| {
                if let Some(ui) = s.borrow_mut().take() {
                    DeleteObject(ui.font);
                    DeleteObject(ui.bold);
                    DeleteObject(ui.title);
                }
            });
            0
        }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

unsafe fn make_font(px: i32, weight: i32) -> HFONT {
    CreateFontW(-px, 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr())
}

/// Open the settings window on a page, or bring it forward if it is already open.
pub fn show(page: usize) {
    create(page, true);
}

/// Render a page of the settings window to a BMP file without showing anything on screen
/// (`tug --shot <page> <file>`): lets the layout be checked without touching the desktop.
pub fn shot(page: usize, path: &str) -> bool {
    unsafe {
        create(page, false);
        let h = hwnd();
        if h.is_null() {
            return false;
        }
        // Shown far outside every monitor so that Windows composes it for real (combo boxes and
        // themed borders do not draw into a plain WM_PRINT), then read back from the compositor.
        SetWindowPos(h, null_mut(), -32000, -32000, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        let until = std::time::Instant::now() + std::time::Duration::from_millis(600);
        let mut msg: MSG = std::mem::zeroed();
        while std::time::Instant::now() < until {
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        println!("form reads back as loaded: {}", read_form().ok().as_ref() == Some(&*config::get()));
        let mut rc: RECT = std::mem::zeroed();
        GetWindowRect(h, &mut rc);
        let (w, hgt) = (rc.right - rc.left, rc.bottom - rc.top);
        let screen = GetDC(null_mut());
        let mem = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, w, hgt);
        let old = SelectObject(mem, bmp);
        PrintWindow(h, mem, 2); // PW_RENDERFULLCONTENT
        SelectObject(mem, old);
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = hgt;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        let mut px = vec![0u8; (w * hgt * 4) as usize];
        GetDIBits(mem, bmp, 0, hgt as u32, px.as_mut_ptr() as *mut _, &mut bi, DIB_RGB_COLORS);
        DeleteObject(bmp);
        DeleteDC(mem);
        ReleaseDC(null_mut(), screen);
        DestroyWindow(h);
        let mut file = Vec::with_capacity(54 + px.len());
        file.extend_from_slice(b"BM");
        file.extend_from_slice(&(54 + px.len() as u32).to_le_bytes());
        file.extend_from_slice(&[0; 4]);
        file.extend_from_slice(&54u32.to_le_bytes());
        file.extend_from_slice(&40u32.to_le_bytes());
        file.extend_from_slice(&w.to_le_bytes());
        file.extend_from_slice(&hgt.to_le_bytes());
        file.extend_from_slice(&1u16.to_le_bytes());
        file.extend_from_slice(&32u16.to_le_bytes());
        file.extend_from_slice(&[0; 24]);
        file.extend_from_slice(&px);
        std::fs::write(path, file).is_ok()
    }
}

#[link(name = "user32")]
extern "system" {
    fn PrintWindow(hwnd: HWND, dc: HDC, flags: u32) -> BOOL;
}

fn create(page: usize, visible: bool) {
    unsafe {
        if !hwnd().is_null() {
            show_page(page);
            ShowWindow(hwnd(), SW_RESTORE);
            SetForegroundWindow(hwnd());
            return;
        }
        let inst = GetModuleHandleW(null());
        let icc = INITCOMMONCONTROLSEX { dwSize: 8, dwICC: ICC_STANDARD_CLASSES };
        InitCommonControlsEx(&icc);

        let class = wide(CLASS);
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(proc);
        wc.hInstance = inst;
        wc.lpszClassName = class.as_ptr();
        wc.hbrBackground = GetStockObject(WHITE_BRUSH) as HBRUSH;
        wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        wc.hIcon = LoadIconW(inst, 1 as *const u16);
        RegisterClassW(&wc); // fails harmlessly the second time

        // open on the monitor the pointer is on, sized for its scaling
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        let here = crate::geom::Rect::new(pt.x, pt.y, pt.x + 1, pt.y + 1);
        let dpi = crate::win::monitor_dpi(here) as i32;
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let mut rc = RECT { left: 0, top: 0, right: W * dpi / 96, bottom: H * dpi / 96 };
        AdjustWindowRectEx(&mut rc, style, 0, WS_EX_CONTROLPARENT);
        let (w, hgt) = (rc.right - rc.left, rc.bottom - rc.top);
        let work = crate::win::monitor_at(pt.x, pt.y).map(|m| m.1).unwrap_or(crate::geom::Rect::new(0, 0, w, hgt));
        let h = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            class.as_ptr(),
            wide("Tug settings").as_ptr(),
            style,
            work.l + (work.w() - w) / 2,
            work.t + (work.h() - hgt) / 2,
            w,
            hgt,
            null_mut(),
            null_mut(),
            inst,
            null(),
        );
        if h.is_null() {
            crate::log!("could not create the settings window");
            return;
        }
        WINDOW.store(h as isize, Relaxed);

        let mut b = Builder {
            parent: h,
            inst,
            dpi,
            font: make_font(15 * dpi / 96, 400),
            bold: make_font(15 * dpi / 96, 600),
            title: make_font(24 * dpi / 96, 600),
            page: None,
            pages: vec![Vec::new(); PAGES.len()],
        };
        build(&mut b);
        STATE.with(|s| {
            *s.borrow_mut() = Some(Ui { pages: std::mem::take(&mut b.pages), font: b.font, bold: b.bold, title: b.title })
        });
        load_form();
        show_page(page);
        if visible {
            ShowWindow(h, SW_SHOW);
            SetForegroundWindow(h);
            SetFocus(item(ID_NAV));
        }
    }
}

//! Settings: `%APPDATA%\fezcode\Tug\settings.toml`, reloaded when the file changes.

use serde::Deserialize;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Nothing,
    Move,
    Resize,
    Close,
    Minimize,
    Maximize,
    Lower,
    AlwaysOnTop,
    Borderless,
    Center,
    Kill,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ScrollAction {
    Nothing,
    Volume,
    Transparency,
    Lower,
    Zoom,
    HScroll,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SnapMode {
    Off,
    Screen,
    Windows,
    All,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct General {
    pub modifier: String,
    pub raise_on_drag: bool,
    pub drag_threshold: i32,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Mouse {
    pub left: Action,
    pub right: Action,
    pub middle: Action,
    pub button4: Action,
    pub button5: Action,
    pub scroll: ScrollAction,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Snap {
    pub mode: SnapMode,
    pub threshold: i32,
    pub aero: bool,
    pub aero_threshold: i32,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Resize {
    pub center: bool,
    pub all_windows: bool,
    pub show_size: bool,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Blacklist {
    pub processes: Vec<String>,
    pub classes: Vec<String>,
    pub titles: Vec<String>,
    pub pause_processes: Vec<String>,
    pub fullscreen: bool,
}

#[derive(Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub general: General,
    pub mouse: Mouse,
    pub snap: Snap,
    pub resize: Resize,
    pub blacklist: Blacklist,
    /// Parsed `general.modifier`: every group needs one of its keys held.
    #[serde(skip)]
    pub mods: Vec<Vec<u16>>,
}

impl Default for General {
    fn default() -> Self {
        General { modifier: "alt".into(), raise_on_drag: true, drag_threshold: 3 }
    }
}
impl Default for Mouse {
    fn default() -> Self {
        Mouse {
            left: Action::Move,
            right: Action::Resize,
            middle: Action::Maximize,
            button4: Action::Nothing,
            button5: Action::Nothing,
            scroll: ScrollAction::Nothing,
        }
    }
}
impl Default for Snap {
    fn default() -> Self {
        Snap { mode: SnapMode::Windows, threshold: 16, aero: true, aero_threshold: 6 }
    }
}
impl Default for Resize {
    fn default() -> Self {
        Resize { center: true, all_windows: true, show_size: true }
    }
}
impl Default for Blacklist {
    fn default() -> Self {
        Blacklist {
            processes: vec![],
            classes: vec![],
            titles: vec![],
            pause_processes: vec![],
            fullscreen: true,
        }
    }
}

/// Shell surfaces that must never be dragged, whatever the settings say.
const BUILTIN_CLASSES: &[&str] = &[
    "progman",
    "workerw",
    "shell_traywnd",
    "shell_secondarytraywnd",
    "windows.ui.core.corewindow",
    "xamlexplorerhostislandwindow",
    "multitaskingviewframe",
    "taskswitcherwnd",
    "notifyiconoverflowwindow",
    "toplevelwindowforoverflowxamlisland",
    "shell_inputswitchtoplevelwindow",
    "foregroundstaging",
    "xaml_windowedpopupclass",
    "tooltips_class32",
    "#32768",
    "tugoverlay",
    "tugcursor",
    "tuglabel",
    "tugsettings",
];

pub fn parse_modifier(s: &str) -> Result<Vec<Vec<u16>>, String> {
    let mut groups = Vec::new();
    for tok in s.split('+') {
        let g: &[u16] = match tok.trim().to_ascii_lowercase().as_str() {
            "alt" => &[0xA4, 0xA5],
            "lalt" => &[0xA4],
            "ralt" => &[0xA5],
            "ctrl" | "control" => &[0xA2, 0xA3],
            "lctrl" => &[0xA2],
            "rctrl" => &[0xA3],
            "shift" => &[0xA0, 0xA1],
            "lshift" => &[0xA0],
            "rshift" => &[0xA1],
            "win" => &[0x5B, 0x5C],
            "lwin" => &[0x5B],
            "rwin" => &[0x5C],
            other => {
                return Err(format!(
                    "general.modifier: unknown key \"{other}\" (use alt, lalt, ralt, ctrl, lctrl, rctrl, shift, lshift, rshift, win, lwin, rwin, joined with +)"
                ))
            }
        };
        groups.push(g.to_vec());
    }
    Ok(groups)
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        let mut c: Config = toml::from_str(text).map_err(|e| e.to_string())?;
        c.finish()?;
        Ok(c)
    }

    pub fn finish(&mut self) -> Result<(), String> {
        self.mods = parse_modifier(&self.general.modifier)?;
        self.snap.threshold = self.snap.threshold.clamp(0, 200);
        self.snap.aero_threshold = self.snap.aero_threshold.clamp(1, 100);
        self.general.drag_threshold = self.general.drag_threshold.clamp(0, 50);
        for list in [
            &mut self.blacklist.processes,
            &mut self.blacklist.classes,
            &mut self.blacklist.titles,
            &mut self.blacklist.pause_processes,
        ] {
            for s in list.iter_mut() {
                *s = s.trim().to_lowercase();
            }
            list.retain(|s| !s.is_empty());
        }
        Ok(())
    }

    pub fn action(&self, button: usize) -> Action {
        match button {
            0 => self.mouse.left,
            1 => self.mouse.right,
            2 => self.mouse.middle,
            3 => self.mouse.button4,
            _ => self.mouse.button5,
        }
    }

    pub fn is_mod_vk(&self, vk: u32) -> bool {
        self.mods.iter().any(|g| g.iter().any(|&k| k as u32 == vk))
    }

    /// Alt and Win open a menu when tapped on their own, so a swallowed click needs masking.
    pub fn needs_mask(&self) -> bool {
        self.mods.iter().flatten().any(|&k| matches!(k, 0xA4 | 0xA5 | 0x5B | 0x5C))
    }

    pub fn class_blocked(&self, class: &str) -> bool {
        let c = class.to_lowercase();
        BUILTIN_CLASSES.contains(&c.as_str()) || self.blacklist.classes.contains(&c)
    }

    pub fn title_blocked(&self, title: &str) -> bool {
        if self.blacklist.titles.is_empty() {
            return false;
        }
        let t = title.to_lowercase();
        self.blacklist.titles.iter().any(|p| t.contains(p))
    }
}

/// `exe` is a lowercase file name; entries may be written with or without ".exe".
pub fn process_listed(list: &[String], exe: &str) -> bool {
    !exe.is_empty()
        && list.iter().any(|p| p == exe || exe.strip_suffix(".exe").map_or(false, |stem| stem == p))
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Nothing => "nothing",
            Action::Move => "move",
            Action::Resize => "resize",
            Action::Close => "close",
            Action::Minimize => "minimize",
            Action::Maximize => "maximize",
            Action::Lower => "lower",
            Action::AlwaysOnTop => "alwaysontop",
            Action::Borderless => "borderless",
            Action::Center => "center",
            Action::Kill => "kill",
        }
    }
}

impl ScrollAction {
    pub fn as_str(self) -> &'static str {
        match self {
            ScrollAction::Nothing => "nothing",
            ScrollAction::Volume => "volume",
            ScrollAction::Transparency => "transparency",
            ScrollAction::Lower => "lower",
            ScrollAction::Zoom => "zoom",
            ScrollAction::HScroll => "hscroll",
        }
    }
}

impl SnapMode {
    pub fn as_str(self) -> &'static str {
        match self {
            SnapMode::Off => "off",
            SnapMode::Screen => "screen",
            SnapMode::Windows => "windows",
            SnapMode::All => "all",
        }
    }
}

fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn list(v: &[String]) -> String {
    format!("[{}]", v.iter().map(|s| quote(s)).collect::<Vec<_>>().join(", "))
}

/// The settings file for a configuration, comments included. This is what the settings window
/// saves and what a first run creates.
pub fn render(c: &Config) -> String {
    format!(
        r#"# Tug settings. Edit them in the settings window (tray icon > Settings) or here.
# Saved changes are picked up within a couple of seconds; a mistake in this file is reported
# from the tray icon and the previous settings stay active.

[general]
# Key to hold while clicking. One of: alt, lalt, ralt, ctrl, lctrl, rctrl, shift, lshift,
# rshift, win, lwin, rwin. Join with + to require several, for example "ctrl+alt".
modifier = {modifier}
# Bring the window to the front when a drag starts.
raise_on_drag = {raise}
# Pixels the cursor must travel before a drag begins (avoids accidental nudges).
drag_threshold = {drag_threshold}

[mouse]
# What each button does while the modifier is held.
# Actions: move, resize, close, minimize, maximize, lower, alwaysontop, borderless, center,
#          kill, nothing.
# Double-clicking with the "move" button toggles maximize. Escape cancels a drag.
left = "{left}"
right = "{right}"
middle = "{middle}"
button4 = "{button4}"
button5 = "{button5}"
# Wheel actions: volume, transparency, lower, zoom, hscroll, nothing.
scroll = "{scroll}"

[snap]
# off     - no magnetic edges
# screen  - stick to screen edges
# windows - also stick to the outside of other windows
# all     - also stick to the inside of other windows
# Hold Shift during a drag to flip snapping on or off for that drag.
mode = "{mode}"
# Stick distance in pixels.
threshold = {threshold}
# Drag to a screen edge to fill half the screen, a corner for a quarter, the top to maximize.
aero = {aero}
# How close to the screen edge (pixels) the cursor must be.
aero_threshold = {aero_threshold}

[resize]
# Grabbing the middle of a window resizes it around its centre.
center = {center}
# Also resize windows that have no resizable border.
all_windows = {all_windows}
# Show the window's size (width x height in pixels) while resizing.
show_size = {show_size}

[blacklist]
# Windows Tug leaves alone (the click goes to the application as usual).
# Process names, with or without ".exe".
processes = {processes}
# Window class names.
classes = {classes}
# Any window whose title contains one of these.
titles = {titles}
# While one of these processes owns the active window, Tug does nothing at all.
pause_processes = {pause}
# Leave fullscreen windows (games, video) alone.
fullscreen = {fullscreen}
"#,
        modifier = quote(&c.general.modifier),
        raise = c.general.raise_on_drag,
        drag_threshold = c.general.drag_threshold,
        left = c.mouse.left.as_str(),
        right = c.mouse.right.as_str(),
        middle = c.mouse.middle.as_str(),
        button4 = c.mouse.button4.as_str(),
        button5 = c.mouse.button5.as_str(),
        scroll = c.mouse.scroll.as_str(),
        mode = c.snap.mode.as_str(),
        threshold = c.snap.threshold,
        aero = c.snap.aero,
        aero_threshold = c.snap.aero_threshold,
        center = c.resize.center,
        all_windows = c.resize.all_windows,
        show_size = c.resize.show_size,
        processes = list(&c.blacklist.processes),
        classes = list(&c.blacklist.classes),
        titles = list(&c.blacklist.titles),
        pause = list(&c.blacklist.pause_processes),
        fullscreen = c.blacklist.fullscreen,
    )
}

pub fn dir() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("fezcode").join("Tug")
}

pub fn path() -> PathBuf {
    dir().join("settings.toml")
}

/// Read the settings file, creating it from the template on first run.
pub fn load() -> Result<Config, String> {
    let p = path();
    if !p.exists() {
        let _ = std::fs::create_dir_all(dir());
        std::fs::write(&p, render(&Config::default())).map_err(|e| format!("cannot create {}: {e}", p.display()))?;
    }
    let text = std::fs::read_to_string(&p).map_err(|e| format!("cannot read {}: {e}", p.display()))?;
    Config::parse(text.trim_start_matches('\u{feff}'))
}

static CURRENT: RwLock<Option<Arc<Config>>> = RwLock::new(None);

pub fn get() -> Arc<Config> {
    if let Ok(g) = CURRENT.read() {
        if let Some(c) = g.as_ref() {
            return c.clone();
        }
    }
    let mut c = Config::default();
    let _ = c.finish();
    Arc::new(c)
}

pub fn set(c: Config) {
    if let Ok(mut g) = CURRENT.write() {
        *g = Some(Arc::new(c));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_matches_the_defaults() {
        let from_file = Config::parse(&render(&Config::default())).unwrap();
        let from_code = Config::parse("").unwrap();
        assert_eq!(from_file, from_code);
    }

    #[test]
    fn saved_settings_read_back_identically() {
        let mut c = Config::default();
        c.general.modifier = "ctrl+win".into();
        c.general.raise_on_drag = false;
        c.general.drag_threshold = 9;
        c.mouse.left = Action::Resize;
        c.mouse.middle = Action::AlwaysOnTop;
        c.mouse.button5 = Action::Kill;
        c.mouse.scroll = ScrollAction::HScroll;
        c.snap.mode = SnapMode::All;
        c.snap.threshold = 40;
        c.snap.aero = false;
        c.resize.center = false;
        c.resize.show_size = false;
        c.blacklist.processes = vec!["photoshop.exe".into(), "odd \"name\".exe".into()];
        c.blacklist.classes = vec!["back\\slash".into()];
        c.blacklist.titles = vec!["remote desktop".into()];
        c.blacklist.pause_processes = vec!["game".into()];
        c.blacklist.fullscreen = false;
        c.finish().unwrap();
        assert_eq!(Config::parse(&render(&c)).unwrap(), c);
    }

    #[test]
    fn modifier_combinations() {
        assert_eq!(parse_modifier("alt").unwrap(), vec![vec![0xA4, 0xA5]]);
        assert_eq!(parse_modifier("Ctrl + LWin").unwrap(), vec![vec![0xA2, 0xA3], vec![0x5B]]);
        assert!(parse_modifier("hyper").is_err());
        assert!(Config::parse("[general]\nmodifier = \"ctrl\"").map(|c| !c.needs_mask()).unwrap());
        assert!(Config::parse("").unwrap().needs_mask());
    }

    #[test]
    fn typos_are_rejected_with_a_message() {
        assert!(Config::parse("[mouse]\nleft = \"moove\"").is_err());
        assert!(Config::parse("[snap]\ntreshold = 5").is_err());
    }

    #[test]
    fn lists_match_loosely() {
        let c = Config::parse("[blacklist]\nprocesses = [\"Photoshop\", \"game.exe\"]\ntitles = [\"Remote\"]\nclasses = [\"MyClass\"]").unwrap();
        assert!(process_listed(&c.blacklist.processes, "photoshop.exe"));
        assert!(process_listed(&c.blacklist.processes, "game.exe"));
        assert!(!process_listed(&c.blacklist.processes, "notepad.exe"));
        assert!(!process_listed(&c.blacklist.processes, ""));
        assert!(c.title_blocked("My REMOTE session"));
        assert!(c.class_blocked("myclass"));
        assert!(c.class_blocked("Shell_TrayWnd"));
        assert!(!c.class_blocked("Notepad"));
    }

    #[test]
    fn values_are_clamped() {
        let c = Config::parse("[snap]\nthreshold = 9999\naero_threshold = 0").unwrap();
        assert_eq!(c.snap.threshold, 200);
        assert_eq!(c.snap.aero_threshold, 1);
    }
}

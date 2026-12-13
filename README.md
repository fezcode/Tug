<p align="center"><img src="docs/images/icon.png" width="96" height="96" alt="Tug icon"></p>

<h1 align="center">Tug</h1>

<p align="center"><b>Hold Alt and drag anywhere in a window to move or resize it.</b><br>
The AltDrag idea for Windows 10 and 11, rewritten in Rust and built to keep working.</p>

<p align="center">
  <a href="https://github.com/fezcode/Tug/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/fezcode/Tug?label=release&color=3B82F6"></a>
  <img alt="Windows 10 and 11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-0A84FF">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-single%20exe-B7410E">
  <a href="LICENSE.txt"><img alt="MIT License" src="https://img.shields.io/badge/license-MIT-8E8E93"></a>
</p>

<p align="center">
  <a href="#install">Install</a> &nbsp;·&nbsp;
  <a href="#gestures">Gestures</a> &nbsp;·&nbsp;
  <a href="#snapping">Snapping</a> &nbsp;·&nbsp;
  <a href="#settings">Settings</a> &nbsp;·&nbsp;
  <a href="#why-it-keeps-working">Reliability</a> &nbsp;·&nbsp;
  <a href="#build-from-source">Build</a>
</p>

<p align="center"><img src="docs/images/mouse.png" width="660" alt="The Tug settings window on the Mouse page, with an action chosen for each mouse button"></p>

Title bars are small targets and window borders are a few pixels wide. Tug makes the whole window the
handle: hold a key, press a mouse button anywhere inside it, and drag. It is one small executable with
no runtime and no injected DLL, it lives in the tray, and it is designed around the one thing tools of
this kind are known for getting wrong: quietly stopping.

## Gestures

Everything happens while the key is held. The key is Alt unless you change it.

| Gesture | What it does |
|---|---|
| Left-drag | Moves the window |
| Right-drag | Resizes it from the nearest edge or corner. Grabbing the middle resizes around the centre. The size in pixels is shown while you drag |
| Middle-click | Maximizes or restores |
| Double left-click | Maximizes or restores |
| Drag to a screen edge | Fills half the screen, a quarter, or maximizes |
| Shift, during a drag | Switches magnetic edges off or on for that one drag |
| Escape, during a drag | Puts the window back exactly where it was |

Each of the five mouse buttons can be given any action: move, resize, maximize, minimize, close, send to
back, always on top, borderless, center on screen, or kill the program. The wheel can change the volume,
the window's transparency or its size, bring it forward or send it back, or scroll sideways.

The pointer changes to a move or resize arrow for the length of a drag, so you always know what you grabbed.

## Snapping

**Magnetic edges.** While you move or resize, the window's edges stick to the screen edges and to other
windows when they come close. Snapping measures the frame you actually see, not the invisible resize
border Windows adds around it, so windows meet edge to edge with no gap.

**Screen zones.** Drag a window until the pointer touches a screen edge and a preview appears.

<p align="center"><img src="docs/images/zones.svg" width="760" alt="Dragging to the left or right edge fills half the screen, a corner fills a quarter, and the top edge maximizes"></p>

Dragging a maximized or zoned window away restores its earlier size and keeps it under the pointer.

## Settings

Right-click the tray icon and choose **Settings**, or start Tug again while it is running. One window
holds everything, and its last page explains how Tug works in plain language.

<table>
  <tr>
    <td width="50%"><img src="docs/images/general.png" alt="General page: the key to hold and how a drag starts"><p align="center"><sub>General</sub></p></td>
    <td width="50%"><img src="docs/images/snapping.png" alt="Snapping page: magnetic edges, screen zones and resize options"><p align="center"><sub>Snapping</sub></p></td>
  </tr>
  <tr>
    <td><img src="docs/images/exceptions.png" alt="Exceptions page: programs, window classes and titles that Tug leaves alone"><p align="center"><sub>Exceptions</sub></p></td>
    <td><img src="docs/images/help.png" alt="How it works page: a plain explanation of every feature"><p align="center"><sub>How it works</sub></p></td>
  </tr>
</table>

**Exceptions.** Some programs use Alt and click themselves. List them by program name, window class or
title and Tug passes the click straight through. A second list pauses Tug completely while a given
program is active. Fullscreen games and videos are left alone by default, and the desktop and taskbar
are never touched.

The same settings are kept as commented text in `%APPDATA%\fezcode\Tug\settings.toml`. Editing that file
by hand works too: changes are picked up within two seconds, and a mistake is reported from the tray
while the previous settings stay in force.

## Why it keeps working

Tools like this usually fail the same way: Windows silently disconnects a low-level input hook that
answers too slowly, and never tells the program. Tug is built around not letting that happen, and
around recovering if it does.

| | |
|---|---|
| **The hook never waits** | The input hook only decides whether to swallow a click or pass it on. Moving windows, talking to other programs and everything else that can be slow happens on a separate thread |
| **A watchdog reconnects it** | Every two seconds Tug compares the system's last input with the last input its hooks saw. If the hooks have fallen behind they are reinstalled. The same happens after sleep, unlocking and reconnecting a session |
| **The key cannot get stuck** | The modifier is read from the system at the moment of the click instead of being tracked, so a key release that was missed behind a lock screen or a UAC prompt leaves nothing behind |
| **Clicks stay paired** | A press that Tug swallowed always has its release swallowed too. A second press ends a drag whose release was lost |
| **Frozen programs cannot freeze it** | A program that stops responding gets its window moves posted instead of sent, so it can still be dragged out of the way and cannot block Tug |
| **Slow programs cannot lag** | Pointer positions are coalesced: a window that is slow to redraw receives only the newest position, never a backlog |
| **No menu flashes** | Releasing Alt after a drag does not light up the window's menu bar |
| **It survives Explorer** | The tray icon is added again when Explorer restarts |
| **One bad window is not fatal** | A failure while handling a window is logged and Tug carries on |

Geometry is done in physical pixels on every monitor, so mixed scaling and multiple monitors behave.

## Administrator

Tug runs as administrator. Windows hides the mouse and keyboard from ordinary programs whenever an
administrator window is under the pointer (Task Manager, an installer, an elevated terminal), so a tool
without those rights works on some windows and silently not on others. Started by hand, Tug asks for
permission once. Started with Windows it does not ask at all, because it starts from an elevated logon
task. For the same reason the installer puts it in Program Files, where only an administrator can
replace it.

## Install

Download `Tug-Setup-x.y.z.exe` from the [latest release](https://github.com/fezcode/Tug/releases/latest)
and run it. The installer starts Tug but does not register anything to run at startup. To have Tug
start with Windows, tick **Start Tug with Windows** on the General page of its settings.

Tug then sits in the tray. Left-click the icon to switch it off and on (it turns grey when off),
right-click for Settings, How it works, the log and Exit.

Uninstalling stops Tug, removes its logon task, and keeps your settings unless you ask for them to be
removed as well.

## Command line

```
tug                     start, or open the settings window if Tug is already running
tug --settings          open the settings window
tug --reload            re-read the settings file
tug --quit              stop the running instance
tug --autostart on|off  start with Windows (from an administrator prompt)
tug --diag              print monitors, windows and hook status
tug --version
```

`--diag` prints what Tug sees without changing anything: every monitor with its work area, and every
window with its visible frame and invisible borders. It is the first thing to run if a particular window
misbehaves. The log is `%APPDATA%\fezcode\Tug\tug.log` and records every reconnect.

## Build from source

Tug needs a Rust toolchain for `x86_64-pc-windows-msvc` and the Windows SDK. Nothing else: the icons
are drawn by the build script.

```
cargo test
cargo build --release
```

The result is `target\release\tug.exe`. The installer is built with [Forge](https://github.com/fezcode/Forge)
by `installer.ps1`; see [AGENTS.md](AGENTS.md) for the release flow.

## Not included yet

MDI child windows, moving and resizing from the keyboard alone, and switching windows with the wheel.

## License

MIT. See [LICENSE.txt](LICENSE.txt).

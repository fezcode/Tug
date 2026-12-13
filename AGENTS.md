# Tug working and release flows

Tug is a Windows tray utility in Rust (`windows-sys`, no other runtime): hold Alt
and drag anywhere in a window to move or resize it. It replaces AltDrag/AltSnap,
and its reason to exist is that it must not stop working. It ships as one exe,
installed with Forge (the sibling `../Forge` project).

## Layout

- `src/geom.rs` - pure geometry: snapping, screen zones, resize maths. No Win32. Unit tested.
- `src/config.rs` - settings types, parsing, and `render` (the commented settings.toml). Unit tested.
- `src/hook.rs` - the low-level keyboard and mouse hooks and the swallow/pass state machine.
- `src/worker.rs` - everything that touches other programs' windows.
- `src/ui.rs` - UI thread: hidden main window, tray, zone preview, cursor sheet, size label, watchdog.
- `src/settings.rs` - the settings window (native controls, sidebar pages, "How it works").
- `src/autostart.rs` - the elevated logon task (and the legacy Run value).
- `src/win.rs` - thin Win32 helpers. `src/log.rs` - the log file.
- `build.rs` - draws the icons and embeds them with the manifest.

## Rules that keep it reliable

These are the product. Do not trade them away for convenience.

- **The hook thread never waits.** `hook.rs` may read window facts and send a command
  to the worker; it must not move a window, send a message to another process, take a
  lock that the worker holds while calling into another process, or sleep. Windows
  removes a slow low-level hook silently.
- **Every swallowed press has its release swallowed** (`State::swallowed`).
- **The modifier is read with `GetAsyncKeyState` at click time**, never tracked from key
  events. Mouse buttons cannot be read that way: a swallowed press never reaches the
  async key state.
- **Drag moves are synchronous `SetWindowPos`** (posted only when `IsHungAppWindow`).
  Posting every move and "waiting" with a sent message was tried and lags badly: sent
  messages overtake posted ones, so nothing throttles.
- **The Alt/Win menu is suppressed at key release**: the release is swallowed and
  replaced by `vkE8 down, vkE8 up, key up` in one `SendInput`. Masking only when the
  drag starts is not enough, because the focused window changes during the drag.
- **The cursor sheet** (`TugCursor`, a near-invisible window over the whole desktop) is
  the only way to change the pointer over another program's window. It must only be up
  during a drag; it hides itself if it ever receives a button press.
- Tug's own input carries `hook::MAGIC` in `dwExtraInfo` and is passed through untouched.
- Geometry uses the DWM extended frame (visible frame), not `GetWindowRect`.

## Tug runs as administrator

A non-elevated process gets no input while an elevated window is under the pointer.
`main` relaunches itself with `runas` when not elevated. "Start with Windows" is an
elevated logon task written from XML (`autostart.rs`), because the `schtasks` defaults
stop a task after 72 hours and refuse to start it on battery. The installer targets
Program Files so that only an administrator can replace the exe that the task runs.

`--quit`, `--reload` and `--settings` reach the elevated instance from an ordinary
prompt (`ChangeWindowMessageFilterEx`). `Stop-Process` from an ordinary prompt cannot.

## Verifying without touching the desktop

Never drive the user's mouse or keyboard to test Tug.

- `cargo test` - geometry and settings.
- `tug --diag` - monitors, windows, visible frames, whether the hooks install.
- `tug --shot <page 0-4> <file.bmp>` - renders a settings page off screen through the
  compositor (real controls, nothing visible). The README screenshots in `docs/images`
  come from this: crop 8 px off the left, right and bottom and save as PNG.
- Real drags, the Alt menu, the pointer and the size label can only be confirmed by the
  user. Say so instead of claiming them.

## Settings

`%APPDATA%\fezcode\Tug\settings.toml`, like every fezcode desktop app; the log is
`tug.log` beside it. `config::render` writes the file with its comments and must
round-trip (`saved_settings_read_back_identically`). A new setting needs: the struct
field and default, a line in `render`, a control in `settings.rs` (`build`, `load_form`,
`read_form`), and a sentence in the `HELP` text if the user can see it.

## Icons

`build.rs` draws the icons into `OUT_DIR`. `assets/Tug.ico` (the installer icon) and
`docs/images/icon.png` are copies: refresh them if the drawing changes.

## Commit messages

Use a normal commit title and body, with no co-author line. For multiline messages
write a temporary UTF-8 file and use `git commit -F <file>`.

## Version source of truth

`Cargo.toml` `[package] version` is the single source of truth. `version.ps1`
reports, bumps and keeps `Cargo.lock` and `forge.toml` in step:

```powershell
.\version.ps1                  # report every location + consistency
.\version.ps1 -RequireBuild    # also check the built dist/win-x64 binary
.\version.ps1 -Bump patch
.\version.ps1 -Set 0.2.0
```

## RELEASE workflow

Only an explicit request to **RELEASE** triggers this. Ordinary fixes and builds do
not imply a version bump, commit, push, tag, or GitHub release.

1. `.\version.ps1 -Bump patch` (or `-Set x.y.z`).
2. `.\installer.ps1` runs the tests, builds `dist/win-x64`, checks the built binary's
   version (`version.ps1 -RequireBuild`), validates `forge.toml` and writes
   `dist/installer/Tug-Setup-<version>.exe`. Needs `../Forge/build/forge.exe`.
3. Commit, tag `vX.Y.Z`, push, and
   `gh release create vX.Y.Z dist/installer/Tug-Setup-X.Y.Z.exe --title "Tug vX.Y.Z" --notes-file <file>`.

The installer is the only release asset: no ZIP, no checksum file.

## Build maintenance

- `build.ps1` asks a running Tug to quit (`tug --quit`) before building, because the
  linker cannot replace a running exe. That stops the installed Tug too; start it again.
- Never clean all of `dist`; `build.ps1` only replaces `dist/<rid>`.
- `LICENSE.txt` reaches the install folder through the `dist/win-x64` payload, not a
  `[[files]]` entry: Forge drops a `[[files]]` source that is also a licence step's file.
- Installer hooks: `before_install --quit` (upgrade), `before_uninstall --quit` and
  `--autostart off`. The installer must never turn "Start with Windows" on: that is
  decided only in the settings window (the user asked for this on 2026-12-13).
- Keep the Forge ID `com.fezcode.tug` stable.

# DisplaySwitch

Small, portable Windows app for switching between display profiles, e.g. “monitor only” and
“TV only”. A profile defines which displays are active, which of them is the primary display, and
their resolution, refresh rate and orientation. Displays that are not needed are switched off.

- Two exe files of about 420 KB (tray app) and 350 KB (command line), no installation and no
  runtime required (Windows 10/11, x64).
- The tray app only needs a few MB of memory when idle.
- All settings are stored in `displayswitch.json` **next to the exe**. You can copy the folder to
  a USB stick or another computer.

## Usage

1. Set up your displays in Windows the way you want them, e.g. with Win+P → “PC screen only”
   or in Settings → Display.
2. Start `displayswitch.exe`. Its icon appears in the notification area of the taskbar.
   Right-click → **“Save as profile…”** and enter a name (e.g. “Monitor”).
3. Repeat this for every other setup (e.g. “TV”).

After that there are four ways to switch:

| Method | How |
|---|---|
| Tray menu | Right-click → choose a profile; the active profile has a check mark |
| Left-click on the icon | switches to the next profile |
| Hotkey | `Ctrl+Alt+Shift+1`, `…+2` etc. by default (in the order of the profiles) – also works blind when the active display shows nothing |
| Command line | see below |

Other menu items:
- **Settings…** opens a window:
  - name, hotkey, order and primary display of each profile; profiles are also deleted here,
  - resolution, refresh rate and orientation of each display in a profile,
  - in general, the “Keep?” prompt and autostart.

  To set a hotkey, simply press the combination in the input field. The field does not support the
  Win key: enter hotkeys with `Win` in the JSON file only (they are kept as long as you do not
  change them in the window).

  Nothing is written until you click “Save”. Changed display settings take effect the next time you
  switch to the profile. Windows only reports all resolutions of a display while it is active; for
  one that is switched off, only the saved and the recommended resolution are available. For the
  full list, first switch to a profile that uses the display. Before trying daring modes, it is
  best to turn on the prompt.
  The hotkeys do not respond while the window is open. “Open JSON file” takes you to the file
  itself; if the file is invalid, it opens right away.
  “Start with Windows” creates an entry under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
  This is the only registry access of the app.

When you point at the icon, a tooltip shows the active profile with its hotkey and displays, and
the other profiles with their hotkeys.

## Command line

```powershell
displayswitch-cli.exe TV            # apply a profile (same as: apply TV)
displayswitch-cli.exe save Monitor  # save the current configuration as a profile
displayswitch-cli.exe list          # show the profiles
displayswitch-cli.exe info          # show the detected displays (troubleshooting)
```

Exit code: `0` success, `1` error, `2` invalid usage or unknown profile.

Profile names are not case-sensitive, but this only applies to the letters A–Z (“tv” = “TV”, but
“ä” ≠ “Ä”). A profile named like a command (`info`, `list`, `save`, `help`) can only be reached
with `apply <name>`.

`displayswitch.exe TV` switches silently, which makes it suitable for shortcuts and the Stream Deck.
Errors are shown as a message. This exe has no console window and therefore does not set an exit
code in PowerShell or cmd. Use `displayswitch-cli.exe` for scripts.

## Configuration file

Everything except hotkeys with `Win` can also be set in the “Settings” window.
Changes to the file take effect as soon as it is saved.

```json
{
  "confirm_revert_seconds": 0,
  "profiles": [
    { "name": "Monitor", "hotkey": "Ctrl+Alt+Shift+1", "displays": [ … ] },
    { "name": "TV",      "hotkey": "Ctrl+Alt+Shift+2", "displays": [ … ] }
  ]
}
```

- `hotkey`: a combination of `Ctrl`, `Alt`, `Shift`, `Win` and one key (`0`–`9`, `A`–`Z`,
  `F1`–`F24`, `Num0`–`Num9`, `Home`, `End`, `Insert`, `Delete`, `PageUp`, `PageDown`, `Left`,
  `Right`, `Up`, `Down`, `Space`, `Pause`). If the field is missing or empty, the profile has no
  hotkey.
  It is better to avoid `Ctrl+Alt+digit`: this equals AltGr and would intercept characters such as
  `² ³ { [ ] }` on German and many other European keyboards.
- `confirm_revert_seconds`: if this is greater than 0, the app asks “Keep?” after switching and
  reverts after this time if there is no answer. The default is `0` (off).
  `displayswitch-cli.exe` never asks, so that scripts do not hang.
- `displays` is written by “Save” and does not have to be edited by hand. After changing the
  resolution or refresh rate in the window, `signal` is missing there: Windows then determines the
  exact timing when switching.

## How it works

The app uses the Windows CCD API (`QueryDisplayConfig` / `SetDisplayConfig`), the same interface as
Win+P.

- **Recognizing displays:** The identifier of the graphics card (LUID) changes on every restart and
  is therefore not saved. When switching, the app recognizes each display in this order:
  1. by its device path,
  2. by EDID (manufacturer/product) and connector,
  3. by EDID alone, but only if that is unambiguous.

  It then fills in the current LUID.
- **Display switched off:** If a display of the profile is missing, the app changes nothing and
  reports “… not found – is it connected and switched on?”.
- **Unsuitable resolution:** If the saved resolution no longer fits (e.g. after a driver change),
  the app switches anyway and lets Windows choose resolution and position.
- **DPI scaling and HDR** are not part of the profile. Windows remembers both for each display
  anyway.

## Building

Requirements: Rust (`stable-x86_64-pc-windows-msvc`) and the Visual Studio Build Tools with the
“Desktop development with C++” workload.

```powershell
cargo test
cargo build --release   # → target\release\displayswitch.exe and displayswitch-cli.exe
```

The exe files are built with a static C runtime (`.cargo/config.toml`), so they do not need the
VC++ Redistributable. The icon is created by `tools/make-icon.ps1`.

### CI and releases

On every push, GitHub Actions (`.github/workflows/ci.yml`) runs Clippy (warnings count as errors),
the tests and a release build on `windows-latest`. Both exe files are then available as an artifact
of the workflow run.

For a release, increase the version in `Cargo.toml`, commit, and push a matching tag:

```powershell
git tag v0.2.0
git push origin v0.2.0
```

The workflow then creates a GitHub release with `displayswitch.exe` and `displayswitch-cli.exe`.
If the release and its tag were already created on the GitHub page, it only attaches the files and
leaves the description alone.
If the tag does not match the version in `Cargo.toml`, it stops.

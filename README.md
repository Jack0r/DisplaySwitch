# DisplaySwitch

[![CI](https://github.com/Jack0r/DisplaySwitch/actions/workflows/ci.yml/badge.svg?branch=master)](https://github.com/Jack0r/DisplaySwitch/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/Jack0r/DisplaySwitch)](https://github.com/Jack0r/DisplaySwitch/releases/latest)
[![License: GPL-3.0](https://img.shields.io/github/license/Jack0r/DisplaySwitch)](LICENSE)

Small, portable Windows app for switching between display profiles, e.g. “monitor only” and
“TV only”. A profile defines which displays are active, which of them is the primary display, and
their resolution, refresh rate and orientation. Displays that are not needed are switched off.

- Two exe files of about 520 KB (tray app) and 350 KB (command line), no installation and no
  runtime required (Windows 10/11, x64).
- The tray app only needs a few MB of memory when idle.
- All settings are stored in `displayswitch.json` **next to the exe**. You can copy the folder to
  a USB stick or another computer.

## Download

Get `displayswitch.exe` from the
[latest release](https://github.com/Jack0r/DisplaySwitch/releases/latest) and put it in a folder of
your choice where you can write files. `displayswitch-cli.exe` is only needed for scripts.

The exe files are not signed, so Windows SmartScreen may show a warning the first time you start
them: “More info” → “Run anyway”. The release page shows the SHA-256 checksum of each file, which you
can compare with `Get-FileHash displayswitch.exe`.

Releases after 0.4.1 also have a signed
[attestation](https://github.com/Jack0r/DisplaySwitch/attestations). It proves that GitHub Actions
built the exe files from the source code in this repository. To check it, use the
[GitHub CLI](https://cli.github.com/) (sign in once with `gh auth login`):

```powershell
gh attestation verify displayswitch.exe --repo Jack0r/DisplaySwitch
```

The attestation does not affect the SmartScreen warning.

To remove the app, turn off “Start with Windows” in the settings, exit it and delete the folder.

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
  - in general, the “Keep?” prompt, autostart and the daily look for updates,
  - at the bottom, the version and the license of the app.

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

- **Check for updates** looks for a newer version right away, see [Updates](#updates).

When you point at the icon, a tooltip shows the active profile with its hotkey and displays, and
the other profiles with their hotkeys.

## Updates

Once a day the tray app asks GitHub for the latest release. If there is a newer version, it shows a
notification; a click on it or on “Update to …” in the menu offers to install it. After you confirm,
the app downloads the new `displayswitch.exe` (and `displayswitch-cli.exe`, if it is in the same
folder), verifies the SHA-256 checksum reported by GitHub, replaces the files and restarts. If
something goes wrong, the old version stays. The folder must be writable for this.

Nothing but the request itself (with the version of the app) is sent to GitHub. To turn the daily
check off, clear “Look for updates every day” in the settings.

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
  "check_for_updates": true,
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
- `check_for_updates`: look for a new version once a day. The default is `true`.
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

On every push and for pull requests from forks, GitHub Actions (`.github/workflows/ci.yml`) runs
Clippy (warnings count as errors), the tests and a release build on `windows-latest`. Both exe files
are then available as an artifact of the workflow run.

For a release:

1. Increase the version in `Cargo.toml`, `Cargo.lock`, `resources/app.rc` and
   `resources/app.manifest`, update `CHANGELOG.md` and merge to `master`.
2. Under Actions → CI → “Run workflow”, start the workflow on `master`. It creates a draft release
   for this version with both exe files attached and the section from `CHANGELOG.md` as its
   description, and attests the origin of the exe files.
3. Check the description of the draft and publish it. This also creates the tag.

## License

Copyright © 2026 Robin Hielscher

DisplaySwitch is free software under the [GNU General Public License v3.0](LICENSE)
(GPL-3.0-only). It comes without any warranty. The licenses of the libraries it contains are in
[THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).

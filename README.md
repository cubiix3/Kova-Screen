<div align="center">

<img src="assets/icon.png" alt="" width="96" height="96">

# Kova Screen

**Fast, minimal screen capture for Windows.**<br>
Screenshots, GIF and MP4 recording, clipboard integration and optional upload,
without the feature sprawl.

[![CI](https://github.com/cubiix3/Kova-Screen/actions/workflows/ci.yml/badge.svg)](https://github.com/cubiix3/Kova-Screen/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/cubiix3/Kova-Screen?color=86d5f4)](https://github.com/cubiix3/Kova-Screen/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/cubiix3/Kova-Screen/total?color=86d5f4)](https://github.com/cubiix3/Kova-Screen/releases)
[![Platform](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-86d5f4)](#install)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-86d5f4)](#license)

[**Download**](https://github.com/cubiix3/Kova-Screen/releases/latest) ·
[Features](#features) ·
[Hotkeys](#hotkeys) ·
[Privacy](#privacy) ·
[Build from source](#build-from-source) ·
[Changelog](CHANGELOG.md)

</div>

---

```
Hotkey  →  select  →  capture  →  save  →  clipboard  →  (optional) upload
```

Press a key, drag a rectangle, paste the result. Kova Screen lives in the tray,
starts nothing until you ask for it, and has no image editor, no OCR, no
account and no cloud. It takes screenshots, quickly.

Part of the Kova family, alongside [Kova Image](https://github.com/cubiix3/Kova-Image).

| Dark | Light |
| --- | --- |
| ![Screenshot settings in the dark theme](Docs/images/settings.png) | ![History in the light theme](Docs/images/history.png) |

## Why Kova Screen

- **One native program.** 2.5 MB, written in [Blood](https://github.com/anomalyco/blood) on
  Win32, Direct3D and Media Foundation. No web view, no runtime to install.
- **Exact pixels.** Per-Monitor DPI V2 and physical-pixel capture, mixed scaling
  included. What you release on is what lands in the file.
- **Separate results.** A locked clipboard or a failed upload never reads as a
  failed screenshot. You get *"Screenshot saved / Upload failed"*.
- **Light at idle.** About 10 MB of memory and no measurable CPU time in the
  tray. There is no capture session, GPU device or polling loop until you press
  a key. The [measurements](Docs/PERFORMANCE.md) are in the repository.
- **Offline by default.** No telemetry, no update check, no account. Upload is
  off until you turn it on.

## Features

### Screenshots

| Mode | What you get |
| --- | --- |
| **Region** | Drag a rectangle on the frozen desktop. |
| **Window** | Click a window in the selector, or press <kbd>Shift</kbd>+<kbd>Print Screen</kbd> for the foreground window. Uses Windows Graphics Capture, so covered and GPU-accelerated windows come out correct. |
| **Fullscreen** | The display under the pointer. |
| **All displays** | Every display as one image. |
| **Repeat** | The rectangle you dragged last time, captured again. |

PNG by default, or JPEG or lossless WebP. The pointer, a shutter delay and a
shutter sound are optional.

### The selector

Region screenshots and both recordings open the same selector, with a
magnifier that follows the pointer.

| Input | Does |
| --- | --- |
| Drag | Choose a rectangle; the size is shown while you drag |
| Click | Capture the window under the pointer |
| <kbd>Enter</kbd> | Capture the display under the pointer |
| <kbd>Space</kbd> | Repeat the previous rectangle |
| Arrow keys | Nudge the corner; with <kbd>Shift</kbd>, ten pixels |
| <kbd>C</kbd> | Copy the HEX color under the pointer in the frozen screenshot selector |
| <kbd>Esc</kbd> or right-click | Cancel |

For a still image the desktop is frozen first, so the file matches what you
selected. A recording only needs the target, so its selector does not copy the
desktop.

For a recording, releasing a dragged rectangle leaves it selected. Drag its
interior to move it, drag an edge or corner to resize it, or use the arrow keys
to move it by one pixel (ten with Shift). Press Enter to start recording.
Screenshots still capture immediately on release.

### Recording

- **MP4**: H.264 through Media Foundation at 30 or 60 FPS. Software encoding
  by default; hardware encoding is optional and marked experimental.
- **GIF**: 10, 15, 20 or 30 FPS, streamed straight to the file, with no
  temporary frame folder. Wide GIFs are scaled down (1280 px by default) and a
  size budget stops runaway files.
- Record a region, a window (followed as it moves) or a whole display, with an
  optional countdown. A region that spans two displays records the one that
  shows most of it.
- A small overlay shows the elapsed time, **Pause** and **Stop**, and is kept
  out of the recording itself.

MP4 recordings are video-only. GIFs have no audio either.

### After the capture

- **Saved** under `Pictures\Kova Screen` or a folder you choose, with a
  filename template and no collisions.
- **Copied** to the clipboard as DIBv5 and PNG, so it pastes into Paint, Word,
  browsers, Discord and Slack. Optionally the file itself is offered too, for
  apps that accept file drops.
- **Uploaded**, if you enable it, to [vgy.me](https://vgy.me) (screenshots and
  GIFs; vgy.me does not accept MP4), with the link copied for you if you like.
- **History** shows everything as a grid or list with search, sorting and a
  type filter. Open, reveal, copy as image, file or path, rename, pin, upload,
  or move to the Recycle Bin.
- **Pin** a screenshot to keep it as a movable reference above other windows.
  Zoom with the wheel, change the opacity, copy with Ctrl+C, close with Esc.

The interface follows the Dark, Light or System theme and is available in
English and German.

### Displays

Mixed-scale setups work: a selection dragged across two displays, or into the
gap between mismatched ones, is clamped to what is really on screen. HDR
displays are saved in SDR, and the notice tells you when that happened.

## Hotkeys

| Action | Default |
| --- | --- |
| Region screenshot | <kbd>Print Screen</kbd> |
| Fullscreen screenshot | <kbd>Ctrl</kbd>+<kbd>Print Screen</kbd> |
| Window screenshot | <kbd>Shift</kbd>+<kbd>Print Screen</kbd> |
| All displays | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Print Screen</kbd> |
| Repeat last region | <kbd>Alt</kbd>+<kbd>Print Screen</kbd> |
| Record MP4 | <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>R</kbd> |
| Record GIF | <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>G</kbd> |
| Stop recording | <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>S</kbd> |
| Pause, History, Settings | not assigned |

Every binding can be changed in Settings. Two actions on the same shortcut are
refused, however the modifiers are written, and if another application already
owns a combination, Settings names it instead of the hotkey silently doing
nothing.

<kbd>Print Screen</kbd> is the default region shortcut. If Windows is set to
open Snipping Tool when you press Print Screen, Kova Screen turns that per-user
setting off when it registers the key, so the key reaches Kova Screen instead.

## Install

> [!NOTE]
> This page describes version 1.0.0, which is not released yet. The latest release is still 0.1.4.
> To use 1.0.0 now, [build it from source](#build-from-source).

1. Download `Kova-Screen_<version>_x64-setup.exe` from the
   [latest release](https://github.com/cubiix3/Kova-Screen/releases/latest).
2. Run it. It installs per user, so no administrator rights are needed.
3. Press <kbd>Print Screen</kbd>.

It uninstalls cleanly through **Settings › Apps**. Prefer not to install? The
release also has a **portable ZIP** that runs from any folder.

**Requirements:** 64-bit Windows 10 1903 or newer, or Windows 11, and a processor
with AVX2 (Intel since 2013, AMD since 2015). It is tested on Windows 11. Windows N
editions need the Media Feature Pack for MP4.

Updating from 0.1 keeps your settings, history, captures and shortcuts. Exit the
old version from its tray icon first.

<details>
<summary>Verify a download</summary>

Compare the hash with `SHA256SUMS.txt` on the release page:

```powershell
Get-FileHash .\Kova-Screen_*_x64-setup.exe -Algorithm SHA256
```

For unattended setups, `/S` installs silently and `/D=C:\Folder` picks the folder.

</details>

## Privacy

- **No network by default.** No telemetry, analytics, update check or account.
  The only request the app can make is an upload you turned on.
- **Your upload key stays in Windows Credential Manager.** Settings can save it
  and ask whether one exists, but nothing can read it back out, and it never
  appears in an error message. The app writes no log.
- **Deletion links are secrets.** They are stored locally so you can revoke an
  upload later, and are never shown.
- **About › Releases** opens GitHub in your browser. That request is your
  browser's, not the app's.

## Build from source

You need 64-bit Windows, PowerShell 7 and the MSVC libraries with a Windows SDK
from Visual Studio's *Desktop development with C++* workload. The pinned Blood
compiler and LLVM are downloaded into `.toolchain/` and checked by hash.

```powershell
git clone https://github.com/cubiix3/Kova-Screen
cd Kova-Screen
./scripts/setup.ps1            # once
./scripts/build.ps1            # build/KovaScreen.exe
./scripts/build.ps1 -Test      # with the tests CI runs
./scripts/build.ps1 -Package   # setup, portable ZIP and checksums in build/dist
```

[Architecture](Docs/ARCHITECTURE.md) explains how the parts fit together,
[Features and tests](Docs/FEATURES.md) what is checked and how.

## Roadmap

Being considered, in no committed order:

- Another upload provider that accepts MP4
- Scrolling capture

**Out of scope, on purpose:** an image editor, OCR, cloud sync, accounts, a
plugin system, a video editor and AI features. Kova Screen stays a capture
tool.

## Contributing

Issues and pull requests are welcome; start with
[CONTRIBUTING.md](CONTRIBUTING.md). Security reports go through
[SECURITY.md](SECURITY.md).

## License

Licensed under either the [Apache License 2.0](LICENSE-APACHE) or the
[MIT license](LICENSE-MIT), at your option, like the rest of the Kova family.
Third-party licenses are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

Flameshot and ShareX were a functional inspiration. No code from either is used
here.

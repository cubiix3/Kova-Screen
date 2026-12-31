# Architecture

One process, one executable. The main thread owns all windows; workers exist only while there is work.

```
src/core      geometry, selection, state machine, file names, hotkeys, settings, language
src/media     PNG/JPEG/WebP through Blood's image package, own GIF encoder, pixel operations
src/net       vgy.me request and reply, WinHTTP
src/platform  screen (GDI), gpu (Windows Graphics Capture), mp4 (Media Foundation), clipboard,
              files, history (winsqlite3), tray, shell and registry, Explorer thumbnails
src/win       Win32 declarations, windows, drawing
src/ui        theme, controls, selector, recording bar, status card, pin, settings pages, history
src/app       main window, capture, recording and upload workers
src/setup     installing and removing
```

## Flow of a capture

1. A hotkey, the tray menu or a button posts `ACTION` to the hidden main window (`KovaMain`).
2. `core/machine.blood` decides whether the action is allowed in the current phase.
3. The screen is copied with GDI, one thread per display, and one selector window per display shows the frozen copy.
   A window is captured through Windows Graphics Capture, so covered and GPU-drawn windows are complete.
4. The selection goes to a worker, which encodes the file, fills the clipboard and writes the history row.
5. The worker posts its result. The main thread shows the status card and starts an upload if one is wanted.

Saving, clipboard, history and upload fail independently. Each failure is a line in the notice, and the
capture counts as done once its file exists.

## Recording

A thread takes a frame per tick from the graphics card, waits on a high-resolution timer in between, and
hands it to the encoder. Ticks missed while the encoder is busy are skipped, so the timing stays right. The
bar is a separate window that Windows leaves out of captures. GIF colors come from a palette per frame;
unchanged pixels are transparent.

## Interface

GDI draws text and shapes on a memory surface that is copied to the window once. Buttons and fields are
standard Windows controls with their own look, so keyboard and screen readers work. The window and its pages
exist only while they are open; afterwards the memory goes back to Windows. Animation timers run only until
the target is reached.

## State and messages

Each window keeps its state in a box and takes it out for the duration of one message. A message that
arrives meanwhile is answered by `while_busy`, or posted again when it carries a result. Menus and dialogs
run their own message loop, so the state is put back before they open.

## Data

`%APPDATA%\Kova Screen` holds `settings.json` and `history.db` in the format of version 0.1. Settings are
replaced atomically; a damaged file is kept as `settings.damaged.json`. The upload key is in Credential
Manager as `KovaScreen:vgy.me`. `--data-dir <folder>` starts a separate instance with its own data, key name
and autostart entry.

## Setup

The setup is the app with the license files appended (`src/setup/payload.blood`). A program that finds the
marker at its own end installs itself; `--uninstall` removes it through a copy in the temporary folder. That
copy (2.5 MB) stays there until Windows cleans up.

## Limits of Blood 0.0.28 that shaped the code

- It has no Windows interface package that fits, so all windows use Win32 directly.
- COM is called through method tables by slot number (`kova.win.Com`). The numbers come from the Windows headers.
- Closures that capture values cannot be stored, so callbacks exist only for the duration of a call.
- Its TLS is marked unaudited by its authors; uploads use WinHTTP.
- Linker options are limited to an allowed list. System libraries are therefore loaded late and
  `SetDefaultDllDirectories` runs first.

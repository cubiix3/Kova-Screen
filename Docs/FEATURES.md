# Features and tests

**U** is a test in `src/**/*_tests.blood` (`scripts/build.ps1 -Test`). **A** was tried in the running release
build on 2026-12-31 on Windows 11, with a separate data folder and synthetic windows, driven from outside
through window messages and the mouse. The scripts for A are not part of the repository.

| Area | What has to work | Checked |
| --- | --- | --- |
| Region | Pixel-exact file, any drag direction, negative coordinates, across displays with 100 % and 150 %, stops at the desktop edge | U, A: 24 of 24 identical |
| Selector | Magnifier, HEX color with C, Enter, Space, arrows, Shift, Esc, right click, click on a window | U, A |
| Window | Covered window is complete | A |
| Display, all displays, repeat | Right size and content | A |
| Delay, sound, pointer | Follow the settings | A (sound: call only) |
| HDR display | Saved as SDR with a notice | not tried, no HDR display active |
| PNG, WebP, JPEG | Lossless formats exact, JPEG quality | A |
| File names | Template, forbidden characters, device names, length, collisions | U, A |
| Errors while saving | Folder missing or read-only, locked clipboard keeps the file | A |
| Clipboard | Image, PNG, file, path | A |
| MP4 | 30 and 60 FPS, region, window that moves, resizes or closes, display, pause, countdown, time limit, exit while recording | U, A |
| Bar | Not in the recording; stop and pause act once | A |
| GIF | Palette, transparency, timing, scaling, size limit | U, A |
| Recording region | Move, resize, keyboard, even sizes; two displays record the larger part | U, A |
| State machine | Every reachable state keeps thread and phase in step, no deadlock | U (model check with Blood's `verify`) |
| Hotkeys | Parsing, aliases, conflicts, change, remove, taken by another program | U, A |
| Tray, single instance | Menu, click action, a second start opens the first | A |
| Settings | Files of 0.1.4, missing and unknown keys, damaged file, limits, atomic save, every control | U, A |
| Theme and language | Dark, light, system; changed while open; German, English | A |
| History | 10,000 entries, search, sorting, filter, selection, rename, Recycle Bin, missing files, database of 0.1 | A |
| Pin | Exact pixels, zoom, opacity, copy, Esc | A |
| Upload | Request body, replies, refused hosts and files; errors never contain the key | U, A against a local server |
| Upload to vgy.me | Real transfer | not tried, to avoid publishing anything |
| Upload key | Saved, replaced, removed; in no file | A |
| Autostart | Entry added, removed, follows the program path | A |
| Resources | 20 windows opened and closed without handle growth; no CPU time in the tray | A |
| Setup | Install, update while the app runs, file in use, uninstall, foreign files stay, window and `/S` | U, A |
| Windows 10 | | not tried |

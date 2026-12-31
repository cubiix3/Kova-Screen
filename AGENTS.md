# Kova Screen project instructions

Kova Screen is an independent Windows capture application written in Blood.
This repository owns screenshots, GIF/MP4 recording, clipboard integration and optional upload.
Parent-directory viewer instructions do not apply to this capture project.

## Context and paths

- `README.md`, `CONTRIBUTING.md`, `SECURITY.md`: scope, checks and safety requirements.
- `Docs/ARCHITECTURE.md`: modules, threads and window messages. `Docs/FEATURES.md`: what is tested and how.
- `src/core`: logic without Windows calls. `src/media`: encoders. `src/platform`, `src/net`: Windows services.
  `src/win`, `src/ui`: drawing, windows and pages. `src/app`: main window, workers. `src/setup`: installer.
- `scripts/setup.ps1` pins the compiler; `scripts/build.ps1` checks, tests, builds and packages.

## Architecture and safety

- Priority order: capture speed, stability, resource use, simple operation, Windows integration, then styling.
- App code is Blood only. No web view, no second runtime, no dependency for a few lines.
- Blood changes quickly: look functions up with `blood show`, `blood map --sig` and `blood guide`; do not guess.
- Preserve physical-pixel capture and Per-Monitor-DPI-V2 handling, including mixed-scale monitors.
- Keep the capture overlay excluded from its recording. GIF frames stream to the file without a temporary frame directory.
- No timer, thread or GPU device while the app is idle.
- Window state is taken from its box for one message. Menus, dialogs and message loops must not hold it.
- Every Win32 handle and COM reference is freed on every path, error paths included.
- vgy.me keys and deletion links must never reach logs, error output or a window.
- Keep upload optional. Preserve the documented exclusions such as image editing, OCR and accounts.

## Verification and delivery

- Before pushing: `./scripts/build.ps1 -Test`. It also updates the symbol list in `package.blood`.
- Try changes in the running app with `--data-dir <folder>`; never test with the installed profile or its upload key.
- Test the setup with `/S /D=<folder> /N=<other name>`, so the installed app stays untouched.
- Save and restore the clipboard in tests, and use synthetic windows for pictures.
- Performance numbers go to `Docs/PERFORMANCE.md` with workload and conditions.
- Preserve per-user installation and settings under `%APPDATA%\Kova Screen`.
- No commit, push or release without the owner's approval.

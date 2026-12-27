# Capture improvements, 2026-09-29

Verified the working tree based on `6641cb0` on Windows, using Rust 1.98.1,
Visual Studio 2022 and Node 24.13.0. No WinShotX code or assets were copied.

## Changes

- Native screenshot magnifier displays HEX colors; C copies without closing
  the selector and reports clipboard errors.
- Recording regions can be moved and resized before Enter confirms them.
  Screenshot release remains immediate. Keyboard adjustments survive release,
  and geometry and magnifier sampling stay within their bounds.
- Recent Captures can pin an existing screenshot in a native topmost window,
  with move, Copy, Close, Ctrl+C, Esc and DPI-aware controls.
- Print Screen is released from Windows' optional Snipping Tool shortcut when
  Kova Screen registers the bare key, and `Druck`/`Drucken` are accepted aliases.
- Clipboard operations now own a message-only window. A two-thread probe
  reproduced how `OpenClipboard(NULL)` allowed another thread to close the
  clipboard, producing error 1418. The regression checks exclusive ownership.
- Theme changes affect both webview windows; System follows the OS preference.
  Settings preserve keyboard focus, and history actions wrap in narrow windows.

## Checks

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | Passed |
| `cargo clippy --workspace --all-targets -- -D warnings` | Passed |
| `cargo test --workspace -- --test-threads=1` | 368 passed, 0 failed, 1 explicitly ignored |
| `npm ci` in `ui/` | Passed, audit reported 0 vulnerabilities |
| `npm run lint` and `npm run build` in `ui/` | Passed |
| Browser interaction regressions (`ui/tests/ui.html`) | 8 passed |
| Tauri production build and NSIS bundling | Previously passed; not re-built |

Rust commands used `scripts/cargo-msvc.ps1` to load the MSVC environment.
Per-crate test totals: capture 56, encode 42, history 24, platform 93,
application 61 passed (1 profiler ignored), core 52, upload 40.

Audio support from an earlier draft of this change set was removed completely;
MP4 recordings are video-only again.

Native tests exercised actual window messages, pin rendering pixel readback,
clipboard image/text readback, cancellation, recording confirmation and
clipboard-lock failures.

Browser tests use `ui/tests/ui.html` with Tauri's mock IPC and synthetic data.
They cover theme changes, system preference, focus retention, queued independent
recording settings, failed-save rollback, pin eligibility/history IDs, pin failures,
responsive history layout and theme events reaching an open history window.
Widths 560, 700 and 960 px were checked, including uploaded rows with all actions.
Both light and dark preferences were checked, including a live System change.
Screenshots are in `output/playwright/` (ignored build evidence).

## Delivery and limits

A release binary was built at `target/release/kova-screen.exe` for local
verification and was not published. The NSIS installer was not rebuilt in this
pass, so no installer hash is recorded here. The version remains 0.1.4; these
changes are listed under Unreleased.

The existing interactive resource profiler was not run; no performance improvement
is claimed. A manual mixed-DPI monitor matrix and a long recording were not
verified. Browser IPC mocks do not prove packaged webview-to-backend
communication; Rust tests cover the native paths separately.

## API references

- [Clipboard ownership](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-openclipboard)
- [Window DPI changes](https://learn.microsoft.com/en-us/windows/win32/hidpi/wm-dpichanged)
- [Tauri mock IPC](https://v2.tauri.app/develop/tests/mocking/)
- [CSS system color preference](https://developer.mozilla.org/en-US/docs/Web/CSS/@media/prefers-color-scheme)

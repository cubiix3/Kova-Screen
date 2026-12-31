# Contributing to Kova Screen

Thanks for taking a look. This document covers what you need to build the
project and what a change is expected to look like.

## Scope

Kova Screen is deliberately small. The priority order is:

1. capture speed
2. stability
3. low resource use
4. simple operation
5. good Windows integration
6. the Kova look

A feature that makes the core more complicated is more likely to be declined
than accepted, however well implemented. The README lists what is explicitly out
of scope; please open an issue before building anything in that direction.

## Setup

See [Build from source](README.md#build-from-source). `scripts/build.ps1 -Dev`
makes a debug build with symbols.

Run a build without touching your own settings, history or autostart entry:

```powershell
build/KovaScreen.exe --data-dir C:\Temp\kova-test
```

Each data folder is its own instance with its own upload key. Give the test
profile other hotkeys, because Windows assigns each combination only once.

## Before you push

```powershell
./scripts/build.ps1 -Test
```

It rewrites the list of imported Windows functions in `package.blood`, checks,
tests and builds. CI runs the same script.

## Tests

Tests are expected with a change, and they should fail for a real reason: pin
down behaviour someone could plausibly break. Pure logic lives next to its test
as `name_tests.blood`. Windows, the screen, the clipboard and encoders are tried
in the running app; [Docs/FEATURES.md](Docs/FEATURES.md) lists what to try.
Use synthetic windows for screenshots that go into the repository.

## Code

- Everything is Blood. Windows functions are declared in an `extern service`
  close to where they are used.
- Every handle has one owner that frees it on every path. This app runs for
  days; a leaked GDI object degrades the whole desktop.
- No timers or threads while the app is idle.
- Text the user sees goes through `kova.t(german, english)` and says what to do
  next.
- The vgy.me key and deletion links must not reach an error message or a window.
- Comments give the reason the code cannot show.

## Commits

Small and logically separate, with a subject line in the imperative:

```
feat: add region capture
fix: keep the capture when the clipboard is locked
ci: build the installer on tags
docs: explain the upload failure wording
```

Explain *why* in the body when the reason is not obvious from the diff.

## Reporting bugs

Please include your Windows version and build, your monitor setup (how many, at
which scaling factors), and what you expected instead.

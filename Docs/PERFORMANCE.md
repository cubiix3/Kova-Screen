# Performance

Measured on 2026-12-31 on Windows 11 with a Ryzen 9 9950X3D and an RTX 4080 SUPER. Two displays:
3440 × 1440 at 100 % and 2160 × 3840 at 150 %. All windows showed synthetic pictures. Raw values:
[`ui-validation/performance/final.json`](ui-validation/performance/final.json).

- **0.1**: the Rust and Tauri version 0.1.4 and its libraries.
- **First Blood build**: before the interface redesign.
- **1.0**: the current state.

Times are median / P95 in milliseconds. "–" means it was not measured under comparable conditions.

## App

| | 0.1 | First Blood build | 1.0 |
| --- | ---: | ---: | ---: |
| Program file | 10.8 MB | – | 2.5 MB |
| Installer | 3.6 MB | – | 2.5 MB |
| Start until ready | – | 12.5 | 14.0 / 20.7 |
| Selector visible, both displays | 165.9 / 172.7 | 55 to 69 | 50.2 / 59.7 |
| Mouse move in the selector incl. redraw | – | – | 1.8 / 2.4 |
| File on disk after releasing a region | – | 18.5 | 11.8 / 14.3 |
| Settings open, fully painted | – | 28 to 30 | 31.4 / 40.6 |
| History open, fully painted | – | 38 | 28.0 / 32.1 |
| Page change | – | – | 13.8 / 33.4 |
| CPU time in the tray over 15 s | 0 | 0 | 0 |
| Tray, working set | 14.6 to 31.9 MiB | – | 10.3 MiB |
| Tray after using the windows, working set | 34.4 MiB | about 1 MiB | 0.2 MiB |
| Settings open, working set | 357 MiB with WebView | – | 6.3 MiB |

P99: selector 60.1, region file 14.8, settings 40.7, history 39.1, page change 40.9.

Private memory in the tray is higher than in 0.1 (8.1 instead of 2.5 to 4.6 MiB): Blood reserves its
heap up front. The low working sets after use come from handing memory back to Windows when a window
closes; the private memory then is 13 to 18 MiB.

A program file that has just been installed or built takes about 300 ms for its first start, because
Windows scans it. The history opens as fast with 10,000 entries (60 ms the first time, 21 ms after that).

## Recording 1280 × 720

Eight recordings of two seconds each.

| | 0.1, hardware encoder allowed | 1.0 before | 1.0 |
| --- | ---: | ---: | ---: |
| MP4 30 FPS, working set | 87 to 102 MiB | 331 to 348 MiB | 123 to 183 MiB |
| MP4, private memory | 124 to 134 MiB | 401 to 410 MiB | 196 to 206 MiB |
| MP4, CPU of all cores | 0.92 % | 0.64 % | 0.56 % |
| GIF 15 FPS, working set | 71 to 83 MiB | 149 to 155 MiB | 53 to 122 MiB |
| GIF, private memory | 72 to 116 MiB | 93 to 102 MiB | 79 to 86 MiB |
| GIF, CPU of all cores | 2.49 % | 0.11 % | 0.12 % |
| Working set afterwards | 50.7 MiB | 116 MiB | 0.3 to 3 MiB |

The 0.1 values are from September 2026 with other drivers and screen contents, and its MP4 runs could use the
hardware encoder. 1.0 uses the software encoder by default and needs more memory for MP4 than 0.1 did there;
with the hardware encoder it is 158 to 161 MiB private. Before the change below, Windows started one encoder
thread per core. Four are enough: 3440 × 1440 and 2160 × 3840 at 60 FPS lost no frame, and private memory
for the latter fell from 2,029 to 910 MiB.

## Encoders

Same pictures, median / P95 in ms, and file size in bytes.

| | 0.1 | 1.0 |
| --- | ---: | ---: |
| 1080p interface, PNG | 29.7 / 32.1, 255,249 | 11.2 / 12.1, 232,175 |
| 1080p interface, JPEG 90 | 26.3 / 32.6, 285,001 | 4.8 / 5.0, 284,983 |
| 1080p interface, WebP lossless | 6.1 / 6.4, 236,002 | 3.4 / 3.9, 68,212 |
| 1080p photo, PNG | 400.3 / 408.7, 4,451,793 | 5.8 / 6.9, 3,454,754 |
| 1080p photo, JPEG 90 | 32.7 / 33.7 | 6.1 / 6.3 |
| 1080p photo, WebP lossless | 11.2 / 12.3, 3,829,826 | 7.8 / 8.5, 3,666,308 |
| 3440 × 1440 interface, PNG | 51.4 / 53.2, 369,482 | 24.9 / 26.0, 334,233 |
| 3440 × 1440 interface, JPEG 90 | 56.1 / 58.7 | 10.2 / 10.4 |
| 3440 × 1440 interface, WebP lossless | 11.0 / 12.0, 328,502 | 8.0 / 8.4, 103,330 |
| 720p GIF, per frame | 46.0 / 48.2, 5,782,597 | 4.9 / 5.5, 6,364,907 |

PNG and WebP return the exact pixels. JPEG has the same signal-to-noise ratio in both versions, GIF is 0.7 dB
better at a 10 % larger file.

## Optimizations that came from measuring

- One screen copy and one selector window per display, in parallel: the selector went from 166 to 50 ms.
- Only changed parts of the selector are drawn again: 1.8 ms per mouse move.
- Recording loads the graphics capture library on first use, not at the start.
- At most four threads for the software video encoder.
- Closing a window and finishing a recording return the memory to Windows.

## Known costs

- The first frame of an MP4 takes about 300 ms with the software encoder and 750 ms with the hardware encoder.
- The hardware encoder of the graphics driver keeps about nine handles per recording. The software encoder
  keeps none.

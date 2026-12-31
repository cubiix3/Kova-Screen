# Interface validation

The two reference pictures in [`reference`](reference) were the target for the whole interface. All pictures
here show synthetic content. "-hell" marks the light theme.

| Folder | Content |
| --- | --- |
| `reference` | Target, dark and light |
| `iteration-01`, `iteration-02` | The same page during the work |
| `diffs` | `*_cmp`: target and result side by side. `*_diff`: amplified difference |
| `final/dark`, `final/light` | All pages, history, hotkey editing and conflict, 125/150/200 %, minimum size, maximized, theme switch |
| `final/setup.png` | The six states of the setup window |
| `overlays` | Dropdown, tooltip, selector, magnifier, two displays, recording, notices, pin, tray menu |
| `performance` | Raw values for [PERFORMANCE.md](../PERFORMANCE.md) |

## Comparison with the reference (screenshot page, 125 %)

| | Dark | Light |
| --- | ---: | ---: |
| Structural similarity, first version | 0.838 | 0.836 |
| Structural similarity, final | 0.855 | 0.845 |
| Mean difference of 255 | 9.4 | 9.9 |
| Pixels that differ by more than 32 | 6.0 % | 6.4 % |

Lines and groups are within 0 to 2 pixels of the reference, colors within 1 to 6 levels. What remains is text:
Windows draws it with its own smoothing and slightly thinner than the reference picture.

## Found and corrected

- Spacing, group heights, line positions and the size of the start buttons.
- Colors of switches, borders and the selected navigation entry.
- Title bar buttons and icons drawn like the reference (frame and cloud are own shapes).
- Descenders were cut in the history list; its search field had no room in narrow windows.
- A disabled key field stayed white in the dark theme.
- The button of the status card was cut at its right edge.
- Pause and transparency buttons reacted twice, because a focus notice counted as a click.
- Lines ended before the scroll bar.
- Long folder names were cut in the setup window.

## Renderer

GDI on a memory surface, copied once per paint, with standard Windows controls. It needs no graphics device
while the app is idle, opens in about 30 ms and keeps screen readers working.

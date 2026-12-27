import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { emit } from "@tauri-apps/api/event";
import { mountHistory } from "../src/history";
import { mountSettings } from "../src/settings";
import type { Capture, Settings, SettingsView } from "../src/ipc";

const settings: Settings = {
  general: { launch_with_windows: false, start_minimized: true, notifications: true, theme: "dark" },
  capture: { format: "png", quality: 90, copy_to_clipboard: true, copy_file_to_clipboard: false,
    include_cursor: false, delay_ms: 0, play_sound: false },
  recording: { mp4_fps: 30, gif_fps: 15, quality: "medium", include_cursor: true,
    hardware_encoding: false,
    max_duration_secs: 1800, gif_max_size_mb: 32, gif_max_width: 1280, countdown_secs: 0 },
  upload: { enabled: false, auto_upload_screenshots: false, auto_upload_gifs: false,
    auto_upload_recordings: false, url_kind: "direct-image", copy_url: true,
    copy_recording_path: false, max_upload_mb: 64 },
  storage: { capture_dir: null, filename_template: "Kova_{date}_{time}", history_limit: 500 },
  hotkeys: { region_screenshot: "PrintScreen", fullscreen_screenshot: "Ctrl+PrintScreen",
    window_screenshot: "Shift+PrintScreen", record_mp4: "Ctrl+Shift+R", record_gif: "Ctrl+Shift+G",
    stop_recording: "Ctrl+Shift+S", all_monitors_screenshot: "Ctrl+Alt+PrintScreen",
    repeat_last_region: "Alt+PrintScreen" },
};
let view: SettingsView = { settings, has_user_key: false, hotkey_failures: [],
  capture_dir: "C:\\Captures", version: "test", webp_is_lossless: true };
let rejectSave = false;
let rejectPin = false;
const pinned: number[] = [];
const captures: Capture[] = [
  { id: 42, path: "fixture.png", file_name: "Screenshot.png", kind: "screenshot", created_at: 1700000000,
    size_bytes: 123456, width: 800, height: 600, upload_state: "none", page_url: null,
    direct_url: null, local_exists: true, can_delete_online: false },
];
captures.push({ ...captures[0], id: 43, kind: "video", file_name: "Recording.mp4" });
captures.push({ ...captures[0], id: 44, kind: "gif", file_name: "Animation.gif" });
captures.push({ ...captures[0], id: 45, local_exists: false, file_name: "Missing.png" });
captures.push({ ...captures[0], id: 46, file_name: "Uploaded.png", upload_state: "uploaded",
  page_url: "https://example.invalid/fixture", direct_url: "https://example.invalid/fixture.png",
  can_delete_online: true });

mockWindows("settings");
mockIPC(async (command, payload) => {
  switch (command) {
    case "get_settings": return structuredClone(view);
    case "save_settings": {
      if (rejectSave) throw "The settings file is read-only.";
      view = { ...view, settings: structuredClone((payload as { settings: Settings }).settings) };
      await emit("theme-changed", view.settings.general.theme);
      return structuredClone(view);
    }
    case "get_history": return captures;
    case "pin_capture":
      if (rejectPin) throw "The screenshot no longer exists.";
      pinned.push((payload as { id: number }).id);
      return;
    default: throw new Error(`Unexpected IPC command: ${command}`);
  }
}, { shouldMockEvents: true });
Reflect.get(window, "__TAURI_INTERNALS__").convertFileSrc = () =>
  "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='80' height='60'%3E%3Cpath fill='%2386d5f4' d='M0 0h80v60H0z'/%3E%3C/svg%3E";

const results: { name: string; error?: string }[] = [];
declare global {
  interface Window { kovaUiTests: { done: boolean; results: typeof results; showSettings: () => Promise<void> } }
}
window.kovaUiTests = { done: false, results,
  showSettings: () => mountSettings(document.getElementById("root")!, structuredClone(view)),
};

function assert(condition: unknown, message: string): asserts condition {
  if (!condition) throw new Error(message);
}
async function until(condition: () => boolean): Promise<void> {
  const deadline = performance.now() + 3000;
  while (!condition()) {
    assert(performance.now() < deadline, "UI did not settle within three seconds");
    await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
  }
}
function input(id: string): HTMLInputElement {
  const element = document.getElementById(`field-${id}`);
  assert(element instanceof HTMLInputElement, `Missing input: ${id}`);
  return element;
}
function button(label: string): HTMLButtonElement {
  const element = [...document.querySelectorAll("button")].find((node) => node.textContent === label);
  assert(element, `Missing button: ${label}`);
  return element;
}
async function test(name: string, run: () => Promise<void>): Promise<void> {
  try { await run(); results.push({ name }); }
  catch (error) { results.push({ name, error: String(error) }); }
}

await import("../src/main");
await until(() => Boolean(document.getElementById("field-theme")));

await test("Saved theme changes visible colors and keeps keyboard focus", async () => {
  const theme = document.getElementById("field-theme") as HTMLSelectElement;
  const before = getComputedStyle(document.body).backgroundColor;
  theme.focus();
  theme.value = "light";
  theme.dispatchEvent(new Event("change", { bubbles: true }));
  await until(() => view.settings.general.theme === "light" && document.activeElement !== theme);
  assert(getComputedStyle(document.body).backgroundColor !== before, "Theme did not change colors");
  assert(document.activeElement?.id === "field-theme", "Saving lost keyboard focus");
});

await test("System theme follows the browser preference", async () => {
  const theme = document.getElementById("field-theme") as HTMLSelectElement;
  theme.value = "system";
  theme.dispatchEvent(new Event("change", { bubbles: true }));
  await until(() => view.settings.general.theme === "system" && document.getElementById("field-theme") !== theme);
  assert(getComputedStyle(document.documentElement).colorScheme ===
    (matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark"), "System theme is wrong");
});

await test("Queued recording changes persist independently and retain focus", async () => {
  button("Recording").click();
  input("hardware-encoding").click();
  input("include-cursor").focus();
  input("include-cursor").click();
  await until(() => view.settings.recording.hardware_encoding && !view.settings.recording.include_cursor &&
    input("hardware-encoding").checked && !input("include-cursor").checked);
  assert(document.activeElement?.id === "field-include-cursor", "Recording save lost keyboard focus");
});

await test("Rejected settings changes restore the saved value and explain failure", async () => {
  rejectSave = true;
  const includeCursor = input("include-cursor");
  includeCursor.click();
  await until(() => input("include-cursor") !== includeCursor);
  assert(!input("include-cursor").checked, "Rejected change did not restore the saved value");
  assert(document.getElementById("toast")?.textContent?.includes("read-only"), "Missing save error");
  rejectSave = false;
});

await test("Only existing screenshots can be pinned and IPC receives their history id", async () => {
  await mountHistory(document.getElementById("root")!);
  assert([...document.querySelectorAll("button")].filter((node) => node.textContent === "Pin").length === 2,
    "Pin offered for unsupported or missing files");
  button("Pin").click();
  await until(() => pinned.length === 1);
  assert(pinned[0] === 42, "Pin received the wrong history id");
});

await test("A disappeared screenshot reports its error", async () => {
  rejectPin = true;
  button("Pin").click();
  await until(() => Boolean(document.getElementById("toast")?.textContent?.includes("no longer exists")));
  assert(pinned.length === 1, "Failed pin was reported as successful");
});

await test("History actions leave filenames readable at the minimum window width", async () => {
  for (const meta of document.querySelectorAll(".capture__meta")) {
    assert(meta.getBoundingClientRect().width >= 150, "Actions squeezed the filename out of view");
  }
  for (const action of document.querySelectorAll(".capture__actions button")) {
    assert(action.getBoundingClientRect().right <= innerWidth, "History action overflowed the window");
  }
});

await test("An open history window follows theme changes from Settings", async () => {
  await emit("theme-changed", "dark");
  const dark = getComputedStyle(document.body).backgroundColor;
  await emit("theme-changed", "light");
  assert(document.documentElement.dataset.theme === "light", "History ignored the theme event");
  assert(getComputedStyle(document.body).backgroundColor !== dark, "History colors did not update");
  await emit("theme-changed", "system");
});

window.kovaUiTests.done = true;
document.title = results.some((result) => result.error) ? "FAIL: Kova UI tests" : "PASS: Kova UI tests";
console.log(JSON.stringify(results));

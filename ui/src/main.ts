/**
 * Entry point for both windows.
 *
 * One bundle serves Settings and Recent Captures; the `?view=` parameter the
 * backend puts in the URL decides which mounts. Shipping one document keeps the
 * WebView payload small and means opening the second window costs no extra
 * parse.
 */

import { mountHistory } from "./history";
import { mountSettings } from "./settings";
import { h, render } from "./dom";
import { listen } from "@tauri-apps/api/event";
import { api, describeError } from "./ipc";
import type { Theme } from "./ipc";

const VIEWS = {
  settings: mountSettings,
  history: mountHistory,
} as const;

type ViewName = keyof typeof VIEWS;

function currentView(): ViewName {
  const requested = new URLSearchParams(window.location.search).get("view");
  return requested === "history" ? "history" : "settings";
}

async function main(): Promise<void> {
  const root = document.getElementById("root");
  if (!root) return;

  document.title =
    currentView() === "history"
      ? "Kova Screen — Recent Captures"
      : "Kova Screen — Settings";

  try {
    await listen<Theme>("theme-changed", ({ payload }) => {
      document.documentElement.dataset.theme = payload;
    });
    const settings = await api.getSettings();
    document.documentElement.dataset.theme = settings.settings.general.theme;
    await VIEWS[currentView()](root, settings);
  } catch (error) {
    // A mount failure would otherwise leave a blank window with no explanation.
    console.error(error);
    render(root, h("main", { class: "empty" },
      h("p", {}, describeError(error)),
      h("button", { onClick: () => window.location.reload() }, "Try again"),
    ));
  }
}

// The context menu is a browser affordance; this is an app window.
window.addEventListener("contextmenu", (event) => event.preventDefault());

void main();

// Newer versions of this build, from the fork's releases (backend/src/bridge/update.rs).

import { createStore } from "../lib/store";
import { invoke } from "../tauri";
import { notify } from "./notifications";

export const update = createStore({
  current: "",
  newer: null as string | null,
  busy: null as "checking" | "installing" | null,
  message: "",
});

export async function installUpdate() {
  if (update.get().busy) return;
  update.set({ busy: "installing", message: "Downloading. OBDium will close and reopen." });
  try {
    await invoke("install_update");
  } catch (error) {
    update.set({ busy: null, message: `Update failed: ${String(error)}` });
  }
}

/** `quiet`: the check at startup, which only speaks if there is something new. */
export async function checkForUpdate(quiet = false) {
  if (update.get().busy) return;
  update.set({ busy: "checking", message: "" });
  try {
    update.set({ current: await invoke<string>("app_version") });
    const newer = await invoke<string | null>("check_update");
    update.set({ busy: null, newer, message: newer || quiet ? "" : "This is the latest version." });
    if (newer && quiet) {
      notify({ key: "update", kind: "done", stay: true, text: `Version ${newer} is ready.`, action: { label: "Update", run: () => void installUpdate() } });
    }
  } catch (error) {
    update.set({ busy: null, message: quiet ? "" : `Could not check: ${String(error)}` });
  }
}

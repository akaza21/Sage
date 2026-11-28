// Runs in the debug app's own window (host.html). Tells the dev server this
// window has loaded an app page, so a browser tab may now pair: Tauri admits
// commands only from a window showing one (scripts/devBridgeRun.ts).
void fetch("/__sage/host-ready", {
  method: "POST",
  credentials: "same-origin",
  cache: "no-store",
});

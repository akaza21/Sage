#!/usr/bin/env node
// Builds what the real-backend journeys (playwright.real.config.ts) drive:
// the debug Sage app with the browser bridge, and the fake ACP agent
// (acp-adversarial-fixture) that the journeys register as a custom ACP agent.
//
//   node scripts/build-journey-backend.mjs [--jobs <n>]
//
// One cargo invocation, so the sage library compiles once for both binaries.
// The dev URL is compiled in (tauri::generate_context!), so the build is for
// one UI port: SAGE_UI_PORT, default 1481. The main window stays hidden; the
// journeys run in Playwright's browser, paired through the bridge.
import { spawnSync } from "node:child_process";
import { mkdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { journeyBackendPaths, journeyUiPort } from "./lib/journey-backend.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

function flag(name) {
  const args = process.argv.slice(2);
  const index = args.indexOf(`--${name}`);
  return index === -1 ? undefined : args[index + 1];
}

/** The same config `tauri dev` would pass, plus a hidden main window. */
export function journeyTauriConfig(port) {
  const base = JSON.parse(
    readFileSync(path.join(root, "src-tauri/tauri.conf.json"), "utf8"),
  );
  return {
    build: { devUrl: `http://127.0.0.1:${port}`, beforeDevCommand: "" },
    app: {
      windows: base.app.windows.map((window) =>
        window.label === "main" ? { ...window, visible: false } : window,
      ),
    },
  };
}

function main() {
  const port = journeyUiPort();
  const jobs = flag("jobs");
  if (jobs !== undefined && !/^[1-9]\d{0,2}$/.test(jobs))
    throw new Error("--jobs must be a positive integer");
  // tauri::generate_context! needs the frontend directory to exist.
  mkdirSync(path.join(root, "dist"), { recursive: true });
  const { targetDir } = journeyBackendPaths(root);
  const result = spawnSync(
    "cargo",
    [
      "build",
      "-p",
      "sage",
      "--features",
      "browser-bridge,acp-fixture",
      "--bin",
      "sage",
      "--bin",
      "acp-adversarial-fixture",
      ...(jobs === undefined ? [] : ["-j", jobs]),
    ],
    {
      cwd: root,
      stdio: "inherit",
      env: {
        ...process.env,
        CARGO_TARGET_DIR: targetDir,
        TAURI_CONFIG: JSON.stringify(journeyTauriConfig(port)),
      },
    },
  );
  if (result.error) throw result.error;
  process.exitCode = result.status ?? 1;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) main();

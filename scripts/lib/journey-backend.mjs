// Paths shared by the journey backend build (scripts/build-journey-backend.mjs)
// and the real-backend Playwright suite (playwright.real.config.ts).
import path from "node:path";
import { devStateDirectory } from "./dev-live-state.mjs";

const DEFAULT_PORT = 1481;

/** The UI port the journey build compiles in: SAGE_UI_PORT, else 1481. */
export function journeyUiPort(environment = process.env) {
  const value = environment.SAGE_UI_PORT;
  if (value === undefined) return DEFAULT_PORT;
  const port = Number(value);
  if (!/^[0-9]{1,5}$/u.test(value) || port < 1024 || port > 65535)
    throw new Error(
      "SAGE_UI_PORT must be a decimal integer between 1024 and 65535",
    );
  return port;
}

/**
 * The cargo target (this checkout's own unless CARGO_TARGET_DIR is set), the
 * two binaries, and the journeys' state: a throwaway profile and a temporary
 * git workspace, outside the checkout and private to this user.
 */
export function journeyBackendPaths(checkout, environment = process.env) {
  const targetDir =
    environment.CARGO_TARGET_DIR || path.join(checkout, "target");
  const exe = process.platform === "win32" ? ".exe" : "";
  const { base, directory } = devStateDirectory(checkout, environment);
  const state = path.join(directory, "journeys");
  return {
    targetDir,
    app: path.join(targetDir, "debug", `sage${exe}`),
    fakeAgent: path.join(targetDir, "debug", `acp-adversarial-fixture${exe}`),
    stateBase: base,
    stateParent: directory,
    state,
    profile: path.join(state, "profile"),
    runFile: path.join(state, "profile", "durable", "dev-bridge-run.json"),
    workspace: path.join(state, "workspace"),
  };
}

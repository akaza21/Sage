import { defineConfig } from "@playwright/test";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  journeyBackendPaths,
  journeyUiPort,
} from "./scripts/lib/journey-backend.mjs";

// User journeys against the real debug backend: each test starts the Sage
// app built by scripts/build-journey-backend.mjs on a throwaway profile and
// a temporary git workspace, and pairs this browser with it through the dev
// bridge. The only stand-in is the fake ACP agent at the process edge.
const root = path.dirname(fileURLToPath(import.meta.url));
const port = journeyUiPort();
const baseURL = `http://127.0.0.1:${port}`;
const { runFile } = journeyBackendPaths(root);

export default defineConfig({
  testDir: "./tests/journeys",
  testMatch: "**/*.journey.ts",
  globalSetup: "./tests/journeys/support/globalSetup.ts",
  // One backend at a time: every test owns the profile and the workspace.
  fullyParallel: false,
  workers: 1,
  timeout: 60_000,
  expect: { timeout: 10_000 },
  forbidOnly: Boolean(process.env.CI),
  retries: 0,
  reporter: process.env.CI ? [["line"], ["html", { open: "never" }]] : "line",
  outputDir: "output/journeys",
  use: {
    baseURL,
    browserName: "chromium",
    colorScheme: "dark",
    locale: "en-US",
    viewport: { width: 1380, height: 880 },
    trace: "retain-on-failure",
    screenshot: "only-on-failure",
    video: "off",
  },
  webServer: {
    command: `node node_modules/vite/bin/vite.js --host 127.0.0.1 --port ${port} --strictPort --logLevel warn`,
    url: baseURL,
    env: { SAGE_DEV_BRIDGE_RUN_FILE: runFile },
    reuseExistingServer: false,
    timeout: 120_000,
    stdout: "pipe",
    stderr: "pipe",
  },
});

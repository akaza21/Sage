import { defineConfig } from "@playwright/test";
import { resolveUiPort } from "./scripts/lib/ui-test-port.mjs";

// The chat surface's browser performance budget (CP-24), run by
// `npm run test:budgets` (scripts/chat-performance-budget.node-test.mjs). The
// harness page renders the chat presentation with generated turns and needs
// no backend; the user journeys live in playwright.config.ts.
const port = resolveUiPort();
const baseURL = `http://127.0.0.1:${port}`;

export default defineConfig({
  testDir: "./tests/ui",
  testMatch: "chat-performance.visual.ts",
  fullyParallel: false,
  workers: 1,
  timeout: 30_000,
  expect: { timeout: 5_000 },
  forbidOnly: Boolean(process.env.CI),
  retries: 0,
  reporter: "line",
  outputDir: "output/playwright",
  use: {
    baseURL,
    browserName: "chromium",
    colorScheme: "dark",
    locale: "en-US",
    trace: "off",
    screenshot: "only-on-failure",
    video: "off",
  },
  webServer: {
    command: `node node_modules/vite/bin/vite.js --host 127.0.0.1 --port ${port} --strictPort --logLevel warn`,
    url: `${baseURL}/tests/ui/fixtures/chat-performance.html`,
    reuseExistingServer: false,
    timeout: 120_000,
    stdout: "pipe",
    stderr: "pipe",
  },
});

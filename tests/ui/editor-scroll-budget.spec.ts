import { mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test, type CDPSession, type Page } from "@playwright/test";

declare global {
  interface Window {
    editorPerf: {
      mount: (kind: "ts6k" | "huge") => {
        mountMs: number;
        lines: number;
        bytes: number;
      };
      ready: (kind: "ts6k" | "huge") => boolean;
      scrollState: () => {
        scrollTop: number;
        scrollHeight: number;
        clientHeight: number;
        centerX: number;
        centerY: number;
        domNodes: number;
      } | null;
      nextFrame: () => Promise<number>;
    };
  }
}

async function readPerfMetrics(cdp: CDPSession): Promise<Map<string, number>> {
  const { metrics } = await cdp.send("Performance.getMetrics");
  return new Map(metrics.map((entry) => [entry.name, entry.value]));
}

function p95(values: readonly number[]): number {
  if (values.length === 0) return 0;
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.ceil(sorted.length * 0.95) - 1]!;
}

async function profileWheelScroll(
  page: Page,
  cdp: CDPSession,
  kind: "ts6k" | "huge",
  steps: number,
  deltaY: number,
) {
  const mounted = await page.evaluate((k) => window.editorPerf.mount(k), kind);
  await page.waitForFunction((k) => window.editorPerf.ready(k), kind, {
    timeout: 15_000,
  });
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await page.evaluate(() => window.editorPerf.nextFrame());
  await page.evaluate(() => window.editorPerf.nextFrame());

  const initial = await page.evaluate(() => window.editorPerf.scrollState());
  if (!initial) throw new Error("Missing CodeMirror scroller");
  await page.mouse.move(initial.centerX, initial.centerY);

  // Warm one wheel event before sampling so Chromium's compositor & scroll
  // layer are initialized before the 150-step budget window.
  await page.mouse.wheel(0, 60);
  await page.evaluate(() => window.editorPerf.nextFrame());

  const before = await readPerfMetrics(cdp);
  const startTop = (await page.evaluate(() => window.editorPerf.scrollState()))!
    .scrollTop;
  const stepDurations: number[] = [];

  for (let step = 0; step < steps; step += 1) {
    const t0 = performance.now();
    await page.mouse.wheel(0, deltaY);
    await page.evaluate(() => window.editorPerf.nextFrame());
    stepDurations.push(performance.now() - t0);
  }
  await page.evaluate(() => window.editorPerf.nextFrame());

  const after = await readPerfMetrics(cdp);
  const finalState = (await page.evaluate(() =>
    window.editorPerf.scrollState(),
  ))!;

  const deltaMs = (name: string) =>
    ((after.get(name) ?? 0) - (before.get(name) ?? 0)) * 1000;
  const deltaCount = (name: string) =>
    (after.get(name) ?? 0) - (before.get(name) ?? 0);

  return {
    kind,
    mounted,
    steps,
    scrolledPx: finalState.scrollTop - startTop,
    finalScrollTop: finalState.scrollTop,
    scrollHeight: finalState.scrollHeight,
    domNodes: finalState.domNodes,
    layoutDurationMs: Number(deltaMs("LayoutDuration").toFixed(2)),
    recalcStyleDurationMs: Number(deltaMs("RecalcStyleDuration").toFixed(2)),
    layoutCount: deltaCount("LayoutCount"),
    recalcStyleCount: deltaCount("RecalcStyleCount"),
    stepP95Ms: Number(p95(stepDurations).toFixed(2)),
    stepAvgMs: Number(
      (
        stepDurations.reduce((sum, v) => sum + v, 0) / stepDurations.length
      ).toFixed(2),
    ),
  };
}

test("CodeMirror real Chromium wheel scroll stays under 200ms LayoutDuration over 150 steps (PF-6)", async ({
  page,
}) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 1280, height: 900 });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Performance.enable");

  await page.goto("/tests/ui/fixtures/editor-scroll-performance.html");
  await page.waitForFunction(() => Boolean(window.editorPerf));

  const ts6k = await profileWheelScroll(page, cdp, "ts6k", 150, 320);
  const huge = await profileWheelScroll(page, cdp, "huge", 150, 640);

  const report = { pf6ChromiumProfile: { ts6k, huge } };
  const outFile = path.resolve(
    path.dirname(fileURLToPath(import.meta.url)),
    "../../work/perf/editor-scroll-budget.json",
  );
  mkdirSync(path.dirname(outFile), { recursive: true });
  writeFileSync(outFile, `${JSON.stringify(report, null, 2)}\n`);
  console.log(JSON.stringify(report, null, 2));

  // Verify real scrolling actually advanced across both documents.
  expect(ts6k.mounted.lines).toBeGreaterThanOrEqual(6_000);
  expect(ts6k.scrolledPx).toBeGreaterThan(20_000);
  expect(ts6k.domNodes).toBeLessThan(3_000);
  expect(ts6k.layoutDurationMs).toBeLessThan(200);

  expect(huge.mounted.lines).toBeGreaterThanOrEqual(200_000);
  expect(huge.mounted.bytes).toBeGreaterThanOrEqual(48 * 1024 * 1024);
  expect(huge.scrolledPx).toBeGreaterThan(40_000);
  expect(huge.domNodes).toBeLessThan(3_000);
  expect(huge.layoutDurationMs).toBeLessThan(200);
});

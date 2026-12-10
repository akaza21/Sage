import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "@playwright/test";

interface RuntimeBudgets {
  tabSwitchP95Ms: number;
  inputToPaintP95Ms: number;
  maxCommitsPerScrollFrame: number;
  maxCommitsPerKeystroke: number;
  maxCommitsPerStreamingUpdate: number;
  dragFrameP95Ms: number;
  streamFrameP95Ms: number;
}

declare global {
  interface Window {
    chatPerf: {
      mount: (mode: "cap" | "stress") => {
        mountMs: number;
        commitCount: number;
        commitDurationMs: number;
        domNodes: number;
        renderedTurns: number;
        heapBytes: number | null;
      };
      stream: (count: number) => {
        durations: number[];
        commitCount: number;
        domNodes: number;
        heapBytes: number | null;
      };
      scrollSweep: (steps?: number) => Promise<{
        steps: number;
        commitCount: number;
        commitsPerFrame: number;
        commitDurationMs: number;
      }>;
      typeSweep: (sample: string) => Promise<{
        count: number;
        value: string;
        durations: number[];
        p95Ms: number;
        commitCount: number;
        commitsPerKeystroke: number;
      }>;
      switchChatSweep: (iterations?: number) => Promise<{
        iterations: number;
        durations: number[];
        p95Ms: number;
        commitCount: number;
      }>;
    };
  }
}

function loadRuntimeBudgets(): RuntimeBudgets {
  const root = path.resolve(
    path.dirname(fileURLToPath(import.meta.url)),
    "../..",
  );
  const raw = JSON.parse(
    readFileSync(path.join(root, "docs/performance/budgets.json"), "utf8"),
  ) as { runtime: RuntimeBudgets };
  return raw.runtime;
}

test("ChatSurface runtime interaction budgets stay within docs/performance/budgets.json", async ({
  page,
}) => {
  test.setTimeout(120_000);
  const budgets = loadRuntimeBudgets();

  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/tests/ui/fixtures/chat-performance.html");
  await page.waitForFunction(() => Boolean(window.chatPerf));
  await page.evaluate(() => window.chatPerf.mount("cap"));

  // Wait for demand-loaded Markdown and fonts to settle before measuring.
  await page.waitForFunction(() => {
    const messages = [...document.querySelectorAll(".acp-message")];
    return (
      messages.length > 0 &&
      messages.every((message) => message.querySelector(".acp-markdown"))
    );
  });
  await page.evaluate(() => document.fonts.ready.then(() => undefined));

  const scroll = await page.evaluate(() => window.chatPerf.scrollSweep(60));
  const sample = "The quick brown fox jumps over the lazy!";
  const typing = await page.evaluate(
    (text) => window.chatPerf.typeSweep(text),
    sample,
  );
  const streaming = await page.evaluate(() => window.chatPerf.stream(30));
  const chatSwitch = await page.evaluate(() =>
    window.chatPerf.switchChatSweep(10),
  );

  const commitsPerStreamUpdate = streaming.commitCount / 30;
  const p95 = (samples: readonly number[]) => {
    if (samples.length === 0) return 0;
    const sorted = [...samples].sort((a, b) => a - b);
    return sorted[
      Math.min(sorted.length - 1, Math.floor(sorted.length * 0.95))
    ]!;
  };
  const streamFrameP95Ms = p95(streaming.durations);
  const dragFrameP95Ms = await page.evaluate(
    () =>
      new Promise<number>((resolve) => {
        const durations: number[] = [];
        let step = 0;
        const tick = () => {
          const t0 = performance.now();
          document.documentElement.style.setProperty(
            "--perf-drag-probe",
            `${280 + step * 4}px`,
          );
          durations.push(performance.now() - t0);
          step += 1;
          if (step >= 30) {
            document.documentElement.style.removeProperty("--perf-drag-probe");
            const sorted = durations.sort((a, b) => a - b);
            resolve(
              sorted[
                Math.min(sorted.length - 1, Math.floor(sorted.length * 0.95))
              ]!,
            );
            return;
          }
          requestAnimationFrame(tick);
        };
        requestAnimationFrame(tick);
      }),
  );
  const report = {
    budgets,
    measured: {
      chatSwitchP95Ms: chatSwitch.p95Ms,
      inputToPaintP95Ms: typing.p95Ms,
      commitsPerScrollFrame: scroll.commitsPerFrame,
      commitsPerKeystroke: typing.commitsPerKeystroke,
      commitsPerStreamingUpdate: commitsPerStreamUpdate,
      dragFrameP95Ms,
      streamFrameP95Ms,
    },
  };
  const outFile = path.resolve(
    path.dirname(fileURLToPath(import.meta.url)),
    "../../work/perf/chat-performance-budgets.json",
  );
  mkdirSync(path.dirname(outFile), { recursive: true });
  writeFileSync(outFile, `${JSON.stringify(report, null, 2)}\n`);
  console.log(JSON.stringify(report));

  expect(typing.value).toBe(sample);
  expect(chatSwitch.p95Ms).toBeLessThanOrEqual(budgets.tabSwitchP95Ms);
  expect(typing.p95Ms).toBeLessThanOrEqual(budgets.inputToPaintP95Ms);
  expect(scroll.commitsPerFrame).toBeLessThanOrEqual(
    budgets.maxCommitsPerScrollFrame,
  );
  expect(typing.commitsPerKeystroke).toBeLessThanOrEqual(
    budgets.maxCommitsPerKeystroke,
  );
  expect(commitsPerStreamUpdate).toBeLessThanOrEqual(
    budgets.maxCommitsPerStreamingUpdate,
  );
  expect(dragFrameP95Ms).toBeLessThanOrEqual(budgets.dragFrameP95Ms);
  expect(streamFrameP95Ms).toBeLessThanOrEqual(budgets.streamFrameP95Ms);
});

import { expect, test, type Page } from "@playwright/test";

import type { SubagentPaneTarget } from "../../src/shared/state/subagentPaneStore";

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
      scrollToTop: () => number;
      scrollToMiddle: () => void;
      visibleAnchor: () => { id: string; top: number } | null;
      prepend: (count: number) => void;
      distanceFromEnd: () => number;
      openedSubagent: () => SubagentPaneTarget | null;
    };
  }
}

function capSubagentGroup(page: Page, turn: number) {
  return page
    .locator(`[data-turn-id="turn-${turn}"]`)
    .locator(".acp-subagent-row")
    .filter({
      has: page.getByRole("status", {
        name: `Worker ${turn}-8, Worker ${turn}-9 and Worker ${turn}-10 started working`,
        exact: true,
      }),
    });
}

async function expectCapWorkerReachable(
  page: Page,
  turn: number,
  ordinal: number,
) {
  const group = capSubagentGroup(page, turn);
  // Completed Turns start collapsed under "Worked for" and do not mount the
  // grouped Subagent row until that disclosure is opened.
  await expect(group).not.toBeAttached();
  const work = page
    .locator(`[data-turn-id="turn-${turn}"]`)
    .locator(".chat-transcript-work__toggle");
  await expect(work).toHaveCount(1);
  await expect(work).toHaveAttribute("aria-expanded", "false");
  await work.click();
  await expect(work).toHaveAttribute("aria-expanded", "true");
  await expect(group).toBeVisible();
  await expect(group.getByRole("status")).toHaveAttribute(
    "aria-label",
    `Worker ${turn}-8, Worker ${turn}-9 and Worker ${turn}-10 started working`,
  );
  for (const member of [8, 9, 10]) {
    await expect(
      group.getByRole("button", {
        name: `Open Subagent: Worker ${turn}-${member}`,
        exact: true,
      }),
    ).toBeVisible();
  }
  // Each grouped name is its own target; there is no disclosure to open.
  const worker = group.getByRole("button", {
    name: `Open Subagent: Worker ${turn}-${ordinal}`,
    exact: true,
  });
  await expect(worker).toBeVisible();
  await expect(worker).toBeEnabled();
  await worker.click();
  await expect
    .poll(() => page.evaluate(() => window.chatPerf.openedSubagent()))
    .toEqual({
      owner: {
        projectId: "project-1",
        chatId: "chat-1",
        sessionId: "session-1",
      },
      itemId: `item-${turn}-${ordinal}`,
      agentKey: `worker-${turn}-${ordinal}`,
    });
  await work.click();
  await expect(work).toHaveAttribute("aria-expanded", "false");
}

test("long Chat preserves the visible Turn when earlier Turns arrive", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/tests/ui/fixtures/chat-performance.html");
  await page.waitForFunction(() => Boolean(window.chatPerf));
  await page.evaluate(() => window.chatPerf.mount("cap"));
  // A placeholder is not a settled transcript: the demand-loaded Markdown
  // renderer and fonts can still change row heights before we choose an anchor.
  await page.waitForFunction(() => {
    const messages = [...document.querySelectorAll(".acp-message")];
    return (
      messages.length > 0 &&
      messages.every((message) => message.querySelector(".acp-markdown"))
    );
  });
  await expect(
    page.getByRole("status").filter({ hasText: "Loading Diagram renderer" }),
  ).toHaveCount(0);
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await page.evaluate(() => window.chatPerf.scrollToMiddle());
  await page.waitForFunction(() => Boolean(window.chatPerf.visibleAnchor()));
  const before = await page.evaluate(() => window.chatPerf.visibleAnchor());
  expect(before).not.toBeNull();
  await page.evaluate(() => window.chatPerf.prepend(10));
  const after = await page.evaluate(() => window.chatPerf.visibleAnchor());
  expect(after?.id).toBe(before?.id);
  expect(Math.abs((after?.top ?? 0) - (before?.top ?? 0))).toBeLessThanOrEqual(
    4,
  );
  expect(await page.locator(".acp-turn").count()).toBeLessThanOrEqual(40);
});

test("long Chat follows streaming and Jump to latest restores the end", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/tests/ui/fixtures/chat-performance.html?follow");
  await page.waitForFunction(() => Boolean(window.chatPerf));
  await page.evaluate(() => window.chatPerf.mount("cap"));
  await page.evaluate(() => window.chatPerf.stream(3));
  await expect
    .poll(() => page.evaluate(() => window.chatPerf.distanceFromEnd()))
    .toBeLessThanOrEqual(64);
  await page.evaluate(() => window.chatPerf.scrollToTop());
  const jump = page.getByRole("button", { name: "Jump to latest" });
  await expect(jump).toBeVisible();
  await jump.evaluate((button: HTMLButtonElement) => button.click());
  await expect
    .poll(() => page.evaluate(() => window.chatPerf.distanceFromEnd()))
    .toBeLessThanOrEqual(1);
});

test("expanding a measured Turn keeps neighboring history reachable", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/tests/ui/fixtures/chat-performance.html");
  await page.waitForFunction(() => Boolean(window.chatPerf));
  await page.evaluate(() => window.chatPerf.mount("cap"));
  // The text renderer loads on demand. Choose the expansion anchor after
  // its content replaces the loading placeholders, not during that reflow.
  await page.waitForFunction(() => {
    const messages = [...document.querySelectorAll(".acp-message")];
    return (
      messages.length > 0 &&
      messages.every((message) => message.querySelector(".acp-markdown"))
    );
  });
  await page.evaluate(() => window.chatPerf.scrollToMiddle());
  await page.waitForFunction(() => Boolean(window.chatPerf.visibleAnchor()));
  const anchored = await page.evaluate(() => window.chatPerf.visibleAnchor());
  const summary = page
    .locator(`[data-turn-id="${anchored?.id}"] .chat-transcript-work__toggle`)
    .first();
  await expect(summary).toBeVisible();
  // Bring the summary fully into view first so the click's own actionability
  // scroll cannot masquerade as anchor drift caused by the expansion.
  // Align it to the top: collapsed Turns are short enough that centering the
  // summary would hand the anchor to an earlier Turn.
  await summary.evaluate((element) =>
    element.scrollIntoView({ block: "start" }),
  );
  await page.evaluate(
    () =>
      new Promise((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(resolve)),
      ),
  );
  const before = await page.evaluate(() => window.chatPerf.visibleAnchor());
  expect(before?.id).toBe(anchored?.id);
  await summary.click();
  await expect(summary).toHaveAttribute("aria-expanded", "true");
  const after = await page.evaluate(() => window.chatPerf.visibleAnchor());
  expect(after?.id).toBe(before?.id);
  expect(Math.abs((after?.top ?? 0) - (before?.top ?? 0))).toBeLessThanOrEqual(
    4,
  );
  expect(await page.locator(".acp-turn").count()).toBeLessThanOrEqual(40);
  await page.evaluate(() => window.chatPerf.scrollToTop());
  await expect(page.locator('[data-turn-id="turn-1"]')).toBeVisible();
});

for (const mode of ["cap", "stress"] as const) {
  test(`${mode} chat performance envelope`, async ({ page }) => {
    test.setTimeout(180_000);
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.goto("/tests/ui/fixtures/chat-performance.html");
    await page.waitForFunction(() => Boolean(window.chatPerf));
    const mount = await page.evaluate(
      (kind) => window.chatPerf.mount(kind),
      mode,
    );
    if (mode === "cap")
      await expect(
        page
          .locator('[data-turn-id="turn-100"]')
          .locator(".chat-transcript-work__toggle"),
      ).toHaveCount(1);
    await page.waitForTimeout(200);
    const stream = await page.evaluate(() => window.chatPerf.stream(30));
    const ordered = [...stream.durations].sort((left, right) => left - right);
    const p95 = ordered[Math.ceil(ordered.length * 0.95) - 1];
    console.log(JSON.stringify({ mode, mount, streamP95Ms: p95, stream }));
    expect(mount.commitCount).toBeLessThanOrEqual(6);
    expect(stream.commitCount).toBeLessThanOrEqual(32);
    if (mode === "cap") {
      expect(mount.renderedTurns).toBeLessThanOrEqual(40);
      expect(mount.domNodes).toBeLessThanOrEqual(3000);
      expect(mount.mountMs).toBeLessThanOrEqual(150);
      expect(p95).toBeLessThanOrEqual(40);
      expect(stream.heapBytes).toBeLessThanOrEqual(40_000_000);
    } else {
      expect(mount.renderedTurns).toBeLessThanOrEqual(40);
      expect(mount.domNodes).toBeLessThanOrEqual(4000);
      expect(mount.mountMs).toBeLessThanOrEqual(250);
      expect(p95).toBeLessThanOrEqual(50);
      expect(stream.heapBytes).toBeLessThanOrEqual(60_000_000);
    }
    if (mode === "cap") await expectCapWorkerReachable(page, 100, 10);
    await page.evaluate(() => window.chatPerf.scrollToTop());
    await expect(page.locator('[data-turn-id="turn-1"]')).toBeVisible();
    if (mode === "cap") await expectCapWorkerReachable(page, 1, 8);
    expect(await page.locator(".acp-turn").count()).toBeLessThanOrEqual(40);
  });
}

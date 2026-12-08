// Boundary: parameterized, mode-neutral browser primitives for the visual
// lane (fixed clock, workbench layout, navigation, font/reflow settlement,
// chat projection and transcript settlement, viewport-overflow probe,
// rendered-surface probe).
// This module owns no scenario registry, no mode branches, no landmark or
// surface assertions, and registers no tests. Scenario ownership,
// landmarks, and surface branches live in the owning specs and
// `agentVisualHelpers.ts` / `editorVisualHelpers.ts` /
// `resourceVisualHelpers.ts`, composed from these primitives.
import { expect, type Locator, type Page } from "@playwright/test";
import { fileURLToPath } from "node:url";

import { VISUAL_PREVIEW_URL } from "../fixtures/visualPreviewFixture";
import type {
  VisualScenarioMode,
  VisualScenarioName,
} from "../fixtures/visualScenarioTypes";

const FIXED_TIME = "2026-08-31T09:30:00.000Z";

export async function installFixedClock(page: Page, time: string = FIXED_TIME) {
  await page.clock.install({ time: new Date(time) });
  // Freeze displayed dates without stopping timers, animation frames, or
  // explicit runFor/pauseAt controls used by interaction specs.
  await page.clock.setFixedTime(new Date(time));
}

export async function installLayoutMode(page: Page, mode: VisualScenarioMode) {
  await page.addInitScript((windowMode: VisualScenarioMode) => {
    localStorage.setItem(
      "sage.workbench.layout.v1",
      JSON.stringify({
        editorToolRailWidth: 264,
        agentChatSplitPercent: 50,
        windowMode,
      }),
    );
  }, mode);
}

async function gotoWorkbench(page: Page): Promise<Locator> {
  await page.goto("/");
  const workbench = page.locator("main.workbench");
  await expect(workbench).toBeVisible();
  return workbench;
}

export async function installScenario(page: Page, name: VisualScenarioName) {
  // Serve the checked-in page directly so neither its address nor its content
  // depends on the dev server (including Vite's injected client scripts).
  await page.route(`${VISUAL_PREVIEW_URL}*`, async (route) => {
    await route.fulfill({
      path: fileURLToPath(new URL("../fixtures/preview.html", import.meta.url)),
      contentType: "text/html",
    });
  });
  await page.evaluate(async (scenarioName) => {
    const fixtures = await import("/tests/ui/fixtures/visualScenarios.ts");
    await fixtures.installVisualScenario(scenarioName);
  }, name);
  await expect(page.locator("html")).toHaveAttribute(
    "data-visual-scenario",
    name,
  );
}

async function settleFontsAndReflow(page: Page) {
  await page.evaluate(() => document.fonts.ready);
  await page.locator(".message-list").evaluateAll((lists) => {
    for (const list of lists) list.scrollTop = list.scrollHeight;
  });
  await page.evaluate(
    () =>
      new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      ),
  );
}

async function assertWorkbenchMode(
  workbench: Locator,
  mode: VisualScenarioMode,
) {
  await expect(workbench).toHaveClass(new RegExp(`workbench--${mode}`));
}

export async function openScenario(
  page: Page,
  name: VisualScenarioName,
  mode: VisualScenarioMode,
) {
  await installFixedClock(page);
  await installLayoutMode(page, mode);
  const workbench = await gotoWorkbench(page);
  await installScenario(page, name);
  await settleFontsAndReflow(page);
  await assertWorkbenchMode(workbench, mode);
  return workbench;
}

export async function settleChatProjections(page: Page) {
  await expect
    .poll(() =>
      page.evaluate(async () => {
        const { acpProjectionStoreFor } =
          await import("/src/features/chat/acp/state/acpProjectionRegistry.ts");
        const projections = [
          ...document.querySelectorAll<HTMLElement>(
            ".acp-chat-projection[data-chat-id]",
          ),
        ];
        // The chat canvas loads lazily. An empty list is still loading, and
        // a split must settle both canvases before fixtures can mutate them.
        const panes = [...document.querySelectorAll(".agent-chat-pane")];
        return (
          projections.length > 0 &&
          panes.every(
            (pane) =>
              pane.querySelector(".acp-chat-projection[data-chat-id]") !== null,
          ) &&
          projections.every((projection) => {
            const state = acpProjectionStoreFor(
              projection.dataset.chatId as never,
            ).getState();
            return (
              state.requestSequence > 0 &&
              state.activeLoad === null &&
              state.page !== null &&
              state.scope !== null &&
              !projection.querySelector(':scope > p[role="status"]') &&
              // Message text renders through the lazily loaded Markdown
              // renderer; until it arrives the transcript is still growing.
              [...projection.querySelectorAll("article.acp-message")].every(
                (message) => message.querySelector(".acp-markdown") !== null,
              )
            );
          })
        );
      }),
    )
    .toBe(true);
}

// Scope this to the measured surface. Panels with perpetual status indicators
// can wait for their own entry animation without waiting for those descendants.
export async function waitForAnimations(
  locator: Locator,
  { subtree = true }: { subtree?: boolean } = {},
) {
  await locator.evaluate(
    (el, subtree) =>
      Promise.all(el.getAnimations({ subtree }).map((a) => a.finished)),
    subtree,
  );
}

async function settleTranscriptScroll(page: Page, edge: "start" | "end") {
  await settleChatProjections(page);
  await page.evaluate(() => document.fonts.ready);
  await expect
    .poll(() =>
      page.locator(".message-list").evaluateAll(async (lists, targetEdge) => {
        let priorGeometry = "";
        let stableFrames = 0;
        for (let frame = 0; frame < 30 && stableFrames < 4; frame += 1) {
          for (const list of lists) {
            list.scrollTo({
              top: targetEdge === "start" ? 0 : list.scrollHeight,
              behavior: "instant",
            });
          }
          await new Promise<void>((resolve) =>
            requestAnimationFrame(() => resolve()),
          );
          const geometry = lists
            .map(
              (list) =>
                `${list.scrollHeight}:${list.clientHeight}:${list.scrollTop}`,
            )
            .join("|");
          stableFrames = geometry === priorGeometry ? stableFrames + 1 : 0;
          priorGeometry = geometry;
        }
        return (
          stableFrames >= 4 &&
          lists.every((list) =>
            targetEdge === "start"
              ? Math.abs(list.scrollTop) <= 1
              : Math.abs(
                  list.scrollHeight - list.scrollTop - list.clientHeight,
                ) <= 1,
          )
        );
      }, edge),
    )
    .toBe(true);
}

export async function settleTranscriptAtStart(page: Page) {
  await settleTranscriptScroll(page, "start");
}

export async function settleTranscriptAtEnd(page: Page) {
  await settleTranscriptScroll(page, "end");
}

export async function expectNoViewportOverflow(page: Page) {
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          document.documentElement.scrollWidth <=
          document.documentElement.clientWidth,
      ),
    )
    .toBe(true);
}

export async function expectSurfaceRendered(target: Locator | Page) {
  if ("mainFrame" in target) {
    await expect(target.locator("main.workbench")).toBeVisible();
    await expectNoViewportOverflow(target);
    return;
  }
  await expect(target).toBeVisible();
  const box = await target.boundingBox();
  expect(box).not.toBeNull();
  expect(box!.width).toBeGreaterThan(0);
  expect(box!.height).toBeGreaterThan(0);
}

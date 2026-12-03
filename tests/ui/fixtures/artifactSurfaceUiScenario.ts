import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "@playwright/test";

import {
  JOURNEY_IDS,
  openJourney,
  screenshotEvidence,
  settleRender,
} from "./agentTurnJourneyBrowser";

const ARTIFACT_ID = "art-ui-audit";

async function openSeededMarkdownArtifact(
  page: import("@playwright/test").Page,
) {
  await page.evaluate(
    async ({ ids, artifactId }) => {
      const model = await import("/tests/ui/fixtures/agentTurnJourneyModel.ts");
      const paneViews = await import("/src/workbench/agentPaneViewOpen.ts");
      const base = model.initialPage("alpha");
      const now = Date.UTC(2026, 8, 4, 12, 0, 0);
      const record = {
        id: artifactId,
        projectId: base.projectId,
        chatId: base.chatId,
        turnId: `${ids.alpha}-turn-1`,
        title: "Execution Plan",
        kind: "markdown" as const,
        summary: "Per-turn edit summary and artifact surface polish",
        actionable: true,
        version: 1,
        requestedVersion: 1,
        unresolvedAnnotationCount: 1,
        resolvedAnnotationCount: 0,
        createdAt: now,
        updatedAt: now + 2_000,
        filePath: null,
        content: [
          "# Execution Plan",
          "",
          "> [!NOTE]",
          "> Keep Rust and SQLite as durable truth while the WebView owns disposable UI state.",
          "",
          "Anchor each changed-files summary card directly inside its originating turn so follow-up turns never push prior edits into a sticky footer.",
          "",
          "## Verification Steps",
          "",
          "- Check straight accent borders on comment quotes, GitHub alerts, and blocking notices.",
          "- Confirm the Markdown edit textarea fills the full artifact pane height cleanly.",
        ].join("\n"),
        versions: [
          {
            version: 1,
            title: "Execution Plan",
            summary: "Initial plan",
            createdAt: now,
          },
        ],
        unresolvedAnnotations: [
          {
            id: "ann-1",
            artifactId,
            version: 1,
            quote: "Keep Rust and SQLite as durable truth",
            anchor: "p:0",
            comment: "Verify straight accent bar beside the quote box.",
            resolved: false,
            createdAt: now + 1_000,
            updatedAt: now + 1_000,
          },
        ],
        annotations: [
          {
            id: "ann-1",
            artifactId,
            version: 1,
            quote: "Keep Rust and SQLite as durable truth",
            anchor: "p:0",
            comment: "Verify straight accent bar beside the quote box.",
            resolved: false,
            createdAt: now + 1_000,
            updatedAt: now + 1_000,
          },
        ],
      };

      const win = window as Window & {
        __TAURI_INTERNALS__?: {
          invoke: (cmd: string, args?: unknown) => Promise<unknown>;
          transformCallback?: () => number;
        };
        __TAURI_EVENT_PLUGIN_INTERNALS__?: {
          unregisterListener: () => void;
        };
      };
      win.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
        unregisterListener: () => undefined,
      };
      win.__TAURI_INTERNALS__ = {
        invoke: async (cmd: string) => {
          if (cmd === "read_chat_artifact") return record;
          if (cmd === "list_chat_artifacts") return [];
          if (cmd === "get_artifact_preferences")
            return { autoOpenArtifacts: true };
          return null;
        },
        transformCallback: () => 0,
      };

      paneViews.openAgentPaneView(
        {
          chatId: base.chatId,
          kind: "artifact",
          title: record.title,
          source: artifactId,
        },
        artifactId,
      );
    },
    { ids: JOURNEY_IDS, artifactId: ARTIFACT_ID },
  );
  await settleRender(page, true);
}

export function registerArtifactSurfaceUiScenario() {
  test("artifact comment quote uses straight accent bar and markdown editor fills pane height", async ({
    page,
  }, testInfo) => {
    const outDir = process.env.PER_TURN_SUMMARY_SCREENSHOT_DIR;
    if (outDir) mkdirSync(outDir, { recursive: true });
    const capture = async (label: string, fileName?: string) => {
      await evidence(label);
      if (outDir && fileName) {
        await page.locator("main.workbench").screenshot({
          path: join(outDir, fileName),
          animations: "disabled",
          caret: "hide",
        });
      }
    };

    await page.setViewportSize({ width: 1400, height: 900 });
    await openJourney(page);
    const evidence = screenshotEvidence(testInfo, page);

    await openSeededMarkdownArtifact(page);

    const surface = page.locator(".artifact-surface");
    await expect(surface).toBeVisible();
    await expect(surface.locator(".artifact-surface__title")).toHaveText(
      "Execution Plan",
    );

    // 1. Verify .artifact-alert has squared start corners so its left accent border is straight.
    const alert = surface.locator(".artifact-alert");
    await expect(alert).toBeVisible();
    const alertRadii = await alert.evaluate((el) => {
      const style = getComputedStyle(el);
      return {
        topLeft: style.borderTopLeftRadius,
        bottomLeft: style.borderBottomLeftRadius,
      };
    });
    expect(alertRadii).toEqual({ topLeft: "0px", bottomLeft: "0px" });

    // 2. Select text inside the markdown body and open the Comment popover to verify .artifact-comment-form__quote.
    const paragraph = surface.locator(".artifact-markdown p").filter({
      hasText: "Anchor each changed-files summary card",
    });
    await expect(paragraph).toBeVisible();
    await paragraph.evaluate((el) => {
      const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
      const textNode = walker.nextNode();
      if (!textNode) throw new Error("Missing paragraph text node");
      const range = document.createRange();
      range.setStart(textNode, 0);
      range.setEnd(textNode, Math.min(48, textNode.textContent?.length ?? 0));
      const selection = window.getSelection();
      selection?.removeAllRanges();
      selection?.addRange(range);
      el.dispatchEvent(new MouseEvent("mouseup", { bubbles: true }));
    });

    const commentBtn = surface.getByRole("button", {
      name: "Comment",
      exact: true,
    });
    await expect(commentBtn).toBeVisible();
    await commentBtn.click();

    const quote = surface.locator(".artifact-comment-form__quote");
    await expect(quote).toBeVisible();
    const quoteMetrics = await quote.evaluate((el) => {
      const style = getComputedStyle(el);
      const bar = getComputedStyle(el, "::before");
      const rect = el.getBoundingClientRect();
      return {
        borderLeftWidth: style.borderLeftWidth,
        barWidth: bar.width,
        right: rect.right,
        viewportWidth: window.innerWidth,
      };
    });
    expect(quoteMetrics.borderLeftWidth).toBe("1px");
    expect(quoteMetrics.barWidth).toBe("2px");
    expect(quoteMetrics.right).toBeLessThanOrEqual(quoteMetrics.viewportWidth);
    await capture("artifact-comment-quote", "artifact-comment-quote.png");

    // 3. Switch to Edit mode and verify the Markdown editor fills the artifact pane height cleanly.
    await surface.getByRole("button", { name: "Edit", exact: true }).click();
    const form = surface.locator("form.artifact-markdown--editor");
    const editor = surface.locator("textarea.artifact-canvas__editor");
    await expect(form).toBeVisible();
    await expect(editor).toBeVisible();
    await expect(editor).toHaveAttribute("spellcheck", "false");

    const bodyBox = await surface
      .locator(".artifact-surface__body")
      .boundingBox();
    const editorBox = await editor.boundingBox();
    expect(bodyBox).not.toBeNull();
    expect(editorBox).not.toBeNull();
    expect(editorBox!.height).toBeGreaterThanOrEqual(360);
    expect(editorBox!.height).toBeGreaterThanOrEqual(bodyBox!.height * 0.65);
    await capture(
      "artifact-editor-fullheight",
      "artifact-editor-fullheight.png",
    );
  });
}

import { expect, test } from "@playwright/test";

import { openAgentScenario } from "./resourceVisualHelpers";
import {
  openScenario,
  settleChatProjections,
  settleTranscriptAtEnd,
} from "./shared/visualBrowserPrimitives";

test.describe("Overview and transcript layout regressions", () => {
  test.use({ viewport: { width: 1380, height: 880 } });

  test("floating Overview popover does not clip horizontally with long changed file paths", async ({
    page,
  }) => {
    await openAgentScenario(page, "diff");
    await settleChatProjections(page);

    await page.evaluate(async () => {
      const { useWorkbenchStore } = await import("/src/app/store.ts");
      const { acpProjectionStoreFor } =
        await import("/src/features/chat/acp/state/acpProjectionRegistry.ts");
      const chat = useWorkbenchStore
        .getState()
        .tabs.find((tab) => tab.kind === "chat");
      if (!chat) throw new Error("Expected active chat tab");
      const store = acpProjectionStoreFor(chat.id);
      const current = structuredClone(store.getState().page);
      if (!current) throw new Error("Expected chat projection page");
      const diffItem = current.turns
        .flatMap((turn) => turn.items)
        .find((item) => item.kind === "fileChangeDiff");
      if (!diffItem || diffItem.kind !== "fileChangeDiff") {
        throw new Error("Expected diff item in diff scenario");
      }
      diffItem.payload.changes = [
        {
          ...diffItem.payload.changes[0],
          resource: {
            kind: "resource",
            resource: {
              rootId: "visual-root",
              relativePath:
                "crates/sage-acp-service/src/service/codex_live/very_long_nested_directory_name_preventing_popover_scroll/recovery_tests.rs",
            },
          },
        },
      ];
      store.setState({ page: current });
    });

    await page.getByRole("button", { name: "Overview", exact: true }).click();
    const dockedOverview = page.getByRole("complementary", {
      name: "Overview",
      exact: true,
    });
    await expect(dockedOverview).toBeVisible();
    const dockedLayout = await dockedOverview.evaluate((panel) => ({
      scrollLeft: panel.scrollLeft,
      scrollWidth: panel.scrollWidth,
      clientWidth: panel.clientWidth,
    }));
    expect(dockedLayout.scrollLeft).toBe(0);
    expect(dockedLayout.scrollWidth).toBeLessThanOrEqual(
      dockedLayout.clientWidth,
    );
    await page
      .getByRole("button", { name: "Close overview", exact: true })
      .click();

    // Expand the right pane so Overview opens as a floating MenuPopover dialog over it.
    await page.getByRole("button", { name: /^Show files & preview/ }).click();
    await page.getByRole("button", { name: "Overview", exact: true }).click();
    const overview = page.getByRole("dialog", {
      name: "Overview",
      exact: true,
    });
    await expect(overview).toBeVisible();

    const heading = overview.getByRole("heading", {
      name: "Overview",
      exact: true,
    });
    await expect(heading).toBeVisible();
    await overview
      .getByRole("button", { name: "Customize overview sections", exact: true })
      .focus();

    const layout = await overview.evaluate((popover) => {
      const headingEl = popover.querySelector(
        "h1, h2, h3, h4, [role='heading']",
      );
      const popRect = popover.getBoundingClientRect();
      const headRect = headingEl?.getBoundingClientRect();
      return {
        scrollLeft: popover.scrollLeft,
        scrollWidth: popover.scrollWidth,
        clientWidth: popover.clientWidth,
        headingInside: headRect
          ? headRect.left >= popRect.left - 0.5 &&
            headRect.right <= popRect.right + 0.5
          : false,
      };
    });

    expect(layout.scrollLeft).toBe(0);
    expect(layout.scrollWidth).toBeLessThanOrEqual(layout.clientWidth);
    expect(layout.headingInside).toBe(true);
  });

  test("chat transcript and floating EditorChatPopover contain long strings and ArtifactCard actions without horizontal clipping", async ({
    page,
  }) => {
    await openAgentScenario(page, "diff");
    await settleChatProjections(page);

    const injected = await page.evaluate(async () => {
      const { useWorkbenchStore } = await import("/src/app/store.ts");
      const { acpProjectionStoreFor } =
        await import("/src/features/chat/acp/state/acpProjectionRegistry.ts");
      const { useChatArtifactsStore } =
        await import("/src/shared/state/chatArtifactsStore.ts");

      const state = useWorkbenchStore.getState();
      const projectId = state.project?.id;
      const chat = state.tabs.find((tab) => tab.kind === "chat");
      if (!projectId || !chat)
        throw new Error("Expected active project & chat");

      const store = acpProjectionStoreFor(chat.id);
      const current = structuredClone(store.getState().page);
      if (!current || current.turns.length === 0) {
        throw new Error("Expected chat projection with turns");
      }
      const turn = current.turns.at(-1)!;
      const baseText = turn.items.find((item) => item.kind === "text");
      if (!baseText || baseText.kind !== "text") {
        throw new Error("Expected text item");
      }
      turn.items = [
        ...turn.items,
        {
          ...baseText,
          id: "unbroken-user-token" as typeof baseText.id,
          ordinal: 90,
          payload: {
            role: "user",
            text: `Inspect https://example.com/${"unbroken_path_segment_".repeat(12)}`,
          },
        },
      ];
      store.setState({ page: current });

      useChatArtifactsStore.setState({
        artifactsByChat: {
          [chat.id]: [
            {
              id: "art-layout-1",
              projectId,
              chatId: chat.id,
              turnId: turn.id,
              title: "Architecture Spec With Very Long Continuous Token",
              kind: "markdown",
              summary: `Summary_with_${"unbroken_identifier_".repeat(8)}`,
              actionable: true,
              version: 1,
              unresolvedAnnotationCount: 0,
              resolvedAnnotationCount: 0,
              createdAt: Date.now(),
              updatedAt: Date.now(),
              filePath: "docs/architecture-spec.md",
            },
          ],
        },
      });

      return { projectId, chatId: chat.id, enterArgs: turn.id };
    });

    await settleTranscriptAtEnd(page);
    const agentPane = page.locator(".agent-chat-pane").first();
    const agentList = agentPane.locator(".message-list");
    await expect(
      agentPane.getByRole("button", { name: /^Open/ }).first(),
    ).toBeVisible();

    const agentFit = await agentList.evaluate((list) => {
      const listRect = list.getBoundingClientRect();
      const card = list.querySelector(".acp-artifact-card");
      const cardRect = card?.getBoundingClientRect();
      const openBtn = card?.querySelector(".acp-artifact-card__btn--primary");
      const btnRect = openBtn?.getBoundingClientRect();
      return {
        clipped: list.scrollWidth > list.clientWidth,
        cardInside: cardRect
          ? cardRect.left >= listRect.left - 0.5 &&
            cardRect.right <= listRect.right + 0.5
          : false,
        btnInside:
          btnRect && cardRect
            ? btnRect.right <= cardRect.right + 0.5 &&
              btnRect.right <= listRect.right + 0.5
            : false,
      };
    });
    expect(agentFit).toEqual({
      clipped: false,
      cardInside: true,
      btnInside: true,
    });

    // Switch to Editor mode with floating EditorChatPopover and check containment there too.
    await page.evaluate(
      async ({ projectId, chatId, turnId }) => {
        const { enterEditorReviewSession } =
          await import("/src/features/chat/state/editorReviewScopeStore.ts");
        enterEditorReviewSession({
          projectId,
          chatId,
          turnId,
          scope: "thisTurn",
          origin: "changes",
          files: [
            {
              resource: {
                rootId: "visual-root",
                relativePath: "src/workbench/AgentChatPanes.tsx",
              },
              inTurn: true,
            },
          ],
          popoverMode: "floating",
        });
      },
      {
        projectId: injected.projectId,
        chatId: injected.chatId,
        turnId: injected.enterArgs,
      },
    );

    const editorRadio = page.getByRole("radio", {
      name: "Editor",
      exact: true,
    });
    await editorRadio.locator("..").click();
    await expect(editorRadio).toBeChecked();

    const popover = page.locator(".editor-chat-popover");
    await expect(popover).toBeVisible();
    await expect(
      popover.locator(".acp-artifact-card__btn--primary"),
    ).toBeVisible();

    const popoverFit = await popover.evaluate((cardHost) => {
      const hostRect = cardHost.getBoundingClientRect();
      const list = cardHost.querySelector(".message-list");
      const artifact = cardHost.querySelector(".acp-artifact-card");
      const btn = artifact?.querySelector(".acp-artifact-card__btn--primary");
      const listClipped = list ? list.scrollWidth > list.clientWidth : true;
      const artRect = artifact?.getBoundingClientRect();
      const btnRect = btn?.getBoundingClientRect();
      return {
        listClipped,
        cardInside: artRect
          ? artRect.left >= hostRect.left - 0.5 &&
            artRect.right <= hostRect.right + 0.5
          : false,
        btnInside:
          btnRect && artRect
            ? btnRect.right <= artRect.right + 0.5 &&
              btnRect.right <= hostRect.right + 0.5
            : false,
      };
    });

    expect(popoverFit).toEqual({
      listClipped: false,
      cardInside: true,
      btnInside: true,
    });
  });

  test("Antigravity SVG icon renders multi-color gradients and splitter drag toggles .workbench__body[data-resizing] and .sage-resize-shield without layout transition", async ({
    page,
  }) => {
    await openScenario(page, "agent-single", "agent");
    const agyIcon = page.locator('[data-harness-icon="antigravity"]').first();
    await expect(agyIcon).toBeVisible();
    const iconBox = await agyIcon.boundingBox();
    expect(iconBox).not.toBeNull();
    expect(iconBox!.width).toBeGreaterThanOrEqual(10);
    expect(iconBox!.height).toBeGreaterThanOrEqual(10);

    const useHref = await agyIcon.locator("use").getAttribute("href");
    expect(useHref).toBe("/harness-antigravity.svg#mark");
    const renderedIcon = await page.evaluate(async () => {
      const response = await fetch("/harness-antigravity.svg");
      if (!response.ok) return { opaquePixels: 0, distinctColors: 0 };
      const svgBlob = new Blob([await response.text()], {
        type: "image/svg+xml",
      });
      const url = URL.createObjectURL(svgBlob);
      try {
        const img = await new Promise<HTMLImageElement>((resolve, reject) => {
          const el = new Image();
          el.onload = () => resolve(el);
          el.onerror = reject;
          el.src = url;
        });
        const canvas = document.createElement("canvas");
        canvas.width = 24;
        canvas.height = 24;
        const ctx = canvas.getContext("2d")!;
        ctx.drawImage(img, 0, 0, 24, 24);
        const { data } = ctx.getImageData(0, 0, 24, 24);
        let opaquePixels = 0;
        const distinctColors = new Set<string>();
        for (let i = 0; i < data.length; i += 4) {
          if (data[i + 3] > 16) {
            opaquePixels += 1;
            distinctColors.add(
              `${data[i] >> 4},${data[i + 1] >> 4},${data[i + 2] >> 4}`,
            );
          }
        }
        return { opaquePixels, distinctColors: distinctColors.size };
      } finally {
        URL.revokeObjectURL(url);
      }
    });
    expect(renderedIcon.opaquePixels).toBeGreaterThan(20);
    expect(renderedIcon.distinctColors).toBeGreaterThan(3);

    await openScenario(page, "editor", "editor");
    const body = page.locator(".workbench--editor .workbench__body");
    await expect(body).toBeVisible();
    const transitionProperty = await body.evaluate(
      (el) => getComputedStyle(el).transitionProperty,
    );
    expect(transitionProperty).not.toContain("grid-template-columns");

    const splitter = page.getByRole("separator", {
      name: "Resize Editor tool rail",
    });
    const splitBox = (await splitter.boundingBox())!;
    await page.mouse.move(
      splitBox.x + splitBox.width / 2,
      splitBox.y + splitBox.height / 2,
    );
    await page.mouse.down();
    await expect(splitter).toHaveClass(/workbench-sidebar-splitter--active/);
    const dragStyles = await page.evaluate(() => {
      const root = document.documentElement;
      const editorBody = document.querySelector<HTMLElement>(
        ".workbench--editor .workbench__body",
      );
      const shield = document.querySelector<HTMLElement>(".sage-resize-shield");
      const bodyCs = editorBody ? getComputedStyle(editorBody) : null;
      const shieldCs = shield ? getComputedStyle(shield) : null;
      return {
        rootResizing: root.dataset.resizing ?? null,
        bodyResizing: editorBody?.dataset.resizing ?? null,
        bodyUserSelect: bodyCs?.userSelect ?? null,
        drawerDuration:
          bodyCs?.getPropertyValue("--motion-duration-drawer").trim() ?? null,
        shieldCursor: shieldCs?.cursor ?? null,
        shieldUserSelect: shieldCs?.userSelect ?? null,
      };
    });
    expect(dragStyles).toEqual({
      rootResizing: null,
      bodyResizing: "true",
      bodyUserSelect: "none",
      drawerDuration: "0ms",
      shieldCursor: "col-resize",
      shieldUserSelect: "none",
    });
    await page.mouse.up();
    await expect(splitter).not.toHaveClass(
      /workbench-sidebar-splitter--active/,
    );
    const released = await page.evaluate(() => ({
      rootResizing: document.documentElement.dataset.resizing ?? null,
      bodyResizing:
        document.querySelector<HTMLElement>(
          ".workbench--editor .workbench__body",
        )?.dataset.resizing ?? null,
      hasShield: Boolean(document.querySelector(".sage-resize-shield")),
    }));
    expect(released).toEqual({
      rootResizing: null,
      bodyResizing: null,
      hasShield: false,
    });
  });
});

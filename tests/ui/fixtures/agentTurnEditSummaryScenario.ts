import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Locator, type Page } from "@playwright/test";

import {
  JOURNEY_IDS,
  openJourney,
  pane,
  screenshotEvidence,
  settleRender,
} from "./agentTurnJourneyBrowser";

async function box(locator: Locator) {
  const bounds = await locator.boundingBox();
  expect(bounds).not.toBeNull();
  return bounds!;
}

async function seedEditingTurnAndStreamingFollowUp(page: Page) {
  await page.evaluate(async (ids) => {
    const fixture =
      await import("/tests/ui/fixtures/agentTurnJourneyFixture.ts");
    const model = await import("/tests/ui/fixtures/agentTurnJourneyModel.ts");
    const store = await import("/src/app/store.ts");

    const base = model.initialPage("alpha");
    const session = base.sessions[0]!;
    const rootId = "journey-root-a";
    const now = Date.UTC(2026, 8, 4, 12, 0, 0);

    // Give Project Alpha a named root so file chips and Review open cleanly.
    store.useWorkbenchStore.setState((current) => ({
      project: current.project
        ? {
            ...current.project,
            roots: [
              {
                id: rootId,
                name: "Sage",
                ordinal: 0,
                availability: "available",
                message: null,
              },
            ],
          }
        : current.project,
    }));

    const turn1Id = `${ids.alpha}-turn-1` as never;
    const turn2Id = `${ids.alpha}-turn-2` as never;
    const files = [
      {
        path: "src/features/chat/acp/AcpChatPresentation.tsx",
        additions: 14,
        deletions: 18,
      },
      {
        path: "src/features/chat/acp/turnViewModel.tsx",
        additions: 32,
        deletions: 6,
      },
      {
        path: "src/features/chat/acp/TurnEditSummary.tsx",
        additions: 24,
        deletions: 12,
      },
    ];

    const turn1 = {
      id: turn1Id,
      sessionId: session.id,
      runtimeEpoch: session.runtimeEpoch!,
      ordinal: 1,
      state: "completed" as const,
      revision: "2" as never,
      createdAt: now + 1_000,
      updatedAt: now + 6_000,
      terminalAt: now + 6_000,
      activities: [],
      items: [
        {
          id: "t1-prompt" as never,
          projectId: base.projectId,
          chatId: base.chatId,
          sessionId: session.id,
          turnId: turn1Id,
          runtimeEpoch: session.runtimeEpoch!,
          ordinal: 1,
          origin: "primary" as const,
          activityId: null,
          lifecycle: "completed" as const,
          revision: "1" as never,
          createdAt: now + 1_000,
          updatedAt: now + 1_000,
          terminalAt: now + 1_000,
          kind: "text" as const,
          toolState: null,
          payload: {
            role: "user" as const,
            text: "Anchor the changed-files summary per turn instead of at the bottom of the transcript.",
          },
        },
        ...files.map((file, index) => ({
          id: `t1-diff-${index + 1}` as never,
          projectId: base.projectId,
          chatId: base.chatId,
          sessionId: session.id,
          turnId: turn1Id,
          runtimeEpoch: session.runtimeEpoch!,
          ordinal: 2 + index,
          origin: "primary" as const,
          activityId: null,
          lifecycle: "completed" as const,
          revision: "1" as never,
          createdAt: now + 2_000 + index * 500,
          updatedAt: now + 2_500 + index * 500,
          terminalAt: now + 2_500 + index * 500,
          kind: "fileChangeDiff" as const,
          toolState: null,
          payload: {
            truncated: false,
            changes: [
              {
                resource: {
                  kind: "resource" as const,
                  resource: { rootId, relativePath: file.path },
                },
                operation: "updated" as const,
                originalResource: null,
                summary: `Updated ${file.path}`,
                additions: file.additions,
                deletions: file.deletions,
                pairState: "available" as const,
                snapshotRevision: "1",
                contentDigest: "a".repeat(64),
                oldBytes: 1200,
                newBytes: 1320,
              },
            ],
          },
        })),
        {
          id: "t1-answer" as never,
          projectId: base.projectId,
          chatId: base.chatId,
          sessionId: session.id,
          turnId: turn1Id,
          runtimeEpoch: session.runtimeEpoch!,
          ordinal: 10,
          origin: "primary" as const,
          activityId: null,
          lifecycle: "completed" as const,
          revision: "1" as never,
          createdAt: now + 5_000,
          updatedAt: now + 6_000,
          terminalAt: now + 6_000,
          kind: "text" as const,
          toolState: null,
          payload: {
            role: "assistant" as const,
            text: "Moved the changed-files summary card into each editing turn footer while keeping background terminals in the composer dock.",
          },
        },
      ],
    };

    const turn2 = {
      id: turn2Id,
      sessionId: session.id,
      runtimeEpoch: session.runtimeEpoch!,
      ordinal: 2,
      state: "running" as const,
      revision: "2" as never,
      createdAt: now + 10_000,
      updatedAt: now + 19_000,
      terminalAt: null,
      activities: [],
      items: [
        {
          id: "t2-prompt" as never,
          projectId: base.projectId,
          chatId: base.chatId,
          sessionId: session.id,
          turnId: turn2Id,
          runtimeEpoch: session.runtimeEpoch!,
          ordinal: 1,
          origin: "primary" as const,
          activityId: null,
          lifecycle: "completed" as const,
          revision: "1" as never,
          createdAt: now + 10_000,
          updatedAt: now + 10_000,
          terminalAt: now + 10_000,
          kind: "text" as const,
          toolState: null,
          payload: {
            role: "user" as const,
            text: "Explain how Review scope resolves when a follow-up turn runs.",
          },
        },
        {
          id: "t2-thought" as never,
          projectId: base.projectId,
          chatId: base.chatId,
          sessionId: session.id,
          turnId: turn2Id,
          runtimeEpoch: session.runtimeEpoch!,
          ordinal: 2,
          origin: "primary" as const,
          activityId: null,
          lifecycle: "streaming" as const,
          revision: "2" as never,
          createdAt: now + 11_000,
          updatedAt: now + 19_000,
          terminalAt: null,
          kind: "thoughtSummary" as const,
          toolState: null,
          payload: {
            summary:
              "Inspecting agentChangesState and ChangesSurface scope selection...",
          },
        },
      ],
    };

    fixture.publishJourneyPage({
      ...base,
      projectionRevision: "3" as never,
      sessions: [{ ...session, projectionRevision: "3" as never }],
      turns: [turn1, turn2],
    });
  }, JOURNEY_IDS);
  await settleRender(page, true);
}

export function registerAgentTurnEditSummaryScenario() {
  test("per-turn changed-files card stays anchored in Turn 1 above a streaming read-only Turn 2", async ({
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
    const alpha = pane(page, "Alpha");

    await seedEditingTurnAndStreamingFollowUp(page);

    const turn1 = alpha.getByRole("region", { name: "Turn 1", exact: true });
    const turn2 = alpha.getByRole("region", { name: "Turn 2", exact: true });
    const allCards = alpha.locator(".acp-file-changes");
    const turn1Card = turn1.locator(".acp-file-changes");
    const composer = alpha.locator("form.composer");

    await expect(turn1).toBeVisible();
    await expect(turn2).toBeVisible();
    await expect(turn2).toHaveAttribute("data-turn-state", "running");
    await expect(allCards).toHaveCount(1);
    await expect(turn1Card).toHaveCount(1);
    await expect(turn2.locator(".acp-file-changes")).toHaveCount(0);
    await expect(
      alpha.locator(".chat-edit-summary-zone .acp-file-changes"),
    ).toHaveCount(0);

    const pill = turn1Card.getByRole("button", { name: /3 files changed/ });
    await expect(pill).toBeVisible();
    await expect(pill).toHaveAttribute("aria-expanded", "false");
    await expect(
      turn1Card.getByRole("button", { name: "Review", exact: true }),
    ).toBeVisible();

    const assertAnchoredAboveTurn2 = async () => {
      const cardBox = await box(turn1Card);
      const turn2Box = await box(turn2);
      const composerBox = await box(composer);
      // Turn 1's card must sit strictly above Turn 2, never pushed below it.
      expect(cardBox.y + cardBox.height).toBeLessThanOrEqual(turn2Box.y + 4);
      // Turn 2 must sit between Turn 1's card and the composer (no sticky footer).
      expect(turn2Box.y + turn2Box.height).toBeLessThanOrEqual(
        composerBox.y + 4,
      );
      expect(cardBox.y + cardBox.height).toBeLessThan(composerBox.y - 24);
      // No horizontal clipping on the card.
      const overflow = await turn1Card.evaluate(
        (node) => node.scrollWidth - node.clientWidth,
      );
      expect(overflow).toBeLessThanOrEqual(1);
    };

    await assertAnchoredAboveTurn2();
    await capture("desktop-1400x900-collapsed", "desktop-1400x900.png");

    // Expand Turn 1's card and verify file chips + geometry stay above Turn 2.
    await pill.click();
    await expect(pill).toHaveAttribute("aria-expanded", "true");
    await expect(turn1Card.locator("li")).toHaveCount(3);
    await expect(turn1Card.getByText("AcpChatPresentation.tsx")).toBeVisible();
    await assertAnchoredAboveTurn2();
    await capture("desktop-1400x900-expanded", "desktop-1400x900-expanded.png");

    // Clicking Review opens right-pane Changes without leaving Turn 1's card unanchored.
    await turn1Card
      .getByRole("button", { name: "Review", exact: true })
      .click();
    const changesPane = page.getByRole("region", { name: "Chat changes" });
    await expect(changesPane).toBeVisible();
    await capture("desktop-1400x900-review", "desktop-1400x900-review.png");

    // Collapse back and hide right pane to verify narrow viewport layout.
    await pill.click();
    await expect(pill).toHaveAttribute("aria-expanded", "false");
    const hidePane = page.getByRole("button", {
      name: "Hide files and preview",
    });
    if (await hidePane.isVisible()) await hidePane.click();

    await page.setViewportSize({ width: 960, height: 760 });
    await settleRender(page);
    await assertAnchoredAboveTurn2();
    await capture("narrow-960x760-collapsed", "narrow-960x760.png");
  });
}

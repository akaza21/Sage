import { expect, test } from "@playwright/test";

import {
  audit,
  expectRequestCount,
  expectRunningComposerReadyToQueue,
  focusPane,
  JOURNEY_IDS,
  openJourney,
  pane,
  runEvent,
  screenshotEvidence,
  settleRender,
  expectTurnState,
} from "./agentTurnJourneyBrowser";
import {
  expectActionIdentityEvidence,
  expectRecoveryIdentityEvidence,
} from "./agentTurnJourneyEvidence";
import { MAX_SCRIPTED_EVENTS } from "./agentTurnJourneyLimits";
import { MAX_CHAT_COMPOSER_BYTES } from "../../../src/domain/chatOwnership";

export function registerAgentTurnActionScenarios() {
  test("same-Chat duplicate is visibly rejected while a second Chat sends and cancellation converges", async ({
    page,
  }, testInfo) => {
    await openJourney(page);
    const evidence = screenshotEvidence(testInfo, page);
    const alpha = pane(page, "Alpha");
    const alphaComposer = alpha.getByRole("combobox", {
      name: "Message agent",
    });
    const alphaSend = alpha.getByRole("button", { name: "Send message" });
    const beta = await focusPane(page, "Beta");
    const betaComposer = beta.getByRole("combobox", { name: "Message agent" });
    await betaComposer.fill("Preserve this Beta draft");
    await focusPane(page, "Alpha");
    // AP-A1: one Chat in the centre; Beta's draft is proven on return.
    await expect(beta).toHaveCount(0);

    await alphaComposer.fill("Run Alpha once");
    await alphaSend.click();
    await expect(alphaComposer).toHaveValue("");
    await expect(alphaComposer).toBeEnabled();
    await expect(alphaComposer).toBeFocused();
    // The emptied composer disables Send while the first send is pending, and
    // keeps Send disabled even after retyping the prompt.
    await expect(alphaSend).toBeDisabled();
    await alphaComposer.fill("Run Alpha once");
    await expect(alphaSend).toBeDisabled();
    await expect(
      alpha.getByText("Wait for the current action to finish.", {
        exact: true,
      }),
    ).toBeVisible();
    await expect(beta).toHaveCount(0);
    await evidence("alpha-send-pending");

    await alphaSend.click({ force: true });
    await expectRequestCount(page, "sendRequests", 1);
    await expect(
      alpha.getByText("Wait for the current action to finish.", {
        exact: true,
      }),
    ).toBeVisible();
    await alphaComposer.fill("");

    await runEvent(page, {
      type: "resolveSend",
      chat: "alpha",
      state: "sending",
    });
    await expectTurnState(page, alpha, 1, "sending");
    await evidence("alpha-sending");

    await runEvent(page, { type: "publish", chat: "alpha", state: "running" });
    await expectTurnState(page, alpha, 1, "running");
    await expectRunningComposerReadyToQueue(alpha);
    await expectRequestCount(page, "sendRequests", 1);
    await evidence("alpha-running");

    await focusPane(page, "Beta");
    expect((await audit(page)).workbench).toMatchObject({
      projectId: JOURNEY_IDS.projectA,
      activeTabId: JOURNEY_IDS.beta,
      projectTransitioning: false,
      selectedHarnessId: "journey-acp",
      selectedModelId: "journey-model",
      models: [{ id: "journey-model" }],
      harnessDiscoveryPhase: "ready",
      betaProjectionChatId: JOURNEY_IDS.beta,
    });
    await expect(betaComposer).toHaveValue("Preserve this Beta draft");
    await betaComposer.fill("Run Beta independently");
    await beta.getByRole("button", { name: "Send message" }).click();
    await expect(betaComposer).toBeEnabled();
    await expect(betaComposer).toBeFocused();
    await expectRequestCount(page, "sendRequests", 2);
    await runEvent(page, {
      type: "resolveSend",
      chat: "beta",
      state: "sending",
    });
    await runEvent(page, { type: "publish", chat: "beta", state: "running" });
    await expectTurnState(page, beta, 1, "running");
    await evidence("independent-beta-running");

    await focusPane(page, "Alpha");
    await expectTurnState(page, alpha, 1, "running");
    await expectRunningComposerReadyToQueue(alpha);
    await alpha.getByRole("button", { name: "Cancel turn" }).click();
    await expect(alphaComposer).toBeEnabled();
    await expect(alphaSend).toBeDisabled();
    await expect(
      alpha.getByRole("button", { name: "Cancel turn" }),
    ).toBeDisabled();
    await expectRequestCount(page, "cancelRequests", 1);
    await evidence("alpha-cancel-pending");
    await runEvent(page, { type: "resolveCancel", chat: "alpha" });
    await expectTurnState(page, alpha, 1, "cancelling");
    await evidence("alpha-cancelling");
    await runEvent(page, {
      type: "publish",
      chat: "alpha",
      state: "cancelled",
    });
    await expectTurnState(page, alpha, 1, "cancelled");
    await expect(alphaComposer).toBeEnabled();
    await focusPane(page, "Beta");
    await expectTurnState(page, beta, 1, "running");
    await evidence("alpha-cancelled-beta-unaffected");

    const result = await audit(page);
    expect(result.eventCount).toBeLessThanOrEqual(MAX_SCRIPTED_EVENTS);
    expect(result.pendingCalls).toBe(0);
    expect(result.sendRequests).toHaveLength(2);
    expect(result.cancelRequests).toHaveLength(1);
    expectActionIdentityEvidence(result);
  });

  test("definite non-dispatch restores once while deliveryUnknown never restores or replays", async ({
    page,
  }, testInfo) => {
    await openJourney(page);
    const evidence = screenshotEvidence(testInfo, page);
    const alpha = pane(page, "Alpha");
    const composer = alpha.getByRole("combobox", { name: "Message agent" });

    await composer.fill("Restore this exact prompt");
    await alpha.getByRole("button", { name: "Send message" }).click();
    await expect(composer).toHaveValue("");
    await runEvent(page, {
      type: "rejectSend",
      chat: "alpha",
      certainty: "definite",
    });
    // The shared Notice prefixes its severity for screen readers.
    await expect(alpha.getByRole("alert")).toHaveText(
      "Error: The prompt was definitely not dispatched.",
    );
    await expect(composer).toHaveValue("Restore this exact prompt");
    await evidence("definite-nondispatch-restored");

    await settleRender(page, true);
    const afterFailure = await audit(page);
    const alphaHistory = afterFailure.composerHistory.filter(
      (entry) => entry.chatId === JOURNEY_IDS.alpha,
    );
    expect(alphaHistory.slice(-3)).toEqual([
      { chatId: JOURNEY_IDS.alpha, text: "Restore this exact prompt" },
      { chatId: JOURNEY_IDS.alpha, text: "" },
      { chatId: JOURNEY_IDS.alpha, text: "Restore this exact prompt" },
    ]);

    await composer.fill("Uncertain delivery prompt");
    await alpha.getByRole("button", { name: "Send message" }).click();
    await runEvent(page, {
      type: "resolveSend",
      chat: "alpha",
      state: "deliveryUnknown",
    });
    await expectTurnState(page, alpha, 1, "deliveryUnknown");
    await expect(
      alpha.getByRole("region", { name: "Turn 1", exact: true }),
    ).toContainText("Uncertain delivery prompt");
    await expect(
      alpha.getByRole("button", { name: "Cancel turn" }),
    ).toHaveCount(0);
    await expect(composer).toBeEnabled();
    await expect(composer).toHaveValue("");
    await evidence("delivery-unknown-attention");

    await page.clock.runFor(500);
    await settleRender(page);
    const result = await audit(page);
    expect(result.sendRequests).toHaveLength(2);
    expect(result.sendRequests[1]).toMatchObject({
      chatId: JOURNEY_IDS.alpha,
      sessionId: "journey-session-alpha",
      runtimeEpoch: "11",
      prompt: "Uncertain delivery prompt",
    });
    expect(result.composerHistory.at(-1)).toEqual({
      chatId: JOURNEY_IDS.alpha,
      text: "",
    });
    expect(result.eventCount).toBeLessThanOrEqual(MAX_SCRIPTED_EVENTS);
    expectRecoveryIdentityEvidence(result);
  });

  test("an over-cap paste or edit is announced and never silently drops the draft", async ({
    page,
  }) => {
    await openJourney(page);
    const alpha = pane(page, "Alpha");
    const composer = alpha.getByRole("combobox", { name: "Message agent" });
    await composer.fill("Keep this draft");
    // A native chat loads the paste part at once; its polite notices sit
    // under the paste notice id the field names, and it then takes
    // over-cap pastes.
    const notices = alpha.locator(
      '[id$="-disabled-reason-paste"] > [aria-live=polite]',
    );
    await expect(notices).toBeAttached();
    // A real clipboard paste event, larger than the composer's byte cap.
    const inserted = await composer.evaluate((area, text) => {
      const data = new DataTransfer();
      data.setData("text/plain", text);
      return area.dispatchEvent(
        new ClipboardEvent("paste", {
          clipboardData: data,
          bubbles: true,
          cancelable: true,
        }),
      );
    }, "log line\n".repeat(2048));
    expect(inserted).toBe(false);
    await expect(composer).toHaveValue("Keep this draft");
    // The web build has no native attachment store, so it says why.
    await expect(notices).toHaveText(/Nothing was pasted\.$/);
    await expect(alpha.getByText(/Nothing was pasted\.$/)).toBeVisible();

    await composer.fill("a".repeat(MAX_CHAT_COMPOSER_BYTES + 1));
    await expect(composer).toHaveValue("Keep this draft");
    await expect(notices).toHaveText(
      /^Messages hold up to 16 KB of typed text/,
    );
    await expect(
      alpha.getByText(/^Messages hold up to 16 KB of typed text/),
    ).toBeVisible();
  });
}

import { describe, expect, it } from "vitest";

import { safeItem } from "./acpDesktopResponseItems";

describe("cancelled permission projection", () => {
  it("preserves offered option kinds for a waiting permission", () => {
    const item = safeItem({
      id: "item-offered",
      projectId: "project-one",
      chatId: "chat-one",
      sessionId: "session-one",
      turnId: "turn-one",
      activityId: null,
      runtimeEpoch: "1",
      revision: "1",
      ordinal: 1,
      origin: "primary",
      kind: "permissionRequest",
      lifecycle: "streaming",
      toolState: "waitingForApproval",
      createdAt: 1,
      updatedAt: 1,
      terminalAt: null,
      payload: {
        requestId: "request-one",
        state: "received",
        label: "Permission request",
        summary: "A command",
        offeredOptionKinds: ["reject_once"],
      },
    });
    expect(
      item?.kind === "permissionRequest" && item.payload.offeredOptionKinds,
    ).toEqual(["reject_once"]);
  });
  it("carries the harness's always-allow scopes and reason flag, refusing malformed scopes", () => {
    const item = (alwaysAllowScopes: unknown) =>
      safeItem({
        id: "item-scoped",
        projectId: "project-one",
        chatId: "chat-one",
        sessionId: "session-one",
        turnId: "turn-one",
        activityId: null,
        runtimeEpoch: "1",
        revision: "1",
        ordinal: 1,
        origin: "primary",
        kind: "permissionRequest",
        lifecycle: "streaming",
        toolState: "waitingForApproval",
        createdAt: 1,
        updatedAt: 1,
        terminalAt: null,
        payload: {
          requestId: "request-one",
          state: "received",
          label: "Permission request",
          summary: "A command",
          offeredOptionKinds: ["allow_always"],
          alwaysAllowScopes,
          acceptsDenyReason: true,
        },
      });
    const scopes = [
      { id: "session", label: "Yes, and don't ask again this session" },
      { id: "execpolicy", label: "Yes, and always allow commands like this" },
    ];
    const scoped = item(scopes);
    expect(
      scoped?.kind === "permissionRequest" && scoped.payload.alwaysAllowScopes,
    ).toEqual(scopes);
    expect(
      scoped?.kind === "permissionRequest" && scoped.payload.acceptsDenyReason,
    ).toBe(true);
    const unscoped = item(undefined);
    expect(
      unscoped?.kind === "permissionRequest" &&
        "alwaysAllowScopes" in unscoped.payload,
    ).toBe(false);
    for (const malformed of [
      Array.from({ length: 5 }, (_, index) => ({
        id: `s${index}`,
        label: "x",
      })),
      [{ id: "", label: "x" }],
      [{ id: "s", label: "x".repeat(129) }],
      "session",
    ])
      expect(item(malformed)).toBeNull();
  });
  it("carries the answers the host kept and refuses malformed ones", () => {
    const item = (answers: unknown) =>
      safeItem({
        id: "item-answered",
        projectId: "project-one",
        chatId: "chat-one",
        sessionId: "session-one",
        turnId: "turn-one",
        activityId: null,
        runtimeEpoch: "1",
        revision: "2",
        ordinal: 1,
        origin: "primary",
        kind: "permissionRequest",
        lifecycle: "completed",
        toolState: "completed",
        createdAt: 1,
        updatedAt: 2,
        terminalAt: 2,
        payload: {
          requestId: "request-one",
          state: "resolvedAllowed",
          label: "Question",
          summary: "Answer the agent's questions",
          answers,
        },
      });
    const kept = [
      { questionId: "framework", selectedOption: "Vitest" },
      { questionId: "areas", selectedOptions: ["api", "ui"] },
      { questionId: "note", text: "run the slow suite too" },
    ];
    const answered = item(kept);
    expect(
      answered?.kind === "permissionRequest" && answered.payload.answers,
    ).toEqual(kept);
    for (const malformed of [
      [{ selectedOption: "Vitest" }],
      [{ questionId: "a", selectedOptions: "api" }],
      Array.from({ length: 9 }, (_, index) => ({ questionId: `q${index}` })),
    ])
      expect(item(malformed)).toBeNull();
  });
  it("preserves browser permission source", () => {
    const item = safeItem({
      id: "item-browser",
      projectId: "project-one",
      chatId: "chat-one",
      sessionId: "session-one",
      turnId: "turn-one",
      activityId: null,
      runtimeEpoch: "1",
      revision: "1",
      ordinal: 1,
      origin: "primary",
      kind: "permissionRequest",
      lifecycle: "streaming",
      toolState: "waitingForApproval",
      createdAt: 1,
      updatedAt: 1,
      terminalAt: null,
      payload: {
        requestId: "request-one",
        state: "received",
        label: "Browser permission",
        summary: "Read page",
        source: "browser",
      },
    });
    expect(item?.kind === "permissionRequest" && item.payload.source).toBe(
      "browser",
    );
  });
  it("decodes truthful cancelled state without adding a presentation action", () => {
    const item = safeItem({
      id: "item-cancelled",
      projectId: "project-one",
      chatId: "chat-one",
      sessionId: "session-one",
      turnId: "turn-one",
      activityId: null,
      runtimeEpoch: "1",
      revision: "2",
      ordinal: 1,
      origin: "primary",
      kind: "permissionRequest",
      lifecycle: "completed",
      toolState: "cancelled",
      createdAt: 1,
      updatedAt: 2,
      terminalAt: 2,
      payload: {
        requestId: "request-one",
        state: "cancelled",
        label: "Permission request",
        summary: "Cancelled with the Turn",
      },
    });

    expect(item?.kind).toBe("permissionRequest");
    expect(item?.kind === "permissionRequest" && item.payload.state).toBe(
      "cancelled",
    );
  });
});

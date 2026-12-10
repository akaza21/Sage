import { describe, expect, it } from "vitest";
import type { AcpChatPage, AcpItem } from "../../../../domain/acp";
import { safeProjectionDelta } from "../../../../services/acpDesktopProjection";
import { applyDeltaToPage } from "./acpProjectionDelta";

function makePage(items: AcpItem[]): AcpChatPage {
  return {
    projectId: "proj-1" as never,
    chatId: "chat-1" as never,
    title: "Chat",
    projectionRevision: "1" as never,
    currentSessionId: "sess-1" as never,
    sessions: [],
    turns: [
      {
        id: "turn-1" as never,
        sessionId: "sess-1" as never,
        runtimeEpoch: "1" as never,
        ordinal: 0,
        state: "running",
        revision: "1" as never,
        createdAt: 1,
        updatedAt: 1,
        terminalAt: null,
        items,
        activities: [],
        browserOperations: [],
        browserOperationsCollapsed: 0,
      },
    ],
    nextCursor: null,
  };
}

function textItem(text: string, revision = "1"): AcpItem {
  return {
    id: "item-1" as never,
    projectId: "proj-1" as never,
    chatId: "chat-1" as never,
    sessionId: "sess-1" as never,
    turnId: "turn-1" as never,
    runtimeEpoch: "1" as never,
    ordinal: 0,
    origin: "primary",
    activityId: null,
    lifecycle: "streaming",
    revision: revision as never,
    createdAt: 1,
    updatedAt: 1,
    terminalAt: null,
    toolState: null,
    kind: "text",
    payload: { role: "assistant", text },
  };
}

function thoughtItem(summary: string, revision = "1"): AcpItem {
  return {
    id: "th-1" as never,
    projectId: "proj-1" as never,
    chatId: "chat-1" as never,
    sessionId: "sess-1" as never,
    turnId: "turn-1" as never,
    runtimeEpoch: "1" as never,
    ordinal: 1,
    origin: "primary",
    activityId: null,
    lifecycle: "streaming",
    revision: revision as never,
    createdAt: 1,
    updatedAt: 1,
    terminalAt: null,
    toolState: null,
    kind: "thoughtSummary",
    payload: { summary },
  };
}

describe("append-only streaming deltas", () => {
  it("decodes and applies UTF-16 offset text and thought appends", () => {
    const start = makePage([textItem("Hi 🚀"), thoughtItem("Check")]);
    const rawDelta = {
      projectId: "proj-1",
      chatId: "chat-1",
      sessionId: "sess-1",
      projectionRevision: "2",
      turnId: "turn-1",
      items: [],
      itemAppends: [
        {
          itemId: "item-1",
          revision: "2",
          field: "text",
          offset: 5, // "Hi 🚀".length === 5 in UTF-16
          appendText: " world",
          updatedAt: 2,
        },
        {
          itemId: "th-1",
          revision: "2",
          field: "summary",
          offset: 5,
          appendText: "ing",
          updatedAt: 2,
        },
      ],
    };
    const decoded = safeProjectionDelta(rawDelta);
    expect(decoded).not.toBeNull();
    const patched = applyDeltaToPage(start, decoded!);
    expect(patched).not.toBeNull();
    const items = patched!.turns[0]!.items;
    expect(items[0]).toMatchObject({
      revision: "2",
      payload: { text: "Hi 🚀 world" },
    });
    expect(items[1]).toMatchObject({
      revision: "2",
      payload: { summary: "Checking" },
    });
  });

  it("falls back to null (requiresRefresh) on offset mismatch or missing item", () => {
    const start = makePage([textItem("Hello")]);
    const wrongOffset = safeProjectionDelta({
      projectId: "proj-1",
      chatId: "chat-1",
      sessionId: "sess-1",
      projectionRevision: "2",
      turnId: "turn-1",
      items: [],
      itemAppends: [
        {
          itemId: "item-1",
          revision: "2",
          field: "text",
          offset: 99,
          appendText: "!",
          updatedAt: 2,
        },
      ],
    });
    expect(wrongOffset).not.toBeNull();
    expect(applyDeltaToPage(start, wrongOffset!)).toBeNull();

    const missingItem = safeProjectionDelta({
      projectId: "proj-1",
      chatId: "chat-1",
      sessionId: "sess-1",
      projectionRevision: "2",
      turnId: "turn-1",
      items: [],
      itemAppends: [
        {
          itemId: "item-missing",
          revision: "2",
          field: "text",
          offset: 0,
          appendText: "x",
          updatedAt: 2,
        },
      ],
    });
    expect(applyDeltaToPage(start, missingItem!)).toBeNull();
  });

  it("rejects empty delta with neither items nor itemAppends", () => {
    expect(
      safeProjectionDelta({
        projectId: "proj-1",
        chatId: "chat-1",
        sessionId: "sess-1",
        projectionRevision: "2",
        turnId: "turn-1",
        items: [],
      }),
    ).toBeNull();
  });
});

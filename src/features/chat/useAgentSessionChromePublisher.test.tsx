import { renderHook } from "@testing-library/react";
import { createRef } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { AgentSessionChrome } from "../../app/chat/agentChatOwner";
import type { AcpChatPage } from "../../domain/acp";
import type { ChatMessage } from "../../domain/workbench";
import { useSideChatState } from "../../shared/state/sideChatState";
import { useAgentSessionChromePublisher } from "./useAgentSessionChromePublisher";

afterEach(() => {
  useSideChatState.setState({ sides: [] });
});

function makePage(rev: number): AcpChatPage {
  return {
    chatId: "chat-1",
    projectId: "proj-1",
    projectionRevision: rev,
    currentSessionId: "sess-1",
    sessions: [],
    turns: [],
    hasOlder: false,
  } as unknown as AcpChatPage;
}

describe("useAgentSessionChromePublisher", () => {
  it("does not republish on unrelated acpPage/messages projection refreshes and reads latest via getters", () => {
    const published: Array<[string, AgentSessionChrome | null]> = [];
    const publish = vi.fn(
      (chatId: string, chrome: AgentSessionChrome | null) => {
        published.push([chatId, chrome]);
      },
    );
    const actions = { closeSession: vi.fn(), endSession: vi.fn() };
    const composerRef = createRef<HTMLTextAreaElement>();
    const page1 = makePage(1);
    const page2 = makePage(2);
    const msgs1: ChatMessage[] = [];
    const msgs2: ChatMessage[] = [];

    const { rerender, unmount } = renderHook(
      ({
        acpPage,
        messages,
        harnessStatus = "Running",
        busy = true,
      }: {
        acpPage: AcpChatPage | null;
        messages: readonly ChatMessage[];
        harnessStatus?: string;
        busy?: boolean;
      }) =>
        useAgentSessionChromePublisher(
          publish,
          "chat-1",
          "chat-1",
          {
            harnessStatus,
            canCloseSession: true,
            canEndSession: true,
            busy,
            acpPage,
            messages,
          },
          actions,
          composerRef,
        ),
      {
        initialProps: {
          acpPage: page1 as AcpChatPage | null,
          messages: msgs1 as readonly ChatMessage[],
          harnessStatus: "Running",
          busy: true,
        },
      },
    );

    expect(publish).toHaveBeenCalledTimes(1);
    const currentChrome = published[0]![1]!;
    expect(currentChrome.acpPage).toBe(page1);
    expect(currentChrome.messages).toBe(msgs1);

    // Streaming projection updates with unchanged chrome primitives -> 0 publishes!
    rerender({
      acpPage: page2,
      messages: msgs2,
      harnessStatus: "Running",
      busy: true,
    });
    expect(publish).toHaveBeenCalledTimes(1);
    expect(currentChrome.acpPage).toBe(page2);
    expect(currentChrome.messages).toBe(msgs2);

    // Primitive change publishes directly without null-then-reset churn.
    rerender({
      acpPage: page2,
      messages: msgs2,
      harnessStatus: "Ready",
      busy: false,
    });
    expect(publish).toHaveBeenCalledTimes(2);
    expect(published[1]![1]).not.toBeNull();
    expect(published[1]![1]!.harnessStatus).toBe("Ready");
    expect(published[1]![1]!.busy).toBe(false);

    // Teardown publishes null once on unmount.
    unmount();
    expect(publish).toHaveBeenCalledTimes(3);
    expect(published[2]).toEqual(["chat-1", null]);
  });

  it("clears previous chat chrome on chatId switch and when hidden", () => {
    const publish = vi.fn();
    const actions = { closeSession: vi.fn(), endSession: vi.fn() };
    const composerRef = createRef<HTMLTextAreaElement>();
    const page1 = makePage(1);

    const { rerender } = renderHook(
      ({ chatId, activeChatId }: { chatId: string; activeChatId: string }) =>
        useAgentSessionChromePublisher(
          publish,
          chatId,
          activeChatId,
          {
            harnessStatus: "Ready",
            canCloseSession: true,
            canEndSession: true,
            busy: false,
            acpPage: page1,
            messages: [],
          },
          actions,
          composerRef,
        ),
      { initialProps: { chatId: "chat-1", activeChatId: "chat-1" } },
    );
    expect(publish).toHaveBeenCalledTimes(1);

    rerender({ chatId: "chat-1", activeChatId: "chat-2" });
    expect(publish).toHaveBeenLastCalledWith("chat-1", null);

    rerender({ chatId: "chat-2", activeChatId: "chat-2" });
    expect(publish).toHaveBeenLastCalledWith("chat-2", expect.any(Object));
  });
});

import { render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { AgentSessionChrome } from "../../shared/state/agentChatOwner";
import { useWorkbenchStore } from "../../app/store";
import { settleLazyModules } from "../../test/settleLazyModules";
import type { WorkbenchTab } from "../../domain/chat";
import type { ChatLiveSnapshot } from "../../features/chat/acp/projection/chatLiveSnapshot";
import { AgentChatCenterHeader } from "./AgentChatCenterHeader";
import { chatTab } from "../../test/__tests__/factories";

vi.mock("../../features/chat/transcript/transcriptLazy", () => ({
  TranscriptPart: ({ chatId }: { chatId: string }) => (
    <span>Side tab {chatId}</span>
  ),
}));

const snapshot = (chatId: string, working: boolean): ChatLiveSnapshot => ({
  chatId,
  statusLabel: working ? "Working" : "Idle",
  statusTone: working ? "working" : "idle",
  latestText: "",
  streaming: false,
  waiting: false,
  working,
});

vi.mock("../../features/chat/acp/projection/useAcpChatLiveSnapshot", () => ({
  useAcpChatLiveSnapshot: (chatId: string) => snapshot(chatId, true),
}));

const initialState = useWorkbenchStore.getState();
const parent: WorkbenchTab = chatTab("chat:parent", { title: "Parent task" });
const side: WorkbenchTab = { ...parent, id: "side-1", title: "Side chat" };

function chrome(chatId: string, harnessStatus: string): AgentSessionChrome {
  return {
    chatId,
    harnessStatus,
    canCloseSession: true,
    canEndSession: false,
    busy: false,
    acpPage: null,
    messages: [],
    actions: {
      current: {
        closeSession: vi.fn(),
        endSession: vi.fn(),
        focusComposer: vi.fn(),
      },
    },
  };
}

beforeEach(() => {
  useWorkbenchStore.setState({
    project: { id: "project-a", name: "Sage", roots: [] },
    projects: [{ id: "project-a", name: "Sage", roots: [] }],
    tabs: [parent, side],
    activeTabId: side.id,
  } as never);
});

afterEach(() => {
  useWorkbenchStore.setState(initialState, true);
});

it("keeps the parent's own live session chrome while its side chat is focused", async () => {
  render(
    <AgentChatCenterHeader
      tabs={[parent, side]}
      paneIds={[parent.id, side.id]}
      focusedId={side.id}
      focusedSnapshot={snapshot(side.id, false)}
      chatCount={1}
      sessionChromeById={{
        [parent.id]: chrome(parent.id, "Parent live"),
        [side.id]: chrome(side.id, "Side live"),
      }}
      splitPercent={57}
    />,
  );
  await settleLazyModules();
  expect(screen.getByRole("status")).toHaveAccessibleName(
    "Chat status: Working",
  );
  expect(screen.getByLabelText("Harness status: Parent live")).toBeVisible();
  expect(screen.queryByLabelText("Harness status: Side live")).toBeNull();
  expect(screen.getByRole("button", { name: "Overview" })).toBeVisible();
  expect(screen.queryByRole("button", { name: /Chat actions for/ })).toBeNull();
});

it("shows no session chrome the parent did not publish", async () => {
  render(
    <AgentChatCenterHeader
      tabs={[parent, side]}
      paneIds={[parent.id, side.id]}
      focusedId={side.id}
      focusedSnapshot={snapshot(side.id, false)}
      chatCount={1}
      sessionChromeById={{ [side.id]: chrome(side.id, "Side live") }}
      splitPercent={57}
    />,
  );
  await settleLazyModules();
  expect(screen.queryByLabelText(/^Harness status:/)).toBeNull();
  expect(screen.getByRole("button", { name: "Overview" })).toBeVisible();
  expect(screen.queryByRole("button", { name: /Chat actions for/ })).toBeNull();
});

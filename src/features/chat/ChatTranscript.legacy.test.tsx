import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { useWorkbenchStore } from "../../app/store";
import type { AcpChatPage } from "../../domain/acp";
import { settleLazyModules } from "../../test/settleLazyModules";
import { page } from "./acp/acpProjection.fixture";
import { ChatTranscript } from "./ChatTranscript";

/** A message from a chat that has no native session. */
const legacyMessage = {
  id: "message-legacy",
  sessionId: "session-legacy",
  sequence: 1,
  role: "assistant" as const,
  text: "legacy transcript",
  createdAt: 1,
};

const initialState = useWorkbenchStore.getState();
afterEach(() => {
  cleanup();
  useWorkbenchStore.setState(initialState, true);
});

function props(overrides: Partial<Parameters<typeof ChatTranscript>[0]>) {
  return {
    transcriptRef: { current: null },
    contentRef: { current: null },
    endRef: { current: null },
    onScroll: vi.fn(),
    projectTransitioning: false,
    project: { id: "project-1", name: "Sage" },
    useNativeAcp: true,
    page: null as AcpChatPage | null,
    focused: true,
    projectRoots: [],
    retentionIncomplete: false,
    onOpenResource: vi.fn(),
    hasEarlier: false,
    historyLoading: false,
    loadingEarlier: false,
    historyError: null as string | null,
    onLoadEarlier: vi.fn(),
    messages: [legacyMessage],
    developmentSimulator: false,
    showJumpToLatest: false,
    onJumpToLatest: vi.fn(),
    ...overrides,
  };
}

it("shows a native chat's loading state, never the legacy transcript, before its first page", async () => {
  const view = render(<ChatTranscript {...props({ pageExpected: true })} />);
  expect(screen.getByText("Loading chat history…")).toBeVisible();
  await settleLazyModules();
  view.rerender(
    <ChatTranscript
      {...props({
        pageExpected: true,
        page: { ...page("completed"), turns: [] },
      })}
    />,
  );
  await settleLazyModules();
  expect(screen.queryByText("legacy transcript")).toBeNull();
});

it("shows why a native chat's first page failed instead of waiting for it", async () => {
  render(
    <ChatTranscript
      {...props({ pageExpected: true, firstPageError: "Store unavailable" })}
    />,
  );
  expect(screen.getByRole("alert")).toHaveTextContent(
    "Chat history could not be loaded.",
  );
  fireEvent.click(screen.getByRole("button", { name: "Details" }));
  expect(screen.getByText("Store unavailable")).toBeVisible();
  expect(screen.queryByText("Loading chat history…")).toBeNull();
  await settleLazyModules();
  expect(screen.queryByText("legacy transcript")).toBeNull();
});

it("loads the legacy transcript for a chat without a native session", async () => {
  render(<ChatTranscript {...props({ useNativeAcp: false })} />);
  expect(await screen.findByText("legacy transcript")).toBeVisible();
});

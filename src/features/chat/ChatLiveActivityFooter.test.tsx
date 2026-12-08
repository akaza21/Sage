import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AcpChatPage } from "../../domain/acp/acpProjection";
import { useOverviewStore } from "../../shared/state/overviewStore";
import { ChatLiveActivityFooter } from "./ChatLiveActivityFooter";

const KEY_A = "0123456789abcdef01234567";

function makePage(overrides: Partial<AcpChatPage> = {}): AcpChatPage {
  return {
    projectId: "proj-1" as AcpChatPage["projectId"],
    chatId: "chat-1" as AcpChatPage["chatId"],
    currentSessionId: "sess-1" as AcpChatPage["currentSessionId"],
    usage: false,
    sessions: [
      {
        id: "sess-1" as AcpChatPage["currentSessionId"],
        bindingId: "claude-code-sdk",
        state: "ready",
        runtimeEpoch: 1,
        capabilities: {
          backgroundTaskOutputRead: true,
        },
      } as unknown as AcpChatPage["sessions"][number],
    ],
    turns: [],
    sessionSurface: null,
    goal: { kind: "unsupported" },
    ...overrides,
  } as AcpChatPage;
}

beforeEach(() => {
  useOverviewStore.setState({
    loadedPreferences: true,
    preferences: {
      ...useOverviewStore.getState().preferences,
      showActiveTasksFooter: true,
    },
  });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("ChatLiveActivityFooter", () => {
  it("persists post-turn while running background task, subagent, or goal exists and opens floating popover", async () => {
    const page = makePage({
      sessionSurface: {
        activities: [
          {
            key: KEY_A,
            kind: "backgroundTask",
            label: "Run cargo test",
            state: "running",
            progress: "Running 42 tests",
            commandLine: "cargo test --workspace",
            stoppable: true,
          },
        ],
      },
      turns: [
        {
          id: "turn-1",
          sessionId: "sess-1",
          status: "completed",
          items: [
            {
              id: "item-sub",
              kind: "collaboration",
              lifecycle: "completed",
              payload: {
                label: "Audit",
                agentKeys: ["agent-1"],
                receiverLabels: ["Security Auditor"],
                agentStates: [["agent-1", "running"]],
              },
            },
          ],
        } as unknown as AcpChatPage["turns"][number],
      ],
      goal: {
        kind: "goal",
        snapshot: {
          objective: "Zero clippy warnings",
          status: "active",
          progress: { iterations: 2 },
        },
      } as unknown as AcpChatPage["goal"],
    });

    render(<ChatLiveActivityFooter chatId="chat-1" page={page} />);
    const trigger = await screen.findByRole("button", {
      name: /1 task running, 1 subagent running, 1 active goal/i,
    });
    expect(trigger).toBeVisible();

    fireEvent.click(trigger);
    const dialog = await screen.findByRole("dialog", {
      name: "Running background activity",
    });
    expect(dialog).toBeVisible();
    expect(screen.getByText("Run cargo test")).toBeVisible();
    expect(screen.getByText("Security Auditor")).toBeVisible();
    expect(screen.getByText("Zero clippy warnings")).toBeVisible();

    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "Running background activity" }),
      ).toBeNull(),
    );
  });

  it("hides when showActiveTasksFooter preference is disabled", async () => {
    useOverviewStore.setState({
      loadedPreferences: true,
      preferences: {
        ...useOverviewStore.getState().preferences,
        showActiveTasksFooter: false,
      },
    });
    const page = makePage({
      sessionSurface: {
        activities: [
          {
            key: KEY_A,
            kind: "backgroundTask",
            label: "Dev server",
            state: "running",
            progress: null,
            stoppable: true,
          },
        ],
      },
    });

    render(<ChatLiveActivityFooter chatId="chat-1" page={page} />);
    await waitFor(() => expect(screen.queryByText(/task running/i)).toBeNull());
  });
});

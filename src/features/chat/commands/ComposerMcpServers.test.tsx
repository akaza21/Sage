import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  ProjectGeneration,
  RuntimeEpoch,
  SageAgentSessionId,
  SageChatId,
  SageProjectId,
} from "../../../domain/acp";
import type { AcpUsageRequest } from "../../../domain/acp/acpUsage";

const nativeEvents = await vi.hoisted(async () =>
  (await import("../../../test/__tests__/tauri")).createNativeEventMock(),
);
const ipc = vi.hoisted(() => ({
  inventories: [] as unknown[],
  reads: 0,
  listeners: nativeEvents.listeners,
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (command: string) => {
    if (command === "read_acp_mcp_servers") {
      ipc.reads += 1;
      return ipc.inventories.length > 1
        ? ipc.inventories.shift()!
        : ipc.inventories[0]!;
    }
    return null;
  }),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: nativeEvents.listen,
}));

import { ComposerMcpServers } from "./ComposerMcpServers";
import { useWorkbenchStore } from "../../../app/store";
import { AgentToolsContext } from "../../../shared/state/chatArtifactsStore";
import {
  clearTauriInternals,
  installTauriInternals,
} from "../../../test/__tests__/tauri";

const liveRequest: AcpUsageRequest = {
  projectId: "proj-1" as SageProjectId,
  projectGeneration: "0" as ProjectGeneration,
  chatId: "chat-1" as SageChatId,
  sessionId: "sess-1" as SageAgentSessionId,
  runtimeEpoch: "1" as RuntimeEpoch,
};

function inventory(connection: "signInRequired" | "connected") {
  return {
    servers: [
      {
        name: "github",
        title: "GitHub",
        version: "1.0.0",
        connection,
        auth: connection === "connected" ? "oAuth" : "signedOut",
        tools: connection === "connected" ? 4 : 0,
        resources: 0,
        error: null,
        origin: "https://api.githubcopilot.com",
      },
    ],
    truncated: false,
    actions: { reload: true, signIn: true, reconnect: false },
  };
}

function emit(event: string, payload: unknown) {
  for (const handler of ipc.listeners.get(event) ?? []) {
    handler({ payload });
  }
}

describe("ComposerMcpServers", () => {
  beforeEach(() => {
    installTauriInternals();
  });

  afterEach(() => {
    // Unmount before this nested teardown; the global cleanup runs after it.
    cleanup();
    clearTauriInternals();
    ipc.inventories = [];
    ipc.reads = 0;
    ipc.listeners.clear();
  });

  it("refreshes automatically when its live session emits an MCP change notice", async () => {
    ipc.inventories = [inventory("signInRequired"), inventory("connected")];
    render(<ComposerMcpServers request={liveRequest} />);

    await screen.findByText("Sign-in required");
    expect(ipc.reads).toBe(1);

    act(() => {
      emit("acp-mcp-changed-v1", {
        schemaVersion: 1,
        sageProjectId: "other-project",
        sageChatId: liveRequest.chatId,
        sageAgentSessionId: liveRequest.sessionId,
        runtimeEpoch: liveRequest.runtimeEpoch,
        revision: 1,
      });
    });
    expect(ipc.reads).toBe(1);

    act(() => {
      emit("acp-mcp-changed-v1", {
        schemaVersion: 1,
        sageProjectId: liveRequest.projectId,
        sageChatId: liveRequest.chatId,
        sageAgentSessionId: liveRequest.sessionId,
        runtimeEpoch: liveRequest.runtimeEpoch,
        revision: 1,
      });
    });

    await waitFor(() => expect(ipc.reads).toBe(2));
    await screen.findByText("Connected");
  });

  it("renders Open terminal as a compact button, opens the dock, and hands off `claude mcp` with native projectGeneration", async () => {
    const originalHandoff = useWorkbenchStore.getState().terminalHandoff;
    ipc.inventories = [
      {
        ...inventory("signInRequired"),
        actions: { reload: true, signIn: false, reconnect: false },
      },
    ];
    const launch = vi.fn();
    try {
      render(
        <AgentToolsContext.Provider
          value={{
            chatAvailable: true,
            terminalAvailable: true,
            launch,
          }}
        >
          <ComposerMcpServers
            request={{
              ...liveRequest,
              projectGeneration: "7" as ProjectGeneration,
            }}
          />
        </AgentToolsContext.Provider>,
      );

      const button = await screen.findByRole("button", {
        name: "Open terminal",
      });
      expect(button).toHaveClass("button", "button--compact");
      expect(button).not.toHaveClass("pill-button");

      fireEvent.click(button);
      expect(launch).toHaveBeenCalledExactlyOnceWith(
        "terminal",
        liveRequest.chatId,
      );
      const handoff = useWorkbenchStore.getState().terminalHandoff;
      expect(handoff).toMatchObject({
        projectId: liveRequest.projectId,
        projectGeneration: "7",
        chatId: liveRequest.chatId,
      });

      const type = vi.fn().mockResolvedValue(undefined);
      handoff?.run(type);
      expect(type).toHaveBeenCalledExactlyOnceWith("claude mcp");
      expect(useWorkbenchStore.getState().terminalHandoff).toBeNull();
    } finally {
      useWorkbenchStore.setState({ terminalHandoff: originalHandoff });
    }
  });
});

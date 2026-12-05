import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  ProjectGeneration,
  RuntimeEpoch,
  SageAgentSessionId,
  SageChatId,
  SageProjectId,
} from "../../domain/acp";
import type { AcpUsageRequest } from "../../domain/acpUsage";

const ipc = vi.hoisted(() => ({
  inventories: [] as unknown[],
  reads: 0,
  listeners: new Map<string, Set<(event: { payload: unknown }) => void>>(),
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
  listen: vi.fn(
    async (event: string, handler: (event: { payload: unknown }) => void) => {
      const set = ipc.listeners.get(event) ?? new Set();
      set.add(handler);
      ipc.listeners.set(event, set);
      return () => {
        set.delete(handler);
      };
    },
  ),
}));

import { ComposerMcpServers } from "./ComposerMcpServers";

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
    Object.defineProperty(window, "__TAURI_INTERNALS__", {
      value: {},
      configurable: true,
    });
  });

  afterEach(() => {
    // Unmount before this nested teardown; the global cleanup runs after it.
    cleanup();
    delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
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
});

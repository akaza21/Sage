import { afterEach, describe, expect, it, vi } from "vitest";

import type { WorkbenchTab } from "../../../domain/chat";
import type { BootstrapSnapshot } from "../../../domain/project";
import {
  resetWorkspaceNotifyComposeForTests,
  syncLiveProjectWorkspaceNotify,
} from "../../files/explorer/workspaceNotifyCompose";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import { useWorkbenchStore } from "../../../app/store";
import { chatTab as makeChatTab } from "../../../test/__tests__/factories";

const initial = useWorkbenchStore.getState();

function chatTab(id: string, title: string, position: number): WorkbenchTab {
  return makeChatTab({ id, title, position });
}

function makeSnapshot(
  projectId: string,
  tabs: WorkbenchTab[],
  activeTabId: string,
  transitionEpoch: number,
): BootstrapSnapshot {
  return {
    transitionEpoch,
    projects: [
      { id: projectId, name: projectId, rootCount: 1, lastOpenedAt: 1 },
    ],
    project: {
      id: projectId,
      name: projectId,
      roots: [
        {
          id: `root-${projectId}`,
          name: projectId,
          ordinal: 0,
          availability: "available",
          message: null,
        },
      ],
    },
    tabs,
    archivedChats: [],
    activeTabId,
    selectedRootId: `root-${projectId}`,
    selectedResource: null,
    harnesses: [],
    sessionId: null,
    selectedHarnessId: null,
    selectedModelId: null,
    messages: [],
    repositories: { roots: [], truncated: false, elapsedMs: 0 },
    turnChanges: [],
    recoveredBuffers: [],
    recoveryNotice: null,
  };
}

describe("chat-vs-project transitions (Phase 2.1 / 2.2)", () => {
  afterEach(async () => {
    resetWorkspaceNotifyComposeForTests();
    await syncLiveProjectWorkspaceNotify(null, {
      watch: vi.fn().mockResolvedValue({ generation: 0 }),
      unwatch: vi.fn().mockResolvedValue(undefined),
      listen: vi.fn(async () => () => undefined),
      invalidate: vi.fn(),
    });
    useWorkbenchStore.setState(initial, true);
  });

  it("sets activeTabId optimistically, keeps projectGeneration & epoch stable, and skips watcher/repo churn on same-project chat switch", async () => {
    const tabA = chatTab("chat-a", "Chat A", 0);
    const tabB = chatTab("chat-b", "Chat B", 1);
    const ports = getWorkbenchPorts();
    const discover = vi.spyOn(ports.repository, "discoverProjectRepositories");
    const watch = vi
      .spyOn(ports.project, "watchWorkspaceNotify")
      .mockResolvedValue({ generation: 1 });
    let resolveActivate!: (value: {
      committed: boolean;
      transitionEpoch: number;
      snapshot: BootstrapSnapshot;
      recoveryError: null;
    }) => void;
    vi.spyOn(ports.chat, "activateChat").mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveActivate = resolve;
        }),
    );

    useWorkbenchStore.setState({
      ...initial,
      phase: "ready",
      projectGeneration: 5,
      chatLayoutEpoch: 2,
      nativeTransitionEpoch: 9,
      projectTransitioning: false,
      project: makeSnapshot("proj-1", [tabA, tabB], tabA.id, 9).project,
      projects: makeSnapshot("proj-1", [tabA, tabB], tabA.id, 9).projects,
      tabs: [tabA, tabB],
      activeTabId: tabA.id,
      selectedRootId: "root-proj-1",
      composerText: "Draft in A",
    });

    const pending = useWorkbenchStore.getState().activateChat(tabB.id);

    // Optimistic switch happens before native IPC resolves and preserves A's draft.
    const mid = useWorkbenchStore.getState();
    expect(mid.activeTabId).toBe(tabB.id);
    expect(mid.composerText).toBe("");
    expect(mid.chatUiById[tabA.id]?.composerText).toBe("Draft in A");
    expect(mid.chatLayoutEpoch).toBe(3);
    expect(mid.projectGeneration).toBe(5);

    resolveActivate({
      committed: true,
      transitionEpoch: 9,
      snapshot: makeSnapshot("proj-1", [tabA, tabB], tabB.id, 9),
      recoveryError: null,
    });
    await pending;

    const after = useWorkbenchStore.getState();
    expect(after.activeTabId).toBe(tabB.id);
    expect(after.projectGeneration).toBe(5);
    expect(after.nativeTransitionEpoch).toBe(9);
    expect(after.chatLayoutEpoch).toBe(3);
    expect(discover).not.toHaveBeenCalled();
    expect(watch).not.toHaveBeenCalled();
  });
});

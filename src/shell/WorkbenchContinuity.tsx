import { useEffect, useRef } from "react";
import { useWorkbenchStore } from "../app/store";
import { admitsFocusedCodexRendererRecreation } from "../features/chat/acp/projection/rendererRecreationCollectorAdmission";
import { mountRendererRecreationPacketCollector } from "../features/chat/acp/projection/rendererRecreationPacket";
import "./agent/harness-browser-mode.css";
import "./workbench-window-mode.css";
import {
  agentCenterNeedsDraft,
  isAgentArtifactTabKind,
  lastArtifactTabId,
  pendingSettingsOpen,
  type WorkbenchWindowMode,
} from "../shared/state/workbenchWindowMode";

export function EditorContinuityKeeper({
  windowMode,
}: {
  windowMode: WorkbenchWindowMode;
}) {
  const tabs = useWorkbenchStore((state) => state.tabs);
  const activeTabId = useWorkbenchStore((state) => state.activeTabId);
  const lastArtifactId = useRef<string | null>(null);
  const previousMode = useRef<WorkbenchWindowMode | null>(null);

  useEffect(() => {
    const active = tabs.find((tab) => tab.id === activeTabId);
    if (active && isAgentArtifactTabKind(active.kind)) {
      lastArtifactId.current = active.id;
    }
  }, [activeTabId, tabs]);

  useEffect(() => {
    const enteredEditor =
      windowMode === "editor" && previousMode.current !== "editor";
    previousMode.current = windowMode;
    if (!enteredEditor) return;
    useWorkbenchStore.setState({ pendingFirstSend: null });
    const state = useWorkbenchStore.getState();
    const active =
      state.tabs.find((tab) => tab.id === state.activeTabId) ?? null;
    if (
      pendingSettingsOpen() ||
      (active &&
        (isAgentArtifactTabKind(active.kind) || active.kind === "settings"))
    )
      return;
    const continuity = lastArtifactTabId(state.tabs, lastArtifactId.current);
    if (continuity && continuity !== state.activeTabId) {
      void state.activateTab(continuity);
    }
  }, [windowMode]);

  return null;
}

// With no project open yet (a fresh profile), Home still shows the
// project-less new-chat draft; opening it creates the local project. Without
// it the center falls back to a chat-less surface no harness can serve.
const NO_PROJECT = "";

const needsAgentDraft = (
  state: ReturnType<typeof useWorkbenchStore.getState>,
) =>
  !state.projectTransitioning &&
  state.agentCenter !== "draft" &&
  agentCenterNeedsDraft(state.tabs, state.activeTabId);

export function AgentCenterKeeper({
  windowMode,
}: {
  windowMode: WorkbenchWindowMode;
}) {
  const newChatDraftOpenOutcome = useWorkbenchStore(
    (state) => state.newChatDraftOpenOutcome,
  );
  const projectId = useWorkbenchStore((state) =>
    windowMode === "agent" &&
    (state.project || state.phase === "ready") &&
    needsAgentDraft(state)
      ? (state.project?.id ?? NO_PROJECT)
      : null,
  );
  useEffect(() => {
    const state = useWorkbenchStore.getState();
    if (
      projectId !== null &&
      (state.project?.id ?? NO_PROJECT) === projectId &&
      needsAgentDraft(state) &&
      !state.newChatDraftOpening &&
      state.newChatDraftOpenOutcome !== "failed"
    )
      void state.openNewChatDraft(
        !state.project
          ? null
          : state.project.isInternal
            ? undefined
            : projectId,
        { requestFocus: false },
      );
  }, [projectId, newChatDraftOpenOutcome]);

  return null;
}

export function RendererRecreationPacketCollector({
  windowMode,
}: {
  windowMode: WorkbenchWindowMode;
}) {
  const tabs = useWorkbenchStore((state) => state.tabs);
  const activeTabId = useWorkbenchStore((state) => state.activeTabId);
  const harnesses = useWorkbenchStore((state) => state.harnesses);
  const selectedHarnessId = useWorkbenchStore(
    (state) => state.selectedHarnessId,
  );
  const activeTab = tabs.find((tab) => tab.id === activeTabId);
  const admitted = admitsFocusedCodexRendererRecreation({
    windowMode,
    activeTabId,
    focusedChatId: activeTab?.kind === "chat" ? activeTab.id : null,
    harness: harnesses.find((harness) => harness.id === selectedHarnessId),
  });

  useEffect(() => {
    if (!admitted) return;
    return mountRendererRecreationPacketCollector();
  }, [admitted]);

  return null;
}

import {
  dispatchActivateTab,
  dispatchOpenNewChatDraft,
  readActiveTabId,
  readWorkbenchTabs,
  useActiveTabId,
  useHarnesses,
  useNewChatDraftOpenOutcome,
  useSelectedHarnessId,
  useWorkbenchTabs,
} from "../app/workbenchReads";
import { useEffect, useRef } from "react";
import {
  clearPendingFirstSend,
  readAgentDraftContinuityState,
  useAgentDraftContinuityProjectId,
} from "./state/selectors";
import {
  admitsFocusedCodexRendererRecreation,
  mountRendererRecreationPacketCollector,
} from "../features/chat";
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
  const tabs = useWorkbenchTabs();
  const activeTabId = useActiveTabId();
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
    clearPendingFirstSend();
    const tabsSnapshot = readWorkbenchTabs();
    const currentActiveTabId = readActiveTabId();
    const active =
      tabsSnapshot.find((tab) => tab.id === currentActiveTabId) ?? null;
    if (
      pendingSettingsOpen() ||
      (active &&
        (isAgentArtifactTabKind(active.kind) || active.kind === "settings"))
    )
      return;
    const continuity = lastArtifactTabId(tabsSnapshot, lastArtifactId.current);
    if (continuity && continuity !== currentActiveTabId) {
      void dispatchActivateTab(continuity);
    }
  }, [windowMode]);

  return null;
}

// With no project open yet (a fresh profile), Home still shows the
// project-less new-chat draft; opening it creates the local project. Without
// it the center falls back to a chat-less surface no harness can serve.
const NO_PROJECT = "";

const needsAgentDraft = (
  state: ReturnType<typeof readAgentDraftContinuityState>,
) =>
  !state.projectTransitioning &&
  state.agentCenter !== "draft" &&
  agentCenterNeedsDraft(state.tabs, state.activeTabId);

export function AgentCenterKeeper({
  windowMode,
}: {
  windowMode: WorkbenchWindowMode;
}) {
  const newChatDraftOpenOutcome = useNewChatDraftOpenOutcome();
  const projectId = useAgentDraftContinuityProjectId(windowMode);
  useEffect(() => {
    const state = readAgentDraftContinuityState();
    if (
      projectId !== null &&
      (state.project?.id ?? NO_PROJECT) === projectId &&
      needsAgentDraft(state) &&
      !state.newChatDraftOpening &&
      state.newChatDraftOpenOutcome !== "failed"
    )
      void dispatchOpenNewChatDraft(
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
  const tabs = useWorkbenchTabs();
  const activeTabId = useActiveTabId();
  const harnesses = useHarnesses();
  const selectedHarnessId = useSelectedHarnessId();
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

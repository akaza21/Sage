import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { hideBrowser } from "../../ports/nativeBrowserPort";
import { isTauriRuntime } from "../../ports/nativeInvoke";
import { useStore } from "zustand";
import {
  acpProjectionStoreFor,
  agentArtifactOwnerIsCurrent,
  openAgentArtifact,
  useAcpStructuralPage,
} from "../chat";
import { useAgentArtifactAdmissionStore } from "../../shared/state/agentArtifactAdmissionStore";
import { useAgentArtifactFollowStore } from "../../shared/state/agentArtifactFollowStore";
import { readWorkbenchNavigationSnapshot as readBrowserLaunchSnapshot } from "../../app/workbenchReads";

function projectLaunchStale(
  state: ReturnType<typeof readBrowserLaunchSnapshot>,
  projectId: string,
  generation: number,
): boolean {
  return (
    state.project?.id !== projectId ||
    state.projectGeneration !== generation ||
    state.projectTransitioning
  );
}
import {
  ownerFromFocusedPage,
  validFocusedSubagentPage,
} from "../../shared/state/subagentPaneStore";
import { ModalDialog } from "../../ui/ModalDialog";
import { resourceKey } from "../../domain/resourceIdentity";
import {
  pinAgentChatOwner,
  pinnedAgentChatOwner,
  usePinnedAgentChatOwner,
} from "../../shared/state/agentChatOwner";
import { useSideChatState } from "../../shared/state/sideChatState";
import type {
  AgentLaunch,
  AgentToolLaunch,
  AgentToolRequest,
} from "../../shared/state/chatArtifactsStore";
import { lazyParts } from "../../ui/lazyPartsFactory";
import { featureLoaders } from "../../shared/state/featureAdapters";
import "./agent-tool-panel.css";
import { useAgentChangesState } from "../../shared/state/agentChangesState";
import { useSubagentPaneStore } from "../../shared/state/subagentPaneStore";

import {
  agentToolResources,
  type AgentToolResource,
} from "./agentToolResources";
import {
  dispatchActivateTab,
  useActiveTabId,
  useOpenProject,
  useOpenProjectId,
  useProjectGeneration,
  useProjectTransitioning,
  useWorkbenchTabs,
} from "../../app/workbenchReads";

function staleLaunchOwner(
  state: ReturnType<typeof readBrowserLaunchSnapshot>,
  chatId: string,
  projectId: string,
  generation: number,
) {
  return (
    projectLaunchStale(state, projectId, generation) ||
    pinnedAgentChatOwner() !== chatId
  );
}

export async function launchSideChat(
  chatId: string,
  projectId: string,
  generation: number,
) {
  const state = readBrowserLaunchSnapshot();
  if (staleLaunchOwner(state, chatId, projectId, generation)) return;
  const existing = useSideChatState
    .getState()
    .sides.find(
      (side) =>
        side.projectId === projectId &&
        (side.parentChatId === chatId || side.id === chatId),
    );
  if (existing && state.tabs.some((tab) => tab.id === existing.id)) {
    useSideChatState.setState({ pairedId: existing.id });
    await dispatchActivateTab(existing.id);
    return;
  }
  const { readTranscriptQuote, openSideChat } =
    await featureLoaders.transcript();
  if (
    staleLaunchOwner(readBrowserLaunchSnapshot(), chatId, projectId, generation)
  )
    return;
  const content = Array.from(
    document.querySelectorAll<HTMLElement>(".agent-chat-pane[data-chat-id]"),
  ).find((pane) => pane.dataset.chatId === chatId);
  const selected =
    content && readTranscriptQuote(window.getSelection(), content);
  if (!selected)
    throw new Error("Select text in an answer before starting a side chat.");
  await openSideChat(chatId, selected.quote);
}

function launchRequest(launch: AgentToolLaunch): AgentToolRequest | null {
  const state = readBrowserLaunchSnapshot();
  return launch.tool === "sideChat" || !state.project
    ? null
    : {
        tool: launch.tool,
        chatId: launch.chatId,
        projectId: state.project.id,
        generation: state.projectGeneration,
      };
}

const ImportPart = lazyParts(() => featureLoaders.history());

export function AgentToolHost({ launch }: { launch: AgentLaunch }) {
  return launch.tool === "sessionImport" ? (
    <ImportPart part="ImportSessionDialog" />
  ) : (
    <ToolHost launch={launch} />
  );
}

function ToolHost({ launch }: { launch: AgentToolLaunch }) {
  const projectId = useOpenProjectId() ?? undefined;
  const generation = useProjectGeneration();
  const transitioning = useProjectTransitioning();
  const chatId = usePinnedAgentChatOwner();
  const [request, setRequest] = useState(() =>
    launch.chatId === pinnedAgentChatOwner() ? launchRequest(launch) : null,
  );
  const [error, setError] = useState<{
    projectId: string;
    generation: number;
    message: string;
  } | null>(null);
  useEffect(() => {
    const owner = launch.chatId;
    const state = readBrowserLaunchSnapshot();
    if (!state.project) return;
    const project = state.project.id;
    const epoch = state.projectGeneration;
    if (launch.tool === "sideChat") {
      launchSideChat(owner, project, epoch).catch((cause: unknown) => {
        const current = readBrowserLaunchSnapshot();
        if (
          current.project?.id === project &&
          current.projectGeneration === epoch
        )
          setError({
            projectId: project,
            generation: epoch,
            message: String(cause).slice(0, 512),
          });
      });
      return;
    }
    if (owner === pinnedAgentChatOwner()) return;
    const next = launchRequest(launch);
    void dispatchActivateTab(owner)
      .then(() => {
        const current = readBrowserLaunchSnapshot();
        if (
          !next ||
          current.project?.id !== next.projectId ||
          current.projectGeneration !== next.generation ||
          current.activeTabId !== owner ||
          current.projectTransitioning
        )
          return;
        pinAgentChatOwner(owner);
        setRequest(next);
      })
      .catch(() => undefined);
  }, [launch]);
  const currentRequest =
    request &&
    !transitioning &&
    request.projectId === projectId &&
    request.generation === generation &&
    request.chatId === chatId
      ? request
      : null;
  if (request && !currentRequest) setRequest(null);
  useEffect(() => {
    if (currentRequest?.tool !== "changes") return;
    const projection = acpProjectionStoreFor(currentRequest.chatId).getState();
    const valid = validFocusedSubagentPage(
      projection.page,
      projection.scope,
      currentRequest.projectId,
      currentRequest.chatId,
      currentRequest.generation,
      transitioning,
    );
    const owner = ownerFromFocusedPage(projection.page, valid);
    useAgentChangesState.getState().show(
      owner ?? {
        projectId: currentRequest.projectId,
        chatId: currentRequest.chatId,
        sessionId: null,
      },
      currentRequest.generation,
    );
  }, [currentRequest, transitioning]);
  // Restore launcher focus only after unmount closes the modal dialog's inertness.
  const restoreFocus = useRef(false);
  useEffect(() => {
    if (currentRequest || !restoreFocus.current) return;
    restoreFocus.current = false;
    launch.focus?.focus();
  }, [currentRequest, launch]);
  return (
    <>
      {currentRequest?.tool === "files" ? (
        <AgentToolPanel
          request={currentRequest}
          onDismiss={() => {
            restoreFocus.current = true;
            setRequest(null);
          }}
        />
      ) : null}
      {error &&
      error.projectId === projectId &&
      error.generation === generation ? (
        <div role="alert">
          {error.message}
          <button type="button" onClick={() => setError(null)}>
            Dismiss
          </button>
        </div>
      ) : null}
    </>
  );
}

export function AgentToolPanel({
  request,
  onDismiss,
}: {
  request: AgentToolRequest;
  onDismiss: () => void;
}) {
  const titleId = useId();
  const input = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState("");
  const [error, setError] = useState("");
  const tabs = useWorkbenchTabs();
  const activeTabId = useActiveTabId();
  const project = useOpenProject();
  const projectTransitioning = useProjectTransitioning();
  const activateTab = dispatchActivateTab;
  const browserId = tabs.find(
    (tab) => tab.id === activeTabId && tab.kind === "browser",
  )?.id;
  useEffect(() => {
    if (!browserId || !isTauriRuntime()) return;
    const hidden = hideBrowser(browserId);
    void hidden.catch(() =>
      setError("The browser could not be hidden for this dialog."),
    );
    return () => {
      void hidden
        .finally(() => window.dispatchEvent(new Event("resize")))
        .catch(() => undefined);
    };
  }, [browserId]);
  const projectionStore = acpProjectionStoreFor(request.chatId);
  const page = useAcpStructuralPage(request.chatId);
  const scope = useStore(projectionStore, (value) => value.scope);
  const admissions = useAgentArtifactAdmissionStore(
    (value) => value.admissions,
  );
  const valid = validFocusedSubagentPage(
    page,
    scope,
    request.projectId,
    request.chatId,
    request.generation,
    projectTransitioning,
  );
  const owner = ownerFromFocusedPage(page, valid);
  const resources = agentToolResources(
    request.tool,
    page,
    owner,
    tabs,
    admissions,
  );
  const q = query.toLocaleLowerCase();
  const rows = resources.filter((entry) =>
    entry.label.toLocaleLowerCase().includes(q),
  );
  useLayoutEffect(() => {
    input.current?.focus();
  }, []);
  async function select(entry: AgentToolResource) {
    if (!owner || !agentArtifactOwnerIsCurrent(owner, request.generation))
      return;
    try {
      if (entry.intent) {
        if (!(await openAgentArtifact(entry.intent))) {
          setError("This resource is no longer available for this chat.");
          return;
        }
      } else if (entry.tabId) {
        useAgentArtifactFollowStore
          .getState()
          .pin(owner, { kind: "tab", tabId: entry.tabId });
        await activateTab(entry.tabId);
      }
      useAgentChangesState.getState().select(false);
      useSubagentPaneStore.getState().select(false);
      onDismiss();
    } catch (cause) {
      setError(String(cause).slice(0, 512));
    }
  }
  const multiRoot = (project?.roots.length ?? 0) > 1;
  return (
    <ModalDialog
      labelledBy={titleId}
      describedBy={`${titleId}-description`}
      className="agent-tool-panel"
      onDismiss={onDismiss}
    >
      <div className="dialog-body">
        <h2 id={titleId}>{request.tool === "changes" ? "Changes" : "Files"}</h2>
        <p id={`${titleId}-description`}>Files referenced in this chat</p>
        <input
          ref={input}
          className="input"
          aria-label="Filter chat files"
          placeholder="Search chat files"
          maxLength={256}
          value={query}
          onChange={(event) => setQuery(event.currentTarget.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter") {
              const first = rows.find((entry) => entry.intent || entry.tabId);
              if (first) void select(first);
            }
          }}
        />
        <div
          className="agent-tool-panel__list"
          role="group"
          aria-label="Chat files"
        >
          {rows.map((entry) => {
            const disabled = !entry.intent && !entry.tabId;
            return (
              <button
                type="button"
                className="menu-item"
                key={resourceKey(entry.resource)}
                disabled={disabled}
                title={
                  disabled ? "No saved resource is available" : entry.label
                }
                onClick={() => void select(entry)}
              >
                <span>
                  {multiRoot
                    ? `${project?.roots.find((root) => root.id === entry.resource.rootId)?.name ?? entry.resource.rootId} / `
                    : ""}
                  {entry.label}
                </span>
              </button>
            );
          })}
          {rows.length === 0 ? (
            <p>
              {resources.length === 0
                ? "No resources available for this chat yet."
                : "No matching chat files."}
            </p>
          ) : null}
        </div>
        {error ? <p role="alert">{error}</p> : null}
        <div className="dirty-dialog__actions">
          <button className="button" type="button" onClick={onDismiss}>
            Close
          </button>
        </div>
      </div>
    </ModalDialog>
  );
}

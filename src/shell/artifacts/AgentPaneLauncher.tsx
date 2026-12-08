import {
  dispatchActivateTab,
  useOpenProject,
  useProjectGeneration,
  useProjectTransitioning,
  useWorkbenchTabs,
} from "../../app/workbenchReads";
import {
  useContext,
  useMemo,
  useState,
  type FormEvent,
  type ReactNode,
  type RefObject,
} from "react";
import { useStore } from "zustand";
import { MessageSquare, Search } from "../../ui/leanIcons";
import type { AcpChatPage } from "../../domain/acp/acpProjection";
import { loadBrowserSurface } from "../../features/browser";
import { acpProjectionStoreFor } from "../../features/chat";
import { useAcpStructuralPage } from "../../features/chat";
import { validFocusedSubagentPage } from "../../shared/state/subagentPaneStore";
import { useTerminalDockStore } from "../../shared/state/terminalDockStore";
import { chatDisplayTitle } from "../../domain/chatTitle";
import { lazyParts, NoticePart } from "../../features/chat";
import {
  countBackgroundActivities,
  projectRecentAgents,
} from "./agentArtifactTabPresentation";
import { isTauriRuntime } from "../../ports/nativeInvoke";
import { browserTabCapacity, openPaneBrowser } from "../../features/chat";
import { useAgentChangesState } from "../../shared/state/agentChangesState";
import { openAgentPaneView } from "../../shared/state/agentPaneViewOpen";
import { selectAgentPaneView } from "../../shared/state/agentPaneViews";
import { useChatArtifacts } from "../../shared/state/chatArtifactsStore";
import {
  AgentToolsContext,
  AgentToolsPart,
  type AgentTool,
} from "../agent/AgentToolsProvider";
import type * as DelegatedChunk from "../agent/DelegatedSubthreads";
import { loadSubagentSurface } from "./AgentPaneViewCanvas";
import { projectTaskResources } from "../agent/taskResourceProjection";
import {
  ChatArtifactsSection,
  CollapsibleOverviewSection,
  overviewHeading,
  overviewRowButton,
} from "../agent/ChatOverviewSections";

const SubagentPart = lazyParts(loadSubagentSurface);
const DelegatedPart = lazyParts<
  Pick<typeof DelegatedChunk, "OverviewSubthreadsSection">
>(() => import("../agent/DelegatedSubthreads"));

export function useOverviewPage(chatId: string) {
  const project = useOpenProject();
  const generation = useProjectGeneration();
  const transitioning = useProjectTransitioning();
  // Task resources, subagents and counts derive from turn structure only.
  const page = useAcpStructuralPage(chatId);
  const scope = useStore(acpProjectionStoreFor(chatId), (state) => state.scope);
  const validPage = validFocusedSubagentPage(
    page,
    scope,
    project?.id ?? null,
    chatId,
    generation,
    transitioning,
  );
  return { page, validPage, project };
}

const NO_SUGGESTIONS: never[] = [];

const clearChanges = () => useAgentChangesState.getState().select(false);

export type OverviewRenderContext = {
  page: AcpChatPage | null;
  validPage: boolean;
  projected: ReturnType<typeof projectTaskResources>;
  finish: (run: () => void) => void;
  launch: (tool: AgentTool | "sessionImport", chatId?: string) => void;
};

/**
 * The entries the Overview card and the pane's launcher share: this Chat's
 * Changes, Files, Browser and Terminal, then its subagents, background tasks,
 * and active workspace chats.
 */
export function AgentOverviewEntries({
  chatId,
  onDone,
  focusReturn,
  sectionVisibility,
  backgroundTasksSlot,
  renderSections,
}: {
  chatId: string;
  onDone: () => void;
  focusReturn?: RefObject<HTMLButtonElement | null>;
  sectionVisibility?: {
    subagents?: boolean;
    backgroundTasks?: boolean;
  };
  backgroundTasksSlot?: ReactNode;
  renderSections?: (ctx: OverviewRenderContext) => [ReactNode, ReactNode];
}) {
  const { page, validPage, project } = useOverviewPage(chatId);
  const projectId = project?.id ?? null;
  const { launch } = useContext(AgentToolsContext);
  const tabs = useWorkbenchTabs();
  const projected = useMemo(
    () => projectTaskResources(validPage ? page : null, chatId),
    [page, chatId, validPage],
  );
  const recentAgents = useMemo(
    () => projectRecentAgents(validPage ? page : null, chatId),
    [page, chatId, validPage],
  );
  const activeBgChats = tabs
    .filter(
      (t) =>
        t.kind === "chat" &&
        t.id !== chatId &&
        (t.status === "working" ||
          t.status === "recovering" ||
          t.status === "waiting"),
    )
    .slice(0, 8);
  const taskCount = validPage ? countBackgroundActivities(page) : 0;
  const finish = (run: () => void) => {
    clearChanges();
    run();
    onDone();
  };
  const ctx: OverviewRenderContext = {
    page,
    validPage,
    projected,
    finish,
    launch,
  };
  const [body, footer] = renderSections?.(ctx) ?? [null, null];
  const showSubagents = sectionVisibility?.subagents !== false;
  const showBgTasks = sectionVisibility?.backgroundTasks !== false;
  return (
    <>
      {showSubagents && chatId && projectId ? (
        <DelegatedPart
          part="OverviewSubthreadsSection"
          projectId={projectId}
          parentChatId={chatId}
          onDone={onDone}
        />
      ) : null}
      {showSubagents && recentAgents.length > 0 ? (
        <SubagentPart
          part="AgentTaskSubagentSummary"
          fallback={overviewHeading("Subagents", recentAgents.length)}
          recentAgents={recentAgents}
          page={validPage ? page : null}
          onSelect={() => finish(() => focusReturn?.current?.focus())}
        />
      ) : null}
      {showBgTasks && validPage
        ? (backgroundTasksSlot ??
          (taskCount > 0 && page?.sessionSurface ? (
            <CollapsibleOverviewSection
              label="Background tasks"
              count={taskCount}
            >
              <NoticePart
                part="ConversationView"
                view="BackgroundProcesses"
                surface={page.sessionSurface}
                chatId={chatId}
              />
            </CollapsibleOverviewSection>
          ) : null))
        : null}
      {body}
      {activeBgChats.length > 0 ? (
        <CollapsibleOverviewSection
          label="Active background chats"
          count={activeBgChats.length}
        >
          {activeBgChats.map((chat) =>
            overviewRowButton(
              chatDisplayTitle(chat.title),
              <MessageSquare size={15} aria-hidden="true" />,
              () => finish(() => void dispatchActivateTab(chat.id)),
              {
                key: chat.id,
                ariaLabel: `Jump to ${chatDisplayTitle(chat.title)}`,
                detail: (
                  <span className="agent-overview__chat-status">
                    {chat.status}
                  </span>
                ),
              },
            ),
          )}
        </CollapsibleOverviewSection>
      ) : null}
      {footer}
    </>
  );
}

/**
 * The pane's "+" page: a search-or-URL field, the browser new-tab page's
 * Tools grid (Changes, Terminal, Files, Side chat, New page, with their
 * shortcuts), then this Chat's subagent and background task counts.
 */
export function AgentPaneLauncher({
  chatId,
  onCloseEmptyPane,
}: {
  chatId: string | null;
  onCloseEmptyPane?: () => void;
}) {
  const [error, setError] = useState<string | null>(null);
  const { launch, chatAvailable, terminalAvailable } =
    useContext(AgentToolsContext);
  const openProject = useOpenProject();
  const transitioning = useProjectTransitioning();
  const workbenchTabs = useWorkbenchTabs();
  const newPageDisabled =
    !openProject ||
    transitioning ||
    !browserTabCapacity(workbenchTabs) ||
    !isTauriRuntime();
  const terminalError = useTerminalDockStore((state) => state.error);
  const artifacts = useChatArtifacts(chatId);
  const done = () => selectAgentPaneView(null);
  const browse = (url?: string) => {
    openPaneBrowser(url, chatId);
    done();
  };
  const submit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const field = event.currentTarget.elements.namedItem("address");
    const text = field instanceof HTMLInputElement ? field.value.trim() : "";
    if (!text) return;
    try {
      const { resolveBrowserAddress } = await loadBrowserSurface();
      browse(resolveBrowserAddress(text));
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : String(failure));
    }
  };
  const openArtifactsList = chatId
    ? () =>
        openAgentPaneView(
          { chatId, kind: "artifactsList", title: "Artifacts" },
          "list",
        )
    : undefined;
  return (
    <section className="agent-pane-launcher" aria-label="New tab">
      <form
        className="agent-pane-launcher__address"
        onSubmit={(event) => void submit(event)}
      >
        <Search size={16} aria-hidden="true" />
        <input
          name="address"
          aria-label="Search or enter a URL"
          aria-invalid={error ? true : undefined}
          placeholder="Search or enter a URL"
          autoComplete="off"
          spellCheck={false}
          onChange={() => setError(null)}
        />
      </form>
      {error ? <p role="alert">{error}</p> : null}
      <AgentToolsPart
        part="BrowserNewTab"
        fallback={null}
        suggestions={NO_SUGGESTIONS}
        chatAvailable={chatAvailable}
        terminalAvailable={terminalAvailable}
        newPageDisabled={newPageDisabled}
        onNavigate={browse}
        onNewTab={() => browse()}
        artifactsCount={artifacts.length}
        onOpenArtifacts={openArtifactsList}
        onTool={(tool: AgentTool) => {
          clearChanges();
          launch(tool, tool === "sideChat" ? undefined : chatId || undefined);
          done();
          if (tool === "terminal") onCloseEmptyPane?.();
        }}
      />
      {/* Agent opens Terminal here, so its dock errors show here too. */}
      {terminalError ? <p role="status">{terminalError}</p> : null}
      {chatId ? (
        <ChatArtifactsSection
          chatId={chatId}
          artifacts={artifacts}
          onSelect={(run) => {
            clearChanges();
            run();
          }}
          onOpenAll={openArtifactsList}
        />
      ) : null}
    </section>
  );
}

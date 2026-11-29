import {
  lazy,
  Suspense,
  useContext,
  useMemo,
  useState,
  type FormEvent,
  type ReactNode,
  type RefObject,
} from "react";
import { useStore } from "zustand";
import {
  ArrowUp,
  FileDiff,
  Globe2,
  MessageSquare,
  Search,
  TerminalSquare,
} from "../ui/leanIcons";
import { Folders } from "../ui/leanIconNodesLazy";
import type { AcpChatPage } from "../domain/acpProjection";
import { acpProjectionStoreFor } from "../app/acpProjectionRegistry";
import { validFocusedSubagentPage } from "../app/subagentPaneStore";
import { useWorkbenchStore } from "../app/store";
import { useTerminalDockStore } from "../app/terminalDockStore";
import { chatDisplayTitle } from "../domain/chatTitle";
import { NoticePart } from "../features/chat/lazyParts";
import {
  countBackgroundActivities,
  projectRecentAgents,
} from "./agentArtifactTabPresentation";
import {
  openPaneBrowser,
  useBrowserPaneDisabled,
} from "./AgentArtifactPaneControls";
import { useAgentChangesState } from "./agentChangesState";
import { openAgentPaneView } from "./agentPaneViewOpen";
import { selectAgentPaneView } from "./agentPaneViews";
import { useChatArtifacts } from "./chatArtifactsStore";
import {
  AgentToolsContext,
  AgentToolsPart,
  type AgentTool,
} from "./AgentToolsProvider";
import { loadSubagentSurface } from "./loadSubagentSurface";
import { projectTaskResources } from "./taskResourceProjection";

const AgentTaskSubagentSummary = lazy(() =>
  loadSubagentSurface().then((module) => ({
    default: module.AgentTaskSubagentSummary,
  })),
);

export function useOverviewPage(chatId: string) {
  const project = useWorkbenchStore((state) => state.project);
  const generation = useWorkbenchStore((state) => state.projectGeneration);
  const transitioning = useWorkbenchStore(
    (state) => state.projectTransitioning,
  );
  const page = useStore(acpProjectionStoreFor(chatId), (state) => state.page);
  const scope = useStore(acpProjectionStoreFor(chatId), (state) => state.scope);
  const validPage = validFocusedSubagentPage(
    page,
    scope,
    project?.id ?? null,
    chatId,
    generation,
    transitioning,
  );
  return { page, validPage };
}

const NO_SUGGESTIONS: never[] = [];

export const countBadge = (count: number) => (
  <span className="agent-overview__badge">{count}</span>
);

export function overviewRowButton(
  label: string,
  icon: ReactNode,
  onClick: () => void,
  opts?: {
    key?: string;
    ariaLabel?: string;
    detail?: ReactNode;
    disabled?: boolean;
    title?: string;
    cls?: string;
  },
) {
  return (
    <button
      key={opts?.key ?? label}
      className={`agent-overview__row${opts?.cls ? ` ${opts.cls}` : ""}`}
      type="button"
      aria-label={opts?.ariaLabel ?? label}
      disabled={opts?.disabled}
      title={opts?.title}
      onClick={onClick}
    >
      {icon}
      <span>{label}</span>
      {opts?.detail}
    </button>
  );
}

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
  openEntries = true,
  renderBody,
  renderFooter,
}: {
  chatId: string;
  onDone: () => void;
  focusReturn?: RefObject<HTMLButtonElement | null>;
  openEntries?: boolean;
  renderBody?: (ctx: OverviewRenderContext) => ReactNode;
  renderFooter?: (ctx: OverviewRenderContext) => ReactNode;
}) {
  const { page, validPage } = useOverviewPage(chatId);
  const { launch, terminalAvailable } = useContext(AgentToolsContext);
  const tabs = useWorkbenchStore((state) => state.tabs);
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
  const noSession = !validPage || !page?.currentSessionId;
  const browserDisabled = useBrowserPaneDisabled();
  const finish = (run: () => void) => {
    useAgentChangesState.getState().select(false);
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
  return (
    <>
      {openEntries ? (
        <section aria-label="Open" className="agent-overview__entries">
          {overviewRowButton(
            "Changes",
            <FileDiff size={16} aria-hidden="true" />,
            () => finish(() => launch("changes", chatId)),
            {
              detail:
                projected.changesCount > 0
                  ? countBadge(projected.changesCount)
                  : null,
              disabled: noSession,
            },
          )}
          {overviewRowButton(
            "Open file",
            <Folders size={16} aria-hidden="true" />,
            () => finish(() => launch("files", chatId)),
            { disabled: noSession },
          )}
          {overviewRowButton(
            "Browser",
            <Globe2 size={16} aria-hidden="true" />,
            () => finish(() => openPaneBrowser()),
            { disabled: browserDisabled },
          )}
          {terminalAvailable
            ? overviewRowButton(
                "Terminal",
                <TerminalSquare size={16} aria-hidden="true" />,
                () => finish(() => launch("terminal", chatId)),
              )
            : null}
        </section>
      ) : null}
      {renderBody?.(ctx)}
      {recentAgents.length > 0 ? (
        <Suspense
          fallback={
            <strong className="agent-overview__heading">
              Subagents{countBadge(recentAgents.length)}
            </strong>
          }
        >
          <AgentTaskSubagentSummary
            recentAgents={recentAgents}
            page={validPage ? page : null}
            onSelect={() => finish(() => focusReturn?.current?.focus())}
          />
        </Suspense>
      ) : null}
      {taskCount > 0 && validPage && page?.sessionSurface ? (
        <section aria-label="Background tasks">
          <strong className="agent-overview__heading">
            Background tasks{countBadge(taskCount)}
          </strong>
          <NoticePart
            part="ConversationView"
            view="BackgroundProcesses"
            surface={page.sessionSurface}
            chatId={chatId}
          />
        </section>
      ) : null}
      {activeBgChats.length > 0 ? (
        <section aria-label="Active background chats">
          <strong className="agent-overview__heading">
            Active background chats{countBadge(activeBgChats.length)}
          </strong>
          {activeBgChats.map((chat) =>
            overviewRowButton(
              chatDisplayTitle(chat.title),
              <MessageSquare size={15} aria-hidden="true" />,
              () =>
                finish(
                  () => void useWorkbenchStore.getState().activateTab(chat.id),
                ),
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
        </section>
      ) : null}
      {renderFooter?.(ctx)}
    </>
  );
}

/**
 * The pane's "+" page: a search-or-URL field, the browser new-tab page's
 * Tools grid (Changes, Terminal, Files, Side chat, New page, with their
 * shortcuts), then this Chat's subagent and background task counts.
 */
export function AgentPaneLauncher({ chatId }: { chatId: string | null }) {
  const [error, setError] = useState<string | null>(null);
  const { launch, chatAvailable, terminalAvailable } =
    useContext(AgentToolsContext);
  const newPageDisabled = useBrowserPaneDisabled();
  const terminalError = useTerminalDockStore((state) => state.error);
  const artifacts = useChatArtifacts(chatId);
  const done = () => selectAgentPaneView(null);
  const browse = (url?: string) => {
    openPaneBrowser(url);
    done();
  };
  const submit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const field = event.currentTarget.elements.namedItem("address");
    const text = field instanceof HTMLInputElement ? field.value.trim() : "";
    if (!text) return;
    try {
      const { resolveBrowserAddress } =
        await import("../features/browser/BrowserSurface");
      browse(resolveBrowserAddress(text));
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : String(failure));
    }
  };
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
        onOpenArtifacts={
          chatId
            ? () =>
                openAgentPaneView(
                  {
                    chatId,
                    kind: "artifactsList",
                    title: "Artifacts",
                  },
                  "list",
                )
            : undefined
        }
        onTool={(tool: AgentTool) => {
          useAgentChangesState.getState().select(false);
          launch(tool, tool === "sideChat" ? undefined : (chatId ?? undefined));
          done();
        }}
      />
      {/* Agent opens Terminal here, so its dock errors show here too. */}
      {terminalError ? <p role="status">{terminalError}</p> : null}
      <AgentOverviewEntries
        chatId={chatId ?? ""}
        onDone={done}
        openEntries={false}
      />
    </section>
  );
}

const nextFrame = () =>
  new Promise((resolve) => requestAnimationFrame(() => resolve(undefined)));

/**
 * While the pane covers the Chat, this pill sends into it through the
 * Chat's own composer, so harness, model, queueing and approvals apply.
 */
export function AgentPaneAskPill({
  chatId,
  onRestore,
}: {
  chatId: string;
  onRestore: () => void;
}) {
  const [text, setText] = useState("");
  const send = async (event: FormEvent) => {
    event.preventDefault();
    const prompt = text.trim();
    if (!prompt) return;
    // Sending belongs to the Chat tab, as when typing in its composer.
    await useWorkbenchStore.getState().activateTab(chatId);
    const state = useWorkbenchStore.getState();
    const intent = state.captureChatOwnership(chatId);
    if (!intent || !state.setChatComposer(intent, prompt)) return;
    setText("");
    // The covered Chat does not render while hidden; restore the pane so it
    // shows the turn, then submit once its field holds the text.
    onRestore();
    const form = () =>
      document.querySelector<HTMLFormElement>(
        `.agent-chat-pane[data-chat-id="${CSS.escape(chatId)}"] form.composer`,
      );
    for (let frame = 0; frame < 120; frame += 1) {
      await nextFrame();
      const field = form()?.querySelector("textarea");
      if (!field || field.value === prompt) break;
    }
    form()?.requestSubmit();
  };
  return (
    <form className="agent-pane-ask" onSubmit={(event) => void send(event)}>
      <input
        aria-label="Ask anything"
        placeholder="Ask anything"
        value={text}
        onChange={(event) => setText(event.currentTarget.value)}
      />
      <button type="submit" aria-label="Send message" disabled={!text.trim()}>
        <ArrowUp size={16} aria-hidden="true" />
      </button>
    </form>
  );
}

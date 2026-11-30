import {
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
import { lazyParts, NoticePart } from "../features/chat/lazyParts";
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

const SubagentPart = lazyParts(loadSubagentSurface);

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

const clearChanges = () => useAgentChangesState.getState().select(false);

export const countBadge = (count: number) => (
  <span className="agent-overview__badge">{count}</span>
);

export const overviewHeading = (text: string, count?: number) => (
  <strong className="agent-overview__heading">
    {text}
    {count !== undefined ? countBadge(count) : null}
  </strong>
);

export function diffStatsNode(a: number | null, d: number | null) {
  if (a === null && d === null) return null;
  return (
    <span className="agent-overview__diff-stats">
      {a !== null && <span data-s="+">+{a}</span>}
      {a !== null && d !== null && " "}
      {d !== null && <span data-s="-">-{d}</span>}
    </span>
  );
}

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
  renderSections,
}: {
  chatId: string;
  onDone: () => void;
  focusReturn?: RefObject<HTMLButtonElement | null>;
  openEntries?: boolean;
  renderSections?: (ctx: OverviewRenderContext) => [ReactNode, ReactNode];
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
  const noSession =
    !validPage || (!page?.currentSessionId && !page?.turns.length);
  let add: number | null = null;
  let del: number | null = null;
  for (const c of projected.changes) {
    if (c.additions !== null) add = (add ?? 0) + c.additions;
    if (c.deletions !== null) del = (del ?? 0) + c.deletions;
  }
  const browserDisabled = useBrowserPaneDisabled();
  const finish = (run: () => void) => {
    clearChanges();
    run();
    onDone();
  };
  const runTool = (tool: AgentTool) => () => finish(() => launch(tool, chatId));
  const ctx: OverviewRenderContext = {
    page,
    validPage,
    projected,
    finish,
    launch,
  };
  const [body, footer] = renderSections?.(ctx) ?? [null, null];
  return (
    <>
      {openEntries ? (
        <section aria-label="Open" className="agent-overview__entries">
          {overviewRowButton(
            "Changes",
            <FileDiff size={16} aria-hidden="true" />,
            runTool("changes"),
            {
              detail:
                diffStatsNode(add, del) ??
                (projected.changesCount > 0
                  ? countBadge(projected.changesCount)
                  : null),
              disabled: noSession,
            },
          )}
          {overviewRowButton(
            "Open file",
            <Folders size={16} aria-hidden="true" />,
            runTool("files"),
            { disabled: noSession },
          )}
          {overviewRowButton(
            "Browser",
            <Globe2 size={16} aria-hidden="true" />,
            () => finish(openPaneBrowser),
            { disabled: browserDisabled },
          )}
          {terminalAvailable
            ? overviewRowButton(
                "Terminal",
                <TerminalSquare size={16} aria-hidden="true" />,
                runTool("terminal"),
              )
            : null}
        </section>
      ) : null}
      {recentAgents.length > 0 ? (
        <SubagentPart
          part="AgentTaskSubagentSummary"
          fallback={overviewHeading("Subagents", recentAgents.length)}
          recentAgents={recentAgents}
          page={validPage ? page : null}
          onSelect={() => finish(() => focusReturn?.current?.focus())}
        />
      ) : null}
      {taskCount > 0 && validPage && page?.sessionSurface ? (
        <section aria-label="Background tasks">
          {overviewHeading("Background tasks", taskCount)}
          <NoticePart
            part="ConversationView"
            view="BackgroundProcesses"
            surface={page.sessionSurface}
            chatId={chatId}
          />
        </section>
      ) : null}
      {body}
      {activeBgChats.length > 0 ? (
        <section aria-label="Active background chats">
          {overviewHeading("Active background chats", activeBgChats.length)}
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
      {footer}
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
          clearChanges();
          launch(tool, tool === "sideChat" ? undefined : chatId || undefined);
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
    await useWorkbenchStore.getState().activateTab(chatId);
    const state = useWorkbenchStore.getState();
    const intent = state.captureChatOwnership(chatId);
    if (!intent || !state.setChatComposer(intent, prompt)) return;
    setText("");
    onRestore();
    const sel = `.agent-chat-pane[data-chat-id="${CSS.escape(chatId)}"] form.composer`;
    for (let i = 0; i < 120; i += 1) {
      await new Promise(requestAnimationFrame);
      const field = document
        .querySelector<HTMLFormElement>(sel)
        ?.querySelector("textarea");
      if (!field || field.value === prompt) break;
    }
    document.querySelector<HTMLFormElement>(sel)?.requestSubmit();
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

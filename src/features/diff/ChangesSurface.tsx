import {
  memo,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { acpProjectionStoreFor } from "../../app/acpProjectionRegistry";
import { openAgentArtifact } from "../../app/openAgentArtifact";
import { useWorkbenchStore } from "../../app/store";
import type { AcpChatPage } from "../../domain/acpProjection";
import { resourceKey } from "../../domain/resourceIdentity";
import { isTauriRuntime } from "../../ports/desktopRuntime";
import { useAgentChangesState } from "../../workbench/agentChangesState";
import { enterEditorModeFromChat } from "../../workbench/workbenchWindowMode";
import { useTurnWorkspaceChanges } from "../chat/acp/turnWorkspaceBridge";
import {
  latestCurrentSessionTurn,
  OPEN_REVIEW_IN_EDITOR_EVENT,
  projectChanges,
  toEditorReviewFile,
  type ChangesScope,
  type OpenReviewInEditorPayload,
} from "./agentChanges";
import { ChangesFileDiff } from "./ChangesFileDiff";
import { ChangesFileRail } from "./ChangesFileRail";
import {
  ChangesToolbar,
  type ChangesDiffStyle,
  type ChangesViewMode,
} from "./ChangesToolbar";
import { StackedChangesList } from "./StackedChangesList";
import "./changes.css";

const SPLIT_MIN_WIDTH = 620;
const RAIL_SIDE_MIN_WIDTH = 640;

export const ChangesSurface = memo(function ChangesSurface({
  page: suppliedPage = null,
  chatId = null,
  onOpenInEditor,
}: {
  page?: AcpChatPage | null;
  chatId?: string | null;
  onOpenInEditor?: (payload: OpenReviewInEditorPayload) => void;
}) {
  const paneState = useAgentChangesState();
  const stateMatchesChat =
    paneState.owner !== null &&
    (chatId === null || paneState.owner.chatId === chatId);

  const [page, setPage] = useState(
    () =>
      suppliedPage ??
      (chatId ? acpProjectionStoreFor(chatId).getState().page : null),
  );
  const repositories = useWorkbenchStore((state) => state.repositories);
  const project = useWorkbenchStore((state) => state.project);
  const refreshRepository = useWorkbenchStore(
    (state) => state.refreshRepository,
  );
  const requestedScope = paneState.options?.scope ?? null;
  const focusResourceKey = paneState.options?.focusResourceKey ?? null;

  const [scope, setScope] = useState<ChangesScope>(() =>
    stateMatchesChat && requestedScope ? requestedScope : "thisTurn",
  );
  const [selectedKey, setSelectedKey] = useState<string | null>(() =>
    stateMatchesChat ? focusResourceKey : null,
  );
  const [viewMode, setViewMode] = useState<ChangesViewMode>("single");
  const [diffStyle, setDiffStyle] = useState<ChangesDiffStyle>("unified");
  const [railOpen, setRailOpen] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState("");
  const [revision, setRevision] = useState(0);
  const [scrollRequest, setScrollRequest] = useState(0);
  const [paneWidth, setPaneWidth] = useState(0);

  const rootRef = useRef<HTMLElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const handledRequestRef = useRef(paneState.request);

  useLayoutEffect(() => {
    const node = rootRef.current;
    if (!node || typeof ResizeObserver === "undefined") return;
    const measure = () => {
      const next = Math.round(node.getBoundingClientRect().width);
      if (next > 0) setPaneWidth(next);
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(node);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    if (paneState.request === handledRequestRef.current) return;
    handledRequestRef.current = paneState.request;
    if (!stateMatchesChat) return;
    setPage(
      suppliedPage ??
        (chatId ? acpProjectionStoreFor(chatId).getState().page : null),
    );
    if (requestedScope) setScope(requestedScope);
    if (focusResourceKey !== null) {
      setSelectedKey(focusResourceKey);
      setScrollRequest((n) => n + 1);
    } else if (requestedScope) {
      setSelectedKey(null);
    }
    setError("");
  }, [
    chatId,
    focusResourceKey,
    paneState.request,
    requestedScope,
    stateMatchesChat,
    suppliedPage,
  ]);

  const workspaceChanges = useTurnWorkspaceChanges(
    page,
    (scope === "thisTurn" || scope === "thisChat") && isTauriRuntime(),
    revision,
  );

  const thisTurnResult = useMemo(
    () =>
      projectChanges(
        "thisTurn",
        page,
        repositories,
        workspaceChanges.changes,
        workspaceChanges.incompleteTurnIds,
      ),
    [page, repositories, workspaceChanges],
  );
  const thisChatResult = useMemo(
    () =>
      projectChanges(
        "thisChat",
        page,
        repositories,
        workspaceChanges.changes,
        workspaceChanges.incompleteTurnIds,
      ),
    [page, repositories, workspaceChanges],
  );
  const unstagedResult = useMemo(
    () => projectChanges("unstaged", null, repositories),
    [repositories],
  );
  const stagedResult = useMemo(
    () => projectChanges("staged", null, repositories),
    [repositories],
  );

  const result =
    scope === "thisTurn"
      ? thisTurnResult
      : scope === "thisChat"
        ? thisChatResult
        : scope === "unstaged"
          ? unstagedResult
          : stagedResult;

  const gitAvailable = repositories.roots.some(
    (root) => root.state === "repository",
  );
  const allGitCount = useMemo(() => {
    const unique = new Set<string>();
    for (const entry of unstagedResult.entries) {
      unique.add(resourceKey(entry.resource));
    }
    for (const entry of stagedResult.entries) {
      unique.add(resourceKey(entry.resource));
    }
    return unique.size;
  }, [stagedResult.entries, unstagedResult.entries]);

  const activeIndex = useMemo(() => {
    if (result.entries.length === 0) return -1;
    if (!selectedKey) return 0;
    const found = result.entries.findIndex(
      (entry) => resourceKey(entry.resource) === selectedKey,
    );
    return found >= 0 ? found : 0;
  }, [result.entries, selectedKey]);

  const activeEntry = activeIndex >= 0 ? result.entries[activeIndex]! : null;
  const activeKey = activeEntry ? resourceKey(activeEntry.resource) : null;

  let totals =
    !result.truncated && result.entries.length > 0
      ? { additions: 0, deletions: 0 }
      : null;
  if (totals) {
    for (const entry of result.entries) {
      if (entry.additions === null || entry.deletions === null) {
        totals = null;
        break;
      }
      totals.additions += entry.additions;
      totals.deletions += entry.deletions;
    }
  }

  const narrowPane = paneWidth > 0 && paneWidth < SPLIT_MIN_WIDTH;
  const compactRail = paneWidth > 0 && paneWidth < RAIL_SIDE_MIN_WIDTH;
  const effectiveDiffStyle: ChangesDiffStyle = narrowPane
    ? "unified"
    : diffStyle;

  const selectEntry = (key: string) => {
    setSelectedKey(key);
    if (viewMode === "stacked") setScrollRequest((n) => n + 1);
  };

  const stepFile = (delta: -1 | 1) => {
    if (result.entries.length === 0) return;
    const nextIndex = Math.max(
      0,
      Math.min(result.entries.length - 1, activeIndex + delta),
    );
    const nextEntry = result.entries[nextIndex];
    if (nextEntry) selectEntry(resourceKey(nextEntry.resource));
  };

  const handleRefresh = () => {
    if (scope === "thisTurn" || scope === "thisChat") {
      setRevision((value) => value + 1);
      setPage(
        suppliedPage ??
          (chatId ? acpProjectionStoreFor(chatId).getState().page : null),
      );
      setSelectedKey(null);
      return;
    }
    setRefreshing(true);
    setError("");
    void refreshRepository()
      .catch((cause: unknown) => setError(String(cause).slice(0, 512)))
      .finally(() => {
        setRevision((value) => value + 1);
        setRefreshing(false);
        setSelectedKey(null);
      });
  };

  const effectiveChatId =
    chatId ?? page?.chatId ?? paneState.owner?.chatId ?? null;
  const effectiveProjectId =
    page?.projectId ?? paneState.owner?.projectId ?? project?.id ?? null;
  const canOpenInEditor = Boolean(
    effectiveProjectId &&
    (activeEntry || result.entries.length > 0 || effectiveChatId),
  );

  const handleOpenInEditor = () => {
    if (!effectiveProjectId) return;
    const latestTurn = latestCurrentSessionTurn(page);
    const payload: OpenReviewInEditorPayload = {
      projectId: effectiveProjectId,
      chatId: effectiveChatId ?? "",
      sessionId: page?.currentSessionId ?? paneState.owner?.sessionId ?? null,
      turnId: latestTurn?.id ?? null,
      scope:
        scope === "thisTurn"
          ? "thisTurn"
          : scope === "thisChat"
            ? "thisChat"
            : "allGit",
      files: result.entries.map(toEditorReviewFile),
      turnFiles: thisTurnResult.entries.map(toEditorReviewFile),
      chatFiles: thisChatResult.entries.map(toEditorReviewFile),
      activePath: activeEntry?.resource.relativePath ?? null,
      activeResource: activeEntry?.resource ?? null,
    };

    if (onOpenInEditor) {
      onOpenInEditor(payload);
      return;
    }

    if (typeof window !== "undefined") {
      const event = new CustomEvent<OpenReviewInEditorPayload>(
        OPEN_REVIEW_IN_EDITOR_EVENT,
        { detail: payload, cancelable: true },
      );
      window.dispatchEvent(event);
      if (event.defaultPrevented) return;
    }

    if (activeEntry) {
      if (page && page.currentSessionId) {
        void openAgentArtifact({
          owner: {
            projectId: page.projectId,
            chatId: page.chatId,
            sessionId: page.currentSessionId,
          },
          resource: activeEntry.resource,
          target: activeEntry.diffRef ? "diff" : "workingTreeDiff",
          diffRef: activeEntry.diffRef,
        });
        return;
      }
      void useWorkbenchStore
        .getState()
        .openDiff(activeEntry.resource, undefined, activeEntry.diffRef);
    }
    if (effectiveChatId) {
      enterEditorModeFromChat(effectiveProjectId, effectiveChatId);
    }
  };

  const hintText =
    scope === "thisTurn"
      ? "Latest turn changes · Refresh to update"
      : scope === "thisChat"
        ? "All edits across this chat · Refresh to update"
        : "Project Git changes · not attributed to this chat";

  return (
    <section ref={rootRef} className="changes-pane" aria-label="Chat changes">
      <ChangesToolbar
        scope={scope}
        onScopeChange={(next) => {
          setScope(next);
          setSelectedKey(null);
        }}
        counts={{
          thisTurn: thisTurnResult.entries.length,
          thisChat: thisChatResult.entries.length,
          unstaged: unstagedResult.entries.length,
          staged: stagedResult.entries.length,
          allGit: allGitCount,
        }}
        gitAvailable={gitAvailable}
        totals={totals}
        viewMode={viewMode}
        onViewModeChange={(mode) => {
          setViewMode(mode);
          if (mode === "stacked" && activeKey) setScrollRequest((n) => n + 1);
        }}
        effectiveDiffStyle={effectiveDiffStyle}
        narrowPane={narrowPane}
        onDiffStyleChange={setDiffStyle}
        railOpen={railOpen}
        onToggleRail={() => setRailOpen((open) => !open)}
        activeIndex={activeIndex}
        totalFiles={result.entries.length}
        onStep={stepFile}
        refreshing={refreshing}
        onRefresh={handleRefresh}
        canOpenInEditor={canOpenInEditor}
        onOpenInEditor={handleOpenInEditor}
      />

      <p className="changes-pane__hint">{hintText}</p>
      {error ? (
        <p className="changes-pane__error" role="alert">
          {error}
        </p>
      ) : null}
      {result.truncated ? (
        <p className="changes-pane__status" role="status">
          Showing a bounded partial list of changes.
        </p>
      ) : null}

      {result.entries.length === 0 && !result.truncated ? (
        <p className="resource-state changes-pane__empty">
          No changes in this scope.
        </p>
      ) : (
        <div
          className={`changes-pane__body${compactRail ? " changes-pane__body--stacked-rail" : ""}`}
        >
          {railOpen && result.entries.length > 0 ? (
            <ChangesFileRail
              entries={result.entries}
              activeKey={activeKey}
              onSelect={selectEntry}
              compact={compactRail}
            />
          ) : null}
          <div ref={scrollRef} className="changes-surface">
            {viewMode === "single" && activeEntry ? (
              <section
                aria-label={`Changes ${activeEntry.resource.relativePath}`}
                className="changes-detail"
              >
                {activeEntry.unavailable ? (
                  <p className="resource-state">{activeEntry.unavailable}</p>
                ) : (
                  <ChangesFileDiff
                    key={`${scope}:${activeKey}:${revision}`}
                    entry={activeEntry}
                    diffStyle={effectiveDiffStyle}
                    chatId={effectiveChatId}
                    showHeader
                  />
                )}
              </section>
            ) : null}
            {viewMode === "stacked" ? (
              <StackedChangesList
                entries={result.entries}
                activeKey={activeKey}
                onSelectKey={selectEntry}
                diffStyle={effectiveDiffStyle}
                chatId={effectiveChatId}
                scope={scope}
                revision={revision}
                scrollContainerRef={scrollRef}
                scrollRequest={scrollRequest}
              />
            ) : null}
          </div>
        </div>
      )}
    </section>
  );
});

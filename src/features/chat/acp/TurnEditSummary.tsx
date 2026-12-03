import { memo, useMemo, useState } from "react";
import { createPortal } from "react-dom";
import { ChevronRight, FileText } from "../../../ui/leanIcons";

import type {
  AcpChatPage,
  AcpMutationResult,
  AgentEditDisposition,
  AgentEditDispositionState,
  TurnProjection,
} from "../../../domain/acp";
import { agentDiffKey } from "../../../domain/agentDiff";
import type { AgentArtifactOpenHandler } from "../../../domain/agentArtifact";
import { resourceKey } from "../../../domain/resourceIdentity";
import { isTauriRuntime } from "../../../ports/desktopRuntime";
import { useWorkbenchStore } from "../../../app/store";
import { useAgentChangesState } from "../../../workbench/agentChangesState";
import { projectChatEditSummary } from "./chatEditSummary";
import { chatFileChipBasename } from "./chatFileChip";
import { DeferredInlineSavedDiff as InlineSavedDiff } from "./DeferredChatDetails";
import { FileChangeTotals } from "./FileChangeTotals";
import { ChatFileChip } from "./FileChip";
import { rootDisplayName } from "./rootDisplayName";
import { useTurnWorkspaceChanges } from "./turnWorkspaceBridge";
import type { TurnWorkspaceChange } from "./turnWorkspaceChanges";
import { editDiffAction } from "./chatEditSummary";
import { projectChangeResource } from "./agentEditSummary";
import { BackgroundTerminalSlot } from "./BackgroundTerminalSlot";

interface TurnEditSummaryProps {
  page: AcpChatPage;
  rootLabels: Readonly<Record<string, string>>;
  countIncomplete: boolean;
  workspaceChanges?: readonly TurnWorkspaceChange[];
  workspaceIncomplete?: boolean;
  onOpenResource?: AgentArtifactOpenHandler;
  onRecordDisposition?: (
    disposition: AgentEditDisposition,
  ) => Promise<AcpMutationResult>;
  onReview?: () => void;
}

/** The composer dock keeps only the background terminals. */
export const DockTerminals = memo(function DockTerminals({
  page,
  rootLabels,
}: Pick<TurnEditSummaryProps, "page" | "rootLabels">) {
  return <BackgroundTerminalSlot page={page} rootLabels={rootLabels} />;
});

/** The chat's changed files as a transcript card; the composer dock, when
 * given, keeps only the background terminals. */
export const TurnEditSummary = memo(function TurnEditSummary({
  dock,
  ...props
}: TurnEditSummaryProps & { dock?: HTMLElement | null }) {
  return (
    <>
      {dock
        ? createPortal(
            <DockTerminals page={props.page} rootLabels={props.rootLabels} />,
            dock,
          )
        : null}
      <ChangedFiles {...props} />
    </>
  );
});

function ChangedFiles({
  page,
  rootLabels,
  countIncomplete,
  workspaceChanges,
  workspaceIncomplete = false,
  onOpenResource,
  onRecordDisposition,
  onReview,
}: TurnEditSummaryProps) {
  const fetchedWorkspaceChanges = useTurnWorkspaceChanges(
    page,
    workspaceChanges === undefined && isTauriRuntime(),
  );
  const workspace = workspaceChanges ?? fetchedWorkspaceChanges.changes;
  const incomplete =
    workspaceIncomplete || fetchedWorkspaceChanges.incompleteTurnIds.size > 0;
  const summary = useMemo(
    () => projectChatEditSummary(page, workspace, incomplete),
    [page, workspace, incomplete],
  );
  const [expanded, setExpanded] = useState(false);
  const [recording, setRecording] = useState<AgentEditDispositionState | null>(
    null,
  );
  const [dispositionError, setDispositionError] = useState(false);
  const [previewKey, setPreviewKey] = useState<string | null>(null);
  if (summary.changes.length === 0) return null;
  const multiRoot = Object.keys(rootLabels).length > 1;
  const summaryIncomplete =
    countIncomplete ||
    summary.omittedCount > 0 ||
    summary.sourceTruncated ||
    summary.rejectedUnsafeOrStale;
  const sameSession = (change: (typeof summary.changes)[number]) =>
    change.turn.sessionId === page.currentSessionId;

  async function recordDisposition(
    state: AgentEditDispositionState,
    turn: TurnProjection,
  ) {
    if (!onRecordDisposition || recording) return;
    setRecording(state);
    setDispositionError(false);
    try {
      await onRecordDisposition({
        projectId: page.projectId,
        chatId: page.chatId,
        sessionId: turn.sessionId,
        turnId: turn.id,
        expectedRevision: turn.revision,
        state,
      });
    } catch {
      setDispositionError(true);
    } finally {
      setRecording(null);
    }
  }

  const noun = summary.changes.length === 1 ? "file" : "files";
  function open(change: (typeof summary.changes)[number]) {
    const { resource } = editDiffAction(change);
    if (resource && sameSession(change))
      onOpenResource?.(
        resource,
        change.diffRef ? "diff" : "workingTreeDiff",
        {
          projectId: page.projectId,
          chatId: page.chatId,
          sessionId: change.turn.sessionId,
        },
        change.diffRef,
      );
  }
  let latestTurnId: string | null = null;
  for (let i = page.turns.length - 1; i >= 0; i -= 1) {
    if (page.turns[i].sessionId === page.currentSessionId) {
      latestTurnId = page.turns[i].id;
      break;
    }
  }
  const reviewScope =
    latestTurnId &&
    summary.changes.every((change) => change.turn.id === latestTurnId)
      ? "thisTurn"
      : "thisChat";
  function openChanges(focusResourceKey: string | null = null) {
    useAgentChangesState.getState().show(
      {
        projectId: page.projectId,
        chatId: page.chatId,
        sessionId: page.currentSessionId,
      },
      useWorkbenchStore.getState().projectGeneration,
      { scope: reviewScope, focusResourceKey },
    );
  }
  const fileLabel = summaryIncomplete
    ? `Showing ${summary.changes.length} changed ${noun}`
    : `${summary.changes.length} ${noun} changed`;
  // Review opens this chat's changes in the Agent right pane when reviewable.
  const reviewable = onOpenResource
    ? summary.changes.find(
        (change) => sameSession(change) && editDiffAction(change).resource,
      )
    : undefined;
  const reviewTurns = [
    ...new Set(
      summary.changes
        .filter((change) => change.resource.kind === "resource")
        .map((change) => change.turn),
    ),
  ].filter((turn) => turn.sessionId === page.currentSessionId);

  return (
    <section
      className={`acp-file-changes${!expanded ? " acp-file-changes--collapsed" : ""}`}
      aria-label="Files edited in this chat"
      data-chat-id={page.chatId}
    >
      <div className="acp-file-changes__bar">
        <button
          className="acp-file-changes__header"
          type="button"
          aria-expanded={expanded}
          onClick={() => {
            setExpanded(!expanded);
            if (expanded) setPreviewKey(null);
          }}
        >
          <strong>{fileLabel}</strong>
          {dispositionError ? (
            <span className="acp-file-changes__error">Needs attention</span>
          ) : null}
          <FileChangeTotals
            changes={summary.changes}
            incomplete={summaryIncomplete}
          />
        </button>
        {reviewable ? (
          <button
            type="button"
            className="acp-file-changes__open"
            title="Review changes in right pane"
            onClick={() => openChanges(null)}
          >
            <FileText size={14} aria-hidden="true" />
            Review
          </button>
        ) : null}
      </div>
      {expanded ? (
        <ul>
          {summary.changes.map((change) => {
            const action = editDiffAction(change);
            // The projection admits only changes that name a project file.
            const resource = projectChangeResource(change)!;
            const key = resourceKey(resource);
            const rootName = rootDisplayName(rootLabels, resource.rootId);
            const qualifiedLabel = `${rootName} / ${resource.relativePath}`;
            const admitted = chatFileChipBasename(resource.relativePath);
            const chip = admitted ? (
              <ChatFileChip
                path={resource.relativePath}
                rootLabel={multiRoot ? rootName : null}
                additions={change.additions}
                deletions={change.deletions}
              />
            ) : (
              <span className="acp-resource-unavailable">unavailable</span>
            );
            const counted =
              change.additions !== null || change.deletions !== null;
            const inSession = sameSession(change);
            const diffKey = change.diffRef
              ? agentDiffKey(change.diffRef)
              : null;
            return (
              <li key={key}>
                {admitted && inSession && onOpenResource ? (
                  <button
                    type="button"
                    className="acp-resource-action"
                    aria-label={`Review ${qualifiedLabel} in Changes`}
                    title="Inspect in Changes pane"
                    onClick={() => openChanges(key)}
                  >
                    {chip}
                    <ChevronRight size={14} aria-hidden="true" />
                  </button>
                ) : (
                  chip
                )}
                {change.operation === "deleted" ||
                change.operation === "renamed" ? (
                  <span className="acp-change-operation">
                    {change.operation}
                  </span>
                ) : null}
                {admitted && counted ? null : (
                  <FileChangeTotals changes={[change]} />
                )}
                {admitted && action.resource && inSession && onOpenResource ? (
                  <button
                    type="button"
                    className="acp-file-changes__preview-toggle"
                    aria-label={`Open diff ${qualifiedLabel}`}
                    title={action.title}
                    data-tooltip="Open in Editor"
                    onClick={() => open(change)}
                  >
                    <FileText size={12} aria-hidden="true" />
                  </button>
                ) : null}
                {admitted && diffKey && inSession ? (
                  <button
                    type="button"
                    className="acp-file-changes__preview-toggle"
                    aria-label={`Preview saved diff ${qualifiedLabel}`}
                    aria-expanded={previewKey === diffKey}
                    onClick={() =>
                      setPreviewKey((current) =>
                        current === diffKey ? null : diffKey,
                      )
                    }
                  >
                    Preview
                  </button>
                ) : null}
                {change.diffRef && previewKey === diffKey ? (
                  <InlineSavedDiff
                    key={previewKey}
                    resource={resource}
                    diffRef={change.diffRef}
                  />
                ) : null}
              </li>
            );
          })}
        </ul>
      ) : null}
      {expanded && onRecordDisposition
        ? reviewTurns.map((turn) => {
            const n = page.turns.indexOf(turn) + 1 || turn.ordinal + 1;
            return (
              <div
                key={turn.id}
                className="acp-file-changes__disposition"
                aria-label={"Review turn " + n}
              >
                {reviewTurns.length > 1 ? <span>Turn {n}</span> : null}
                <button
                  type="button"
                  disabled={recording !== null}
                  onClick={() => void recordDisposition("accepted", turn)}
                >
                  {recording === "accepted" ? "Recording…" : "Mark reviewed"}
                </button>
                <button
                  type="button"
                  disabled={recording !== null}
                  onClick={() => void recordDisposition("rejected", turn)}
                >
                  {recording === "rejected" ? "Recording…" : "Needs follow-up"}
                </button>
                <span>
                  This records review status only. It does not apply or revert
                  files.
                </span>
              </div>
            );
          })
        : null}
      {expanded && onReview ? (
        <div className="acp-file-changes__review">
          <button type="button" onClick={onReview}>
            Review changes
          </button>
          <span>Ask the agent to review the uncommitted changes.</span>
        </div>
      ) : null}
      {expanded && dispositionError ? (
        <p className="acp-file-changes__disclosure" role="alert">
          The edit disposition was not recorded. No workspace files were
          changed.
        </p>
      ) : null}
      {expanded && summary.omittedCount > 0 ? (
        <p className="acp-file-changes__disclosure">
          {summary.omittedCount} additional changed files not shown.
        </p>
      ) : null}
      {expanded && summary.sourceTruncated ? (
        <p className="acp-file-changes__disclosure">
          Change tracking is incomplete; additional changed files may not be
          shown.
        </p>
      ) : null}
      {expanded && summary.rejectedUnsafeOrStale ? (
        <p className="acp-file-changes__disclosure">
          Unsafe or stale change records were not shown.
        </p>
      ) : null}
    </section>
  );
}

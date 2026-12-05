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
import { acpDesktop } from "../../../services/acpDesktop";
import { useWorkbenchStore } from "../../../app/store";
import { useAgentChangesState } from "../../../shared/state/agentChangesState";
import { editDiffAction, projectChatEditSummary } from "./chatEditSummary";
import { chatFileChipBasename } from "./chatFileChip";
import { DeferredInlineSavedDiff as InlineSavedDiff } from "./DeferredChatDetails";
import { FileChangeTotals } from "./FileChangeTotals";
import { ChatFileChip } from "./FileChip";
import { rootDisplayName } from "./rootDisplayName";
import { useTurnWorkspaceChanges } from "./turnWorkspaceBridge";
import type { TurnWorkspaceChange } from "./turnWorkspaceChanges";
import { projectChangeResource } from "./agentEditSummary";
import { BackgroundTerminalSlot } from "./BackgroundTerminalSlot";

interface TurnEditSummaryProps {
  page: AcpChatPage;
  turn?: TurnProjection;
  rootLabels?: Readonly<Record<string, string>>;
  countIncomplete?: boolean;
  workspaceChanges?: readonly TurnWorkspaceChange[];
  workspaceIncomplete?: boolean;
  onOpenResource?: AgentArtifactOpenHandler;
  onOpenInEditor?: AgentArtifactOpenHandler;
  onRecordDisposition?: (
    disposition: AgentEditDisposition,
  ) => Promise<AcpMutationResult>;
  onReview?: () => void;
}

const EMPTY_LABELS: Readonly<Record<string, string>> = {};

/** The composer dock keeps only the background terminals. */
export const DockTerminals = memo(function DockTerminals({
  page,
  rootLabels = EMPTY_LABELS,
  dock,
}: Pick<TurnEditSummaryProps, "page" | "rootLabels"> & {
  dock?: HTMLElement | null;
}) {
  const slot = <BackgroundTerminalSlot page={page} rootLabels={rootLabels} />;
  return dock === undefined ? slot : dock && createPortal(slot, dock);
});

/** A turn's (or chat's) changed files as a transcript card. */
export const TurnEditSummary = memo(function TurnEditSummary({
  page,
  turn,
  rootLabels = EMPTY_LABELS,
  countIncomplete = false,
  workspaceChanges,
  workspaceIncomplete = false,
  onOpenResource,
  onOpenInEditor,
  onRecordDisposition = acpDesktop.recordAgentEditDisposition,
  onReview,
}: TurnEditSummaryProps) {
  const fetched = useTurnWorkspaceChanges(
    page,
    workspaceChanges === undefined && isTauriRuntime(),
  );
  const workspace = workspaceChanges ?? fetched.changes;
  const incomplete =
    workspaceIncomplete ||
    (turn
      ? fetched.incompleteTurnIds.has(turn.id)
      : fetched.incompleteTurnIds.size > 0);
  const summary = useMemo(
    () =>
      projectChatEditSummary(
        turn ? { ...page, turns: [turn] } : page,
        workspace,
        incomplete,
      ),
    [page, turn, workspace, incomplete],
  );
  const ownerKey = page.chatId + page.currentSessionId;
  const [expandedOwner, setExpandedOwner] = useState<string | null>(null);
  const expanded = expandedOwner === ownerKey;
  const [recording, setRecording] = useState<AgentEditDispositionState | null>(
    null,
  );
  const [dispositionError, setDispositionError] = useState(false);
  const [previewKey, setPreviewKey] = useState<string | null>(null);
  const count = summary.changes.length;
  if (!count) return null;
  const multiRoot = Object.keys(rootLabels).length > 1;
  const summaryIncomplete =
    countIncomplete ||
    summary.omittedCount > 0 ||
    summary.sourceTruncated ||
    summary.rejectedUnsafeOrStale;
  const inCurrentSession = (t: TurnProjection) =>
    t.sessionId === page.currentSessionId;
  const owner = {
    projectId: page.projectId,
    chatId: page.chatId,
    sessionId: page.currentSessionId,
  };

  async function recordDisposition(
    state: AgentEditDispositionState,
    t: TurnProjection,
  ) {
    if (recording) return;
    setRecording(state);
    setDispositionError(false);
    try {
      await onRecordDisposition({
        ...owner,
        sessionId: t.sessionId,
        turnId: t.id,
        expectedRevision: t.revision,
        state,
      });
    } catch {
      setDispositionError(true);
    } finally {
      setRecording(null);
    }
  }

  const noun = count === 1 ? "file" : "files";
  const latestTurnId = page.turns.filter(inCurrentSession).at(-1)?.id;
  const reviewScope =
    latestTurnId && summary.changes.every((c) => c.turn.id === latestTurnId)
      ? "thisTurn"
      : "thisChat";
  const fileLabel = summaryIncomplete
    ? `Showing ${count} changed ${noun}`
    : `${count} ${noun} changed`;
  const reviewable = onOpenResource
    ? summary.changes.find(
        (c) => inCurrentSession(c.turn) && editDiffAction(c).resource,
      )
    : undefined;
  const openChanges = (
    focusResourceKey: string | null = turn &&
    reviewScope === "thisChat" &&
    reviewable
      ? resourceKey(editDiffAction(reviewable).resource!)
      : null,
  ) =>
    useAgentChangesState
      .getState()
      .show(owner, useWorkbenchStore.getState().projectGeneration, {
        scope: reviewScope,
        focusResourceKey,
        turnId: turn?.id ?? null,
      });
  const reviewTurns = [
    ...new Set(
      summary.changes
        .filter((c) => c.resource.kind === "resource")
        .map((c) => c.turn),
    ),
  ].filter(inCurrentSession);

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
            setExpandedOwner(expanded ? null : ownerKey);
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
            onClick={() => openChanges()}
          >
            <FileText size={14} aria-hidden="true" />
            Review
          </button>
        ) : null}
      </div>
      {expanded && (
        <>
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
              const canAct = admitted && inCurrentSession(change.turn);
              const diffKey = change.diffRef
                ? agentDiffKey(change.diffRef)
                : null;
              return (
                <li key={key}>
                  {canAct && onOpenResource ? (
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
                  {(change.operation === "deleted" ||
                    change.operation === "renamed") && (
                    <span className="acp-change-operation">
                      {change.operation}
                    </span>
                  )}
                  {!(admitted && counted) && (
                    <FileChangeTotals changes={[change]} />
                  )}
                  {canAct &&
                    action.resource &&
                    (onOpenInEditor || onOpenResource) && (
                      <button
                        type="button"
                        className="acp-file-changes__preview-toggle"
                        aria-label={`Open diff ${qualifiedLabel}`}
                        title={action.title}
                        data-tooltip="Open in Editor"
                        onClick={() =>
                          (onOpenInEditor ?? onOpenResource)!(
                            action.resource!,
                            change.diffRef ? "diff" : "workingTreeDiff",
                            { ...owner, sessionId: change.turn.sessionId },
                            change.diffRef,
                          )
                        }
                      >
                        <FileText size={12} aria-hidden="true" />
                      </button>
                    )}
                  {canAct && diffKey && (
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
                  )}
                  {change.diffRef && previewKey === diffKey && (
                    <InlineSavedDiff
                      key={previewKey}
                      resource={resource}
                      diffRef={change.diffRef}
                    />
                  )}
                </li>
              );
            })}
          </ul>
          {reviewTurns.map((t) => {
            const n = page.turns.indexOf(t) + 1 || t.ordinal + 1;
            return (
              <div
                key={t.id}
                className="acp-file-changes__disposition"
                aria-label={"Review turn " + n}
              >
                {reviewTurns.length > 1 && <span>Turn {n}</span>}
                {(
                  [
                    ["accepted", "Mark reviewed"],
                    ["rejected", "Needs follow-up"],
                  ] as const
                ).map(([state, label]) => (
                  <button
                    key={state}
                    type="button"
                    disabled={recording !== null}
                    onClick={() => void recordDisposition(state, t)}
                  >
                    {recording === state ? "Recording…" : label}
                  </button>
                ))}
                <span>
                  This records review status only. It does not apply or revert
                  files.
                </span>
              </div>
            );
          })}
          {onReview && (!turn || inCurrentSession(turn)) && (
            <div className="acp-file-changes__review">
              <button type="button" onClick={onReview}>
                Review changes
              </button>
              <span>Ask the agent to review the uncommitted changes.</span>
            </div>
          )}
          {dispositionError && (
            <p className="acp-file-changes__disclosure" role="alert">
              The edit disposition was not recorded. No workspace files were
              changed.
            </p>
          )}
          {summary.omittedCount > 0 && (
            <p className="acp-file-changes__disclosure">
              {summary.omittedCount} additional changed files not shown.
            </p>
          )}
          {summary.sourceTruncated && (
            <p className="acp-file-changes__disclosure">
              Change tracking is incomplete; additional changed files may not be
              shown.
            </p>
          )}
          {summary.rejectedUnsafeOrStale && (
            <p className="acp-file-changes__disclosure">
              Unsafe or stale change records were not shown.
            </p>
          )}
        </>
      )}
    </section>
  );
});

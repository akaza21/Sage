import { readProjectGeneration } from "../../../../app/workbenchReads";
import { memo, useMemo, useState } from "react";
import { createPortal } from "react-dom";
import { ChevronRight, FileText } from "../../../../ui/leanIcons";

import type {
  AcpChatPage,
  AcpMutationResult,
  AgentEditDisposition,
  AgentEditDispositionState,
  TurnProjection,
} from "../../../../domain/acp";
import { agentDiffKey } from "../../../../domain/agentDiffIdentity";
import type { AgentArtifactOpenHandler } from "../../../../domain/agentArtifact";
import { resourceKey } from "../../../../domain/resourceIdentity";
import { isTauriRuntime } from "../../../../ports/desktopRuntime";
import { acpDesktop } from "../../../../services/acpDesktop";
import { useAgentChangesState } from "../../../../shared/state/agentChangesState";
import { editDiffAction, projectChatEditSummary } from "./chatEditSummary";
import { DeferredInlineSavedDiff as InlineSavedDiff } from "../activity/DeferredChatDetails";
import {
  FileChangeTotals,
  rootDisplayName,
} from "../activity/FileChangeTotals";
import { ChatFileChip, chatFileChipBasename } from "../activity/FileChip";
import { useTurnWorkspaceChanges } from "./turnWorkspaceBridge";
import type { TurnWorkspaceChange } from "./turnWorkspaceChanges";
import { projectChangeResource } from "./agentEditSummary";
import { BackgroundTerminalSlot } from "../activity/BackgroundTerminalSlot";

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
const revealCard = (el: HTMLElement | null) =>
  el?.parentElement?.scrollIntoView?.({ block: "nearest" });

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
  const { projectId, chatId, currentSessionId: sessionId, turns } = page;
  const ownerKey = chatId + sessionId;
  const [expandedOwner, setExpandedOwner] = useState<string | null>(null);
  const [recording, setRecording] = useState<AgentEditDispositionState | null>(
    null,
  );
  const [dispositionError, setDispositionError] = useState(false);
  const [previewKey, setPreviewKey] = useState<string | null>(null);
  const expanded = expandedOwner === ownerKey;
  const count = summary.changes.length;
  if (!count) return null;
  const multiRoot = Object.keys(rootLabels).length > 1;
  const summaryIncomplete =
    countIncomplete ||
    summary.omittedCount > 0 ||
    summary.sourceTruncated ||
    summary.rejectedUnsafeOrStale;
  const inCurrentSession = (t: TurnProjection) => t.sessionId === sessionId;
  const owner = { projectId, chatId, sessionId };
  type ActiveOwner = Omit<typeof owner, "sessionId"> & {
    sessionId: NonNullable<AcpChatPage["currentSessionId"]>;
  };

  const recordDisposition = (
    state: AgentEditDispositionState,
    t: TurnProjection,
  ) => {
    if (recording) return;
    setRecording(state);
    setDispositionError(false);
    void onRecordDisposition({
      ...(owner as ActiveOwner),
      turnId: t.id,
      expectedRevision: t.revision,
      state,
    })
      .catch(() => setDispositionError(true))
      .finally(() => setRecording(null));
  };

  const noun = count === 1 ? "file" : "files";
  const latestTurnId = turns.filter(inCurrentSession).at(-1)?.id;
  const reviewScope =
    latestTurnId && summary.changes.every((c) => c.turn.id === latestTurnId)
      ? "thisTurn"
      : "thisChat";
  const openDiff = onOpenInEditor ?? onOpenResource;
  const reviewResource = onOpenResource
    ? summary.changes
        .map((c) =>
          inCurrentSession(c.turn) ? editDiffAction(c).resource : null,
        )
        .find(Boolean)
    : null;
  const openChanges = (
    focusResourceKey: string | null = turn &&
    reviewScope === "thisChat" &&
    reviewResource
      ? resourceKey(reviewResource)
      : null,
  ) =>
    useAgentChangesState.getState().show(owner, readProjectGeneration(), {
      scope: reviewScope,
      focusResourceKey,
      turnId: turn?.id ?? null,
    });
  const reviewTurns = [
    ...new Set(
      summary.changes
        .filter(
          (c) => c.resource.kind === "resource" && inCurrentSession(c.turn),
        )
        .map((c) => c.turn),
    ),
  ];

  return (
    <section
      className={`acp-file-changes${!expanded ? " acp-file-changes--collapsed" : ""}`}
      aria-label="Files edited in this chat"
      data-chat-id={chatId}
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
          <strong>
            {summaryIncomplete
              ? `Showing ${count} changed ${noun}`
              : `${count} ${noun} changed`}
          </strong>
          {dispositionError && (
            <span className="acp-file-changes__error">Needs attention</span>
          )}
          <FileChangeTotals
            changes={summary.changes}
            incomplete={summaryIncomplete}
          />
        </button>
        {reviewResource && (
          <button
            type="button"
            className="acp-file-changes__open"
            title="Review changes in right pane"
            onClick={() => openChanges()}
          >
            <FileText size={14} aria-hidden="true" />
            Review
          </button>
        )}
      </div>
      {expanded && (
        <>
          <ul ref={revealCard}>
            {summary.changes.map((change) => {
              const { resource: diffRes, title: diffTitle } =
                editDiffAction(change);
              // The projection admits only changes that name a project file.
              const resource = projectChangeResource(change)!;
              const { rootId, relativePath } = resource;
              const key = resourceKey(resource);
              const rootName = rootDisplayName(rootLabels, rootId);
              const qualifiedLabel = `${rootName} / ${relativePath}`;
              const admitted = chatFileChipBasename(relativePath);
              const { additions, deletions, diffRef, operation } = change;
              const chip = admitted ? (
                <ChatFileChip
                  path={relativePath}
                  rootLabel={multiRoot ? rootName : null}
                  additions={additions}
                  deletions={deletions}
                />
              ) : (
                <span className="acp-resource-unavailable">unavailable</span>
              );
              const counted = additions != null || deletions != null;
              const canAct = admitted && inCurrentSession(change.turn);
              const diffKey = diffRef ? agentDiffKey(diffRef) : null;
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
                  {operation === "deleted" && (
                    <span className="acp-change-operation">deleted</span>
                  )}
                  {!(admitted && counted) && (
                    <FileChangeTotals changes={[change]} />
                  )}
                  {canAct && diffRes && openDiff && (
                    <button
                      type="button"
                      className="acp-file-changes__preview-toggle"
                      aria-label={`Open diff ${qualifiedLabel}`}
                      title={diffTitle}
                      data-tooltip="Open in Editor"
                      onClick={() =>
                        openDiff(
                          diffRes,
                          diffRef ? "diff" : "workingTreeDiff",
                          owner as ActiveOwner,
                          diffRef,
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
                        setPreviewKey(previewKey === diffKey ? null : diffKey)
                      }
                    >
                      Preview
                    </button>
                  )}
                  {diffRef && previewKey === diffKey && (
                    <InlineSavedDiff
                      key={previewKey}
                      resource={resource}
                      diffRef={diffRef}
                    />
                  )}
                </li>
              );
            })}
          </ul>
          {reviewTurns.map((t) => {
            const n = turns.indexOf(t) + 1 || t.ordinal + 1;
            return (
              <div
                key={t.id}
                className="acp-file-changes__disposition"
                aria-label={`Review turn ${n}`}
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
                    onClick={() => recordDisposition(state, t)}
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

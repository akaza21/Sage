import { FileText, FileDiff, RefreshCw } from "../../ui/leanIcons";
import { useContext, useEffect } from "react";

import {
  AgentChatOwnerScopeContext,
  usePinnedAgentChatOwner,
} from "../../shared/state/agentChatOwner";
import {
  dispatchAttachChatContext,
  dispatchCaptureChatOwnership,
  dispatchOpenFile,
  useDiffCommentBusy,
} from "../../app/workbenchReads";
import {
  dispatchLoadDiff,
  evictCachedDiff,
  useCachedTabDiff,
} from "./state/selectors";
import { acpProjectionStoreFor } from "../chat";
import { snapshotProjectionRevision } from "../files";
import { diffCacheKey } from "../../domain/diffIdentity";
import {
  SAVED_EDIT_UNAVAILABLE,
  CHAT_CHANGED_WHILE_LOADING,
  isSnapshotDiffTab,
} from "../../domain/agentDiffIdentity";
import { sameResource } from "../../domain/resourceIdentity";
import {
  diffLineCommentContext,
  type DiffLineCommentContext,
  type DiffLineSide,
} from "../../domain/attachedContext";
import type { AgentDiffRef } from "../../domain/agentDiffIdentity";
import type { WorkbenchTab } from "../../domain/chat";
import type { CanvasSurfaceOptions } from "../../shared/state/chatArtifactsStore";
import { Notice } from "../../ui/Notice";
import { ResourceStateNotice } from "../../ui/ResourceStateNotice";
import { DiffHunks } from "./DiffHunks";
import { LineCommentComposer } from "./DiffLineCommentComposer";

function DiffLineCommentComposer({
  diffRef,
  side,
  line,
  onAdd,
}: {
  diffRef: AgentDiffRef;
  side: DiffLineSide;
  line: number;
  onAdd: (context: DiffLineCommentContext) => boolean;
}) {
  return (
    <LineCommentComposer
      side={side}
      line={line}
      scopePrefix="diff"
      onSubmit={(note) => {
        try {
          return onAdd(diffLineCommentContext(diffRef, side, line, line, note));
        } catch {
          return false;
        }
      }}
    />
  );
}
import {
  useOpenProject,
  useProjectGeneration,
  useProjectTransitioning,
} from "../../app/workbenchReads";
import { useGitStatus } from "../git";

export function DiffSurface({
  tab,
  readOnly = false,
  hostHeader = false,
}: {
  tab: WorkbenchTab;
} & CanvasSurfaceOptions) {
  const snapshot = isSnapshotDiffTab(tab);
  return tab.diffRef ? (
    <SnapshotDiffSurface
      tab={tab}
      commentEnabled={readOnly}
      hostHeader={hostHeader}
    />
  ) : (
    <DiffDocument
      tab={tab}
      unavailable={snapshot}
      workingTreeNotice={readOnly && !snapshot}
      hostHeader={hostHeader}
    />
  );
}

function SnapshotDiffSurface({
  tab,
  commentEnabled,
  hostHeader,
}: {
  tab: WorkbenchTab;
  commentEnabled: boolean;
  hostHeader: boolean;
}) {
  const project = useOpenProject();
  const projectGeneration = useProjectGeneration();
  const projectTransitioning = useProjectTransitioning();
  const ref = tab.diffRef!;
  const current = acpProjectionStoreFor(ref.chatId)(
    (projection) =>
      snapshotProjectionRevision(
        { project, projectGeneration, projectTransitioning },
        ref,
        projection,
      ) !== null,
  );
  return (
    <DiffDocument
      tab={tab}
      unavailable={!current}
      commentEnabled={commentEnabled}
      hostHeader={hostHeader}
    />
  );
}

function DiffDocument({
  tab,
  unavailable = false,
  commentEnabled = false,
  workingTreeNotice = false,
  hostHeader = false,
}: {
  tab: WorkbenchTab;
  unavailable?: boolean;
  commentEnabled?: boolean;
  workingTreeNotice?: boolean;
  hostHeader?: boolean;
}) {
  const inChatScope = useContext(AgentChatOwnerScopeContext);
  const focusedChatId = usePinnedAgentChatOwner();
  const captureChatOwnership = dispatchCaptureChatOwnership;
  const attachChatContext = dispatchAttachChatContext;
  const loadDiff = dispatchLoadDiff;
  const openFile = dispatchOpenFile;
  const commentBusy = useDiffCommentBusy(focusedChatId);
  const { resource: tabResource, repository: tabRepository, diffRef } = tab;
  const snapshot = isSnapshotDiffTab(tab);
  const path = tabResource?.relativePath ?? tab.title;
  const repositories = useGitStatus();
  const cached = useCachedTabDiff(tabRepository, tabResource, diffRef);
  const diff = unavailable
    ? {
        phase: "error" as const,
        message: SAVED_EDIT_UNAVAILABLE,
      }
    : cached;
  const failure = diff?.phase === "error" ? diff.message : null;
  const appReason =
    failure === SAVED_EDIT_UNAVAILABLE ||
    failure === CHAT_CHANGED_WHILE_LOADING;
  const change = snapshot
    ? undefined
    : repositories.roots
        .flatMap((repository) => repository.changes)
        .find((candidate) => sameResource(candidate.resource, tabResource));
  const visibleCounts =
    diff?.phase === "ready" && !diff.value.binary && !diff.value.truncated
      ? diff.value.hunks.reduce(
          (counts, hunk) => {
            for (const line of hunk.lines) {
              if (line.kind === "added") counts.additions += 1;
              if (line.kind === "removed") counts.deletions += 1;
            }
            return counts;
          },
          { additions: 0, deletions: 0 },
        )
      : null;
  // A complete diff is what the body shows, so its counts win over Git status,
  // which can be older than the diff or come from a fixture with no hunks.
  const additions = visibleCounts?.additions ?? change?.additions;
  const deletions = visibleCounts?.deletions ?? change?.deletions;

  const counts = (
    <div className="diff-header__counts">
      <span>{additions != null && `+${additions}`}</span>
      <span>{deletions != null && `-${deletions}`}</span>
    </div>
  );

  const canComment =
    (commentEnabled || inChatScope) &&
    !commentBusy &&
    focusedChatId === diffRef?.chatId;
  const addContext = (context: DiffLineCommentContext) => {
    if (!canComment || !focusedChatId) return false;
    const intent = captureChatOwnership(focusedChatId);
    return intent ? attachChatContext(intent, context) : false;
  };

  const refreshDiff = () => {
    // The mounted, enabled Refresh button owns the availability checks.
    if (!tabResource) return;
    const key = diffCacheKey(tabRepository, tabResource, diffRef);
    evictCachedDiff(key);
    void loadDiff(tabResource, tabRepository, diffRef);
  };

  useEffect(() => {
    if (tabResource && !unavailable) {
      if (diffRef) void loadDiff(tabResource, tabRepository, diffRef);
      else void loadDiff(tabResource, tabRepository);
    }
  }, [loadDiff, tabResource, tabRepository, diffRef, unavailable]);

  return (
    <section
      className="diff-surface resource-document"
      aria-label={`Diff for ${path}`}
    >
      {workingTreeNotice && (
        <p role="status">
          Current working-tree changes against Git; may include edits from other
          turns.
        </p>
      )}
      {!hostHeader && (
        <header className="diff-header">
          <div className="diff-header__path">
            <FileDiff size={16} aria-hidden="true" />
            <span>{path}</span>
          </div>
          {counts}
        </header>
      )}
      <div className="diff-toolbar">
        <span className="diff-toolbar__scope">
          {snapshot
            ? "Saved agent change"
            : "Changes since HEAD (or initial tree)"}
        </span>
        {hostHeader ? (
          counts
        ) : (
          <span className="diff-toolbar__hint">Read-only</span>
        )}
        <div
          className="diff-toolbar__actions"
          role="group"
          aria-label="Diff actions"
        >
          {tabResource && !unavailable && (
            <button
              type="button"
              aria-label="Refresh diff"
              title="Refresh diff"
              disabled={!diff || diff.phase === "loading"}
              onClick={refreshDiff}
            >
              <RefreshCw size={14} aria-hidden="true" />
            </button>
          )}
          {tabResource && !snapshot && (
            <button
              type="button"
              aria-label="Open file"
              title="Open file"
              onClick={() => void openFile(tabResource)}
            >
              <FileText size={14} aria-hidden="true" />
            </button>
          )}
        </div>
      </div>
      {(!diff || diff.phase === "loading") && (
        <ResourceStateNotice state="loading" title="Loading diff…" />
      )}
      {failure !== null && (
        <Notice
          identity={`diff-load:${tab.id}`}
          severity="blocking"
          // A reason Sage wrote is the explanation; any other failure text
          // is a diagnostic under Details, capped at 1024 UTF-16 code units.
          message={appReason ? failure : "Could not load this diff."}
          details={appReason ? undefined : failure.slice(0, 1024)}
          action={
            diffRef && tabResource && !unavailable
              ? {
                  label: "Retry saved diff",
                  onClick: () => void loadDiff(tabResource, undefined, diffRef),
                }
              : undefined
          }
        />
      )}
      {diff?.phase === "ready" && (
        <DiffHunks
          diff={diff.value}
          label="Unified file diff"
          renderComment={
            canComment
              ? (line) =>
                  (line.newLine ?? line.oldLine) !== null &&
                  line.kind !== "meta" ? (
                    <DiffLineCommentComposer
                      diffRef={diffRef!}
                      side={line.newLine !== null ? "new" : "old"}
                      line={(line.newLine ?? line.oldLine)!}
                      onAdd={addContext}
                    />
                  ) : null
              : undefined
          }
        />
      )}
    </section>
  );
}

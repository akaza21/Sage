import {
  dispatchAttachChatContext,
  dispatchCaptureChatOwnership,
  dispatchSetChatComposer,
  readChatUiById,
  readWorkbenchNavigationSnapshot as readDiffProjectSnapshot,
  useDiffCommentBusy,
  useOpenProjectId,
} from "../../app/workbenchReads";
import { useEffect, useState } from "react";
import { snapshotProjectionRevision } from "../files";
import {
  diffLineCommentContext,
  type DiffLineCommentContext,
  type DiffLineSide,
} from "../../domain/attachedContext";
import type { AgentDiffRef } from "../../domain/agentDiffIdentity";
import type { ResourceRef } from "../../domain/resource";
import { resourceKey } from "../../domain/resourceIdentity";
import type { DiffLine, FileDiff } from "../../domain/editor";
import { getWorkbenchPorts } from "../../ports/workbenchRuntime";
import { acpDesktop } from "../../services/acpDesktop";
import { ResourceStateNotice } from "../../ui/ResourceStateNotice";
import { featureLoaders } from "../../shared/state/featureAdapters";
import { provenanceLabel, type ChangesEntry } from "./agentChanges";
import { LineCommentComposer } from "./DiffLineCommentComposer";

interface WorkingTreeLineNote {
  resource: ResourceRef;
  side: DiffLineSide;
  line: number;
  note: string;
}

function ChangesLineCommentComposer({
  diffRef,
  resource,
  side,
  line,
  onAddDiffComment,
  onAddWorkingTreeNote,
}: {
  diffRef?: AgentDiffRef;
  resource: ResourceRef;
  side: DiffLineSide;
  line: number;
  onAddDiffComment?: (context: DiffLineCommentContext) => boolean;
  onAddWorkingTreeNote?: (note: WorkingTreeLineNote) => boolean;
}) {
  return (
    <LineCommentComposer
      side={side}
      line={line}
      scopePrefix="changes-diff"
      placeholder="Add review feedback for the agent…"
      submitOnEnter
      onSubmit={(note) => {
        const trimmed = note.trim();
        if (diffRef && onAddDiffComment) {
          try {
            return onAddDiffComment(
              diffLineCommentContext(diffRef, side, line, line, trimmed),
            );
          } catch {
            return false;
          }
        }
        return Boolean(
          onAddWorkingTreeNote?.({ resource, side, line, note: trimmed }),
        );
      }}
    />
  );
}
import type { ChangesDiffStyle } from "./ChangesToolbar";
import { DiffHunks } from "./DiffHunks";
import { DiffHunksSplit } from "./DiffHunksSplit";
import { readCachedDiff, writeCachedDiff } from "./changesFileDiffCache";
import { snapshotFileDiff } from "./snapshotDiff";

export function ChangesFileDiff({
  entry,
  diffStyle = "unified",
  chatId = null,
  showHeader = false,
  refreshRevision = 0,
}: {
  entry: ChangesEntry;
  diffStyle?: ChangesDiffStyle;
  chatId?: string | null;
  showHeader?: boolean;
  refreshRevision?: number;
}) {
  const projectId = useOpenProjectId() ?? "";
  const resourceId = resourceKey(entry.resource);
  const cacheKey = entry.diffRef
    ? `snap:${JSON.stringify(entry.diffRef)}`
    : entry.blobHash
      ? `git:${projectId}:${resourceId}:${entry.gitScope ?? "all"}:${entry.blobHash}`
      : null;
  // Saved snapshots and blob-hashed Git entries use a stable string key so
  // unrelated status refreshes never refetch or flash "Loading diff...".
  // Entries without a blobHash fall back to object identity so edits with
  // identical line counts still revalidate in-place.
  const key = cacheKey ?? entry;
  const cached =
    cacheKey && refreshRevision === 0 ? readCachedDiff(cacheKey) : undefined;
  const [result, setResult] = useState<{
    resourceId: string;
    key: string | ChangesEntry;
    diff?: FileDiff;
    error?: string;
  } | null>(() => (cached ? { resourceId, key, diff: cached } : null));
  const sameResource = result?.resourceId === resourceId;
  const diff =
    cached ??
    (result?.key === key ? result.diff : sameResource ? result?.diff : null);
  const error = result?.key === key ? result.error : "";

  const effectiveChatId = chatId ?? entry.diffRef?.chatId ?? null;
  const commentBusy = useDiffCommentBusy(effectiveChatId);
  const canComment = Boolean(
    effectiveChatId &&
    !commentBusy &&
    (!entry.diffRef || entry.diffRef.chatId === effectiveChatId),
  );

  const addDiffComment = (context: DiffLineCommentContext) => {
    if (!canComment || !effectiveChatId) return false;
    const intent = dispatchCaptureChatOwnership(effectiveChatId);
    return intent ? dispatchAttachChatContext(intent, context) : false;
  };

  const addWorkingTreeNote = (note: WorkingTreeLineNote) => {
    if (!canComment || !effectiveChatId) return false;
    const intent = dispatchCaptureChatOwnership(effectiveChatId);
    if (!intent) return false;
    const existing = readChatUiById()[effectiveChatId]?.composerText ?? "";
    const tag = note.side === "old" ? "old line" : "line";
    const refLine = `\`${note.resource.relativePath}:${note.line}\` (${tag}): ${note.note}`;
    const next = existing.trim()
      ? `${existing.trimEnd()}\n${refLine}`
      : refLine;
    return dispatchSetChatComposer(intent, next);
  };

  useEffect(() => {
    if (cacheKey && refreshRevision === 0 && readCachedDiff(cacheKey)) {
      return;
    }
    let cancelled = false;
    const initial = readDiffProjectSnapshot();
    const activeProjectId = initial.project?.id;
    const generation = initial.projectGeneration;
    const ref = entry.diffRef;
    const revision = ref ? snapshotProjectionRevision(initial, ref) : null;
    const current = () => {
      const state = readDiffProjectSnapshot();
      return (
        !cancelled &&
        !state.projectTransitioning &&
        state.project?.id === activeProjectId &&
        state.projectGeneration === generation
      );
    };
    async function read() {
      if (
        !activeProjectId ||
        initial.projectTransitioning ||
        !initial.project?.roots.some(
          (root) => root.id === entry.resource.rootId,
        )
      )
        throw new Error("This resource is no longer in the active project.");
      if (ref) {
        const admission = await featureLoaders.admission();
        if (!current()) return;
        if (
          revision === null ||
          !admission.selectedSnapshotIsCurrent(readDiffProjectSnapshot(), ref)
        )
          throw new Error(
            "This saved edit is no longer available. Refresh changes.",
          );
        const snapshot = await acpDesktop.getFileSnapshot({
          ...ref,
          projectGeneration: String(initial.nativeTransitionEpoch) as never,
          expectedProjectionRevision: revision,
        });
        if (!current()) return;
        if (
          snapshotProjectionRevision(readDiffProjectSnapshot(), ref) !==
            revision ||
          !admission.selectedSnapshotIsCurrent(readDiffProjectSnapshot(), ref)
        )
          throw new Error(
            "The chat changed while loading this edit. Refresh changes.",
          );
        const computed = snapshotFileDiff(
          entry.resource,
          snapshot.oldText,
          snapshot.newText,
        );
        if (cacheKey) writeCachedDiff(cacheKey, computed);
        setResult({
          resourceId,
          key,
          diff: computed,
        });
      } else {
        const value = await getWorkbenchPorts().repository.getFileDiff(
          entry.resource,
          entry.gitScope,
        );
        if (!current()) return;
        if (
          !entry.blobHash &&
          readDiffProjectSnapshot().repositories !== initial.repositories
        )
          throw new Error(
            "Git status changed while loading this diff. Refresh changes.",
          );
        if (cacheKey) writeCachedDiff(cacheKey, value);
        setResult({ resourceId, key, diff: value });
      }
    }
    void read().catch((cause: unknown) => {
      if (current())
        setResult({ resourceId, key, error: String(cause).slice(0, 512) });
    });
    return () => {
      cancelled = true;
    };
    // Saved snapshot descriptors and blob-hashed live Git entries are keyed by content.
    // eslint-disable-next-line react-hooks/exhaustive-deps -- diff fetch is keyed by content descriptor key and refreshRevision
  }, [key, refreshRevision]);

  const renderUnifiedComment = canComment
    ? (line: DiffLine) => {
        const lineNum = line.newLine ?? line.oldLine;
        if (lineNum === null || line.kind === "meta") return null;
        return (
          <ChangesLineCommentComposer
            diffRef={entry.diffRef}
            resource={entry.resource}
            side={line.newLine !== null ? "new" : "old"}
            line={lineNum}
            onAddDiffComment={addDiffComment}
            onAddWorkingTreeNote={addWorkingTreeNote}
          />
        );
      }
    : undefined;

  const renderSplitComment = canComment
    ? (line: DiffLine, side: "old" | "new") => {
        const lineNum = side === "old" ? line.oldLine : line.newLine;
        if (lineNum === null || line.kind === "meta") return null;
        return (
          <ChangesLineCommentComposer
            diffRef={entry.diffRef}
            resource={entry.resource}
            side={side}
            line={lineNum}
            onAddDiffComment={addDiffComment}
            onAddWorkingTreeNote={addWorkingTreeNote}
          />
        );
      }
    : undefined;

  const badge = entry.statusBadge ?? "M";
  const body = error ? (
    <ResourceStateNotice
      state="error"
      title="Could not load this change"
      detail={error}
    />
  ) : diff ? (
    diffStyle === "split" ? (
      <DiffHunksSplit
        diff={diff}
        label="Split file diff"
        renderComment={renderSplitComment}
      />
    ) : (
      <DiffHunks
        diff={diff}
        label="Unified file diff"
        renderComment={renderUnifiedComment}
      />
    )
  ) : (
    <ResourceStateNotice state="loading" title="Loading diff..." />
  );

  return (
    <div
      className="changes-file-diff"
      data-changes-file-diff={resourceKey(entry.resource)}
    >
      {showHeader ? (
        <header className="changes-file-diff__header">
          <span
            className={`changes-rail__badge changes-rail__badge--${badge}`}
            aria-hidden="true"
          >
            {badge}
          </span>
          <span
            className="changes-file-diff__path"
            title={entry.resource.relativePath}
          >
            {entry.resource.relativePath}
          </span>
          <span className="changes-card__provenance">
            {provenanceLabel(entry)}
          </span>
          {entry.additions !== null || entry.deletions !== null ? (
            <span className="diff-header__counts">
              <span>
                {entry.additions !== null ? `+${entry.additions}` : ""}
              </span>
              <span>
                {entry.deletions !== null ? `−${entry.deletions}` : ""}
              </span>
            </span>
          ) : null}
        </header>
      ) : null}
      {body}
    </div>
  );
}

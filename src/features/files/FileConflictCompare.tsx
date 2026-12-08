import { useEffect, useMemo, useState } from "react";

import { errorMessage } from "../../domain/errors";
import { resourceKey } from "../../domain/resourceIdentity";
import type { FileDiff } from "../../domain/editor";
import type { ResourceRef } from "../../domain/resource";
import { getWorkbenchPorts } from "../../ports/workbenchRuntime";
import { Notice } from "../../ui/Notice";
import { ResourceStateNotice } from "../../ui/ResourceStateNotice";
import { featureLoaders } from "../../shared/state/featureAdapters";
import { WorkbenchDiffHunks as DiffHunks } from "../../shared/state/workbenchSlots";

type DiskReadState =
  | { phase: "loading" }
  | {
      phase: "ready";
      disk: string;
      maxLines: number;
      snapshotFileDiff: (r: ResourceRef, o: string, n: string) => FileDiff;
    }
  | { phase: "error"; message: string };

type CompareState =
  | { phase: "loading" }
  | { phase: "ready"; diff: FileDiff; maxLines: number }
  | { phase: "error"; message: string };

export function FileConflictCompare({
  resource,
  text,
}: {
  resource: ResourceRef;
  text: string;
}) {
  const [diskState, setDiskState] = useState<DiskReadState>({
    phase: "loading",
  });
  useEffect(() => {
    let cancelled = false;
    void Promise.all([
      getWorkbenchPorts().editor.readTextFile(resource),
      featureLoaders.diff(),
    ])
      .then(([file, diffAdapter]) => ({
        phase: "ready" as const,
        disk: file.content.replace(/\r\n?/gu, "\n"),
        maxLines: diffAdapter.MAX_SNAPSHOT_DISPLAY_LINES,
        snapshotFileDiff: diffAdapter.snapshotFileDiff,
      }))
      .catch((error: unknown) => ({
        phase: "error" as const,
        message: errorMessage(error),
      }))
      .then((next) => {
        if (!cancelled) setDiskState(next);
      });
    return () => {
      cancelled = true;
    };
  }, [resource]);

  const state = useMemo<CompareState>(() => {
    if (diskState.phase !== "ready") return diskState;
    try {
      return {
        phase: "ready",
        diff: diskState.snapshotFileDiff(resource, diskState.disk, text),
        maxLines: diskState.maxLines,
      };
    } catch (error: unknown) {
      return { phase: "error", message: errorMessage(error) };
    }
  }, [diskState, resource, text]);

  return (
    <section
      className="diff-surface file-conflict-compare"
      aria-label={`Compare ${resource.relativePath} on disk with your version`}
    >
      <div className="diff-toolbar">
        <span className="diff-toolbar__scope">
          On disk (−) against your unsaved version (+)
        </span>
        <span className="diff-toolbar__hint">Read-only</span>
      </div>
      {state.phase === "loading" ? (
        <ResourceStateNotice state="loading" title="Comparing…" />
      ) : null}
      {state.phase === "error" ? (
        <Notice
          identity={`file-compare:${resourceKey(resource)}`}
          severity="blocking"
          message="Could not compare this file."
          details={state.message}
        />
      ) : null}
      {state.phase === "ready" && state.diff.hunks.length === 0 ? (
        <ResourceStateNotice
          state="idle"
          title="Your version matches the file on disk."
        />
      ) : null}
      {state.phase === "ready" && state.diff.hunks.length > 0 ? (
        <DiffHunks
          diff={state.diff}
          label="Disk and unsaved version"
          maxLines={state.maxLines}
          limitMessage="Only the first changes are shown."
        />
      ) : null}
    </section>
  );
}

export default FileConflictCompare;

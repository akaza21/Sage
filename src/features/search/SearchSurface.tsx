import { useCallback, useMemo } from "react";
import { useWorkbenchStore } from "../../app/store";
import type { WorkspaceSearchState } from "./useWorkspaceSearch";
import { WorkspaceSearchView } from "./WorkspaceSearchView";

let retainedSearchSession: {
  key: string;
  state: WorkspaceSearchState;
} | null = null;

export function resetRetainedSearchSessionForTests() {
  retainedSearchSession = null;
}

export default function SearchSurface() {
  const projectId = useWorkbenchStore((state) => state.project?.id ?? null);
  const transitionEpoch = useWorkbenchStore(
    (state) => state.nativeTransitionEpoch,
  );
  const projectGeneration = useWorkbenchStore(
    (state) => state.projectGeneration,
  );
  const openFileLocation = useWorkbenchStore((state) => state.openFileLocation);
  const sessionKey = `${projectId ?? ""}\0${transitionEpoch}\0${projectGeneration}`;
  const restoredState = useMemo(() => {
    if (!projectId || retainedSearchSession?.key !== sessionKey)
      return undefined;
    const saved = retainedSearchSession.state;
    // Never restore a transient in-flight spinner after remount.
    return saved.phase === "searching"
      ? { ...saved, phase: "idle" as const }
      : saved;
  }, [projectId, sessionKey]);
  const handleSnapshot = useCallback(
    (state: WorkspaceSearchState) => {
      retainedSearchSession = projectId ? { key: sessionKey, state } : null;
    },
    [projectId, sessionKey],
  );

  return (
    <WorkspaceSearchView
      projectId={projectId}
      transitionEpoch={transitionEpoch}
      indexGeneration={projectGeneration}
      restoredState={restoredState}
      onStateSnapshot={handleSnapshot}
      onOpenMatch={(request) =>
        void openFileLocation({
          projectId: request.projectId,
          transitionEpoch: request.transitionEpoch,
          resource: request.resource,
          lineNumber: request.lineNumber,
          columnNumber: request.columnNumber,
          selection: {
            kind: "match",
            query: request.query,
            caseSensitive: request.caseSensitive,
          },
        })
      }
    />
  );
}

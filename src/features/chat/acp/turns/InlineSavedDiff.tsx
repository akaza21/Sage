import { useEffect, useState } from "react";

import { useAcpPageSelect } from "../state/acpPageSelectors";
import { readWorkbenchNavigationSnapshot as readChatWorkbenchSnapshot } from "../../../../app/workbenchReads";
import type { AgentDiffRef } from "../../../../domain/agentDiff";
import { SAVED_EDIT_UNAVAILABLE } from "../../../../domain/agentDiffIdentity";
import { errorMessage } from "../../../../domain/errors";
import type { FileDiff } from "../../../../domain/editor";
import type { ResourceRef } from "../../../../domain/resource";
import { sameResource } from "../../../../domain/resourceIdentity";
import {
  featureLoaders,
  type AgentDiffAdmissionAdapter,
} from "../../../../shared/state/featureAdapters";
import { WorkbenchDiffHunks as DiffHunks } from "../../../../shared/state/workbenchSlots";
import { acpDesktop } from "../../../../services/acpDesktop";
import {
  useOpenProject,
  useProjectGeneration,
  useNativeTransitionEpoch,
  useProjectTransitioning,
} from "../../../../app/workbenchReads";

const MAX_INLINE_LINES = 120;
const SAVED_DIFF_CHANGED =
  "Saved diff changed. Retry to preview the current version.";
type LoadState =
  | { phase: "loading"; revision: string | null }
  | { phase: "error"; message: string }
  | { phase: "ready"; revision: string; value: FileDiff };
type Admission = AgentDiffAdmissionAdapter;

export function InlineSavedDiff({
  resource,
  diffRef,
}: {
  resource: ResourceRef;
  diffRef: AgentDiffRef;
}) {
  const [{ ref, file }] = useState(() => ({ ref: diffRef, file: resource }));
  const [attempt, setAttempt] = useState(0);
  const [admission, setAdmission] = useState<Admission | null>(null);
  const [load, setLoad] = useState<LoadState>({
    phase: "loading",
    revision: null,
  });
  useOpenProject();
  useProjectGeneration();
  useNativeTransitionEpoch();
  useProjectTransitioning();
  // Re-render when the admitted snapshot's revision inputs move; the page
  // itself is read through getState below.
  useAcpPageSelect(ref.chatId, (page) =>
    page
      ? `${page.projectId}\0${page.chatId}\0${page.currentSessionId}\0${page.projectionRevision}`
      : null,
  );
  const current = readChatWorkbenchSnapshot();
  const revision = admission?.snapshotProjectionRevision(current, ref) ?? null;
  const admitted =
    sameResource(file, ref) &&
    revision !== null &&
    admission?.selectedSnapshotIsCurrent(current, ref);

  function retry() {
    setLoad({ phase: "loading", revision });
    setAttempt((value) => value + 1);
  }

  useEffect(() => {
    if (admission) return;
    let cancelled = false;
    void featureLoaders.admission().then(
      (module) => {
        if (cancelled) return;
        setLoad({
          phase: "loading",
          revision: module.snapshotProjectionRevision(
            readChatWorkbenchSnapshot(),
            ref,
          ),
        });
        setAdmission(module);
      },
      (error) => {
        if (!cancelled)
          setLoad({ phase: "error", message: errorMessage(error) });
      },
    );
    return () => {
      cancelled = true;
    };
  }, [attempt, ref, admission]);

  useEffect(() => {
    if (!admission) return;
    const owner = readChatWorkbenchSnapshot();
    const expectedRevision = admission.snapshotProjectionRevision(owner, ref);
    if (
      !sameResource(file, ref) ||
      expectedRevision === null ||
      !admission.selectedSnapshotIsCurrent(owner, ref)
    )
      return;
    const generation = owner.projectGeneration;
    const transitionEpoch = owner.nativeTransitionEpoch;
    let cancelled = false;
    void Promise.all([
      acpDesktop.getFileSnapshot({
        ...ref,
        projectGeneration: String(transitionEpoch) as Parameters<
          typeof acpDesktop.getFileSnapshot
        >[0]["projectGeneration"],
        expectedProjectionRevision: expectedRevision,
      }),
      featureLoaders.diff(),
    ])
      .then(([snapshot, diffAdapter]) => {
        const latest = readChatWorkbenchSnapshot();
        if (cancelled) return;
        if (
          latest.projectGeneration !== generation ||
          latest.nativeTransitionEpoch !== transitionEpoch ||
          !admission.selectedSnapshotIsCurrent(latest, ref)
        )
          return;
        if (
          admission.snapshotProjectionRevision(latest, ref) !== expectedRevision
        ) {
          setLoad({ phase: "error", message: SAVED_DIFF_CHANGED });
          return;
        }
        setLoad({
          phase: "ready",
          revision: expectedRevision,
          value: diffAdapter.snapshotFileDiff(
            file,
            snapshot.oldText,
            snapshot.newText,
          ),
        });
      })
      .catch((error) => {
        if (!cancelled)
          setLoad({ phase: "error", message: errorMessage(error) });
      });
    return () => {
      cancelled = true;
    };
  }, [ref, file, attempt, admission]);

  const retryNotice = (text: string) => (
    <p role="alert">
      {text}{" "}
      <button type="button" onClick={retry}>
        Retry saved diff
      </button>
    </p>
  );
  if (admission && !admitted)
    return <p role="alert">{SAVED_EDIT_UNAVAILABLE}</p>;
  if (!admission && load.phase !== "error")
    return <p role="status">Loading saved diff…</p>;
  if (
    (load.phase === "ready" || load.phase === "loading") &&
    load.revision !== null &&
    load.revision !== revision
  )
    return retryNotice(SAVED_DIFF_CHANGED);
  if (load.phase === "loading") return <p role="status">Loading saved diff…</p>;
  if (load.phase === "error") return retryNotice(load.message);
  return (
    <div className="acp-inline-diff">
      <DiffHunks
        diff={load.value}
        label="Inline saved diff"
        maxLines={MAX_INLINE_LINES}
        limitMessage="Preview limited; open full diff for more."
      />
    </div>
  );
}

export default InlineSavedDiff;

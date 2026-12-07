import {
  agentDiffKey,
  parseAgentDiffRef,
  type AgentDiffRef,
} from "../../domain/agentDiff";
import {
  CHAT_CHANGED_WHILE_LOADING,
  SAVED_EDIT_UNAVAILABLE,
} from "../../domain/agentDiffIdentity";
import { errorMessage } from "../../domain/errors";
import { sameResource } from "../../domain/resourceIdentity";
import type { ResourceRef } from "../../domain/workbench";
import { featureLoaders } from "../../shared/state/featureAdapters";
import { acpDesktop } from "../../services/acpDesktop";
import { snapshotProjectionRevision } from "../snapshotProjection";
import { snapshotTabIsPresent } from "../snapshotTabPresence";
import {
  issueRequestIntent,
  matchesRequestIntent,
} from "../project/projectIntent";
import { boundedResourceStateUpdate } from "../editor/resourceStateHelpers";
import type { WorkbenchState } from "../storeTypes";

/** One immutable read; never retries automatically on streaming projection updates. */
export async function runLoadAgentDiff(
  get: () => WorkbenchState,
  set: (partial: object | ((state: WorkbenchState) => object)) => void,
  resource: ResourceRef,
  value: AgentDiffRef,
): Promise<void> {
  const ref = parseAgentDiffRef(value);
  const initial = get();
  if (
    !ref ||
    !sameResource(resource, ref) ||
    !snapshotTabIsPresent(initial, ref)
  )
    return;
  const admittedRef = ref;
  const tabIds = new Set(
    initial.tabs
      .filter(
        (tab) => tab.diffRef && agentDiffKey(tab.diffRef) === agentDiffKey(ref),
      )
      .map((tab) => tab.id),
  );
  const key = agentDiffKey(ref);
  const revision = snapshotProjectionRevision(initial, ref);
  const generation = initial.projectGeneration;
  const transitionEpoch = initial.nativeTransitionEpoch;
  const existing = initial.diffs[key];
  if (revision === null) {
    set((state) => ({
      diffs: boundedResourceStateUpdate(
        state.diffs,
        key,
        {
          phase: "error",
          message: SAVED_EDIT_UNAVAILABLE,
        },
        32,
      ),
    }));
    return;
  }
  if (existing?.phase === "ready" || existing?.phase === "loading") return;
  const requestKey = `diff:${key}`;
  let token = 0;
  const loading = { phase: "loading" as const };
  set((state) => {
    const request = issueRequestIntent(
      state.requestGenerations,
      requestKey,
      state.requestIntentSequence,
    );
    token = request.token;
    return {
      requestGenerations: request.intents,
      requestIntentSequence: request.sequence,
      diffs: boundedResourceStateUpdate(state.diffs, key, loading, 32),
    };
  });
  function canPublish() {
    const s = get();
    return (
      s.projectGeneration === generation &&
      !s.projectTransitioning &&
      s.project?.id === admittedRef.projectId &&
      snapshotTabIsPresent(s, admittedRef) &&
      s.tabs.some((tab) => tabIds.has(tab.id)) &&
      matchesRequestIntent(s, requestKey, token) &&
      s.diffs[key] === loading
    );
  }
  try {
    const snapshot = await acpDesktop.getFileSnapshot({
      ...ref,
      projectGeneration: String(transitionEpoch) as Parameters<
        typeof acpDesktop.getFileSnapshot
      >[0]["projectGeneration"],
      expectedProjectionRevision: revision,
    });
    if (!canPublish()) return;
    if (snapshotProjectionRevision(get(), ref) !== revision)
      throw new Error(CHAT_CHANGED_WHILE_LOADING);
    // Bridge validates digest/bytes; retain only the bounded presentation, not raw sides.
    const { snapshotFileDiff } = await featureLoaders.diff();
    if (!canPublish()) return;
    const diff = snapshotFileDiff(resource, snapshot.oldText, snapshot.newText);
    set((state) => ({
      diffs: boundedResourceStateUpdate(
        state.diffs,
        key,
        { phase: "ready", value: diff },
        32,
      ),
    }));
  } catch (error) {
    if (!canPublish()) return;
    set((state) => ({
      diffs: boundedResourceStateUpdate(
        state.diffs,
        key,
        { phase: "error", message: errorMessage(error) },
        32,
      ),
    }));
  }
}

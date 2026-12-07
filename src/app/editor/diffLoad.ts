import { diffCacheKey, isNestedRepository } from "../../domain/diffIdentity";
import { errorMessage } from "../../domain/errors";
import { sameResource } from "../../domain/resourceIdentity";
import type { FileDiff } from "../../domain/editor";
import type { RepositoryRef } from "../../domain/repository";
import type { ResourceRef } from "../../domain/resource";
import { getWorkbenchPorts } from "../../ports/workbenchRuntime";
import {
  hasTabResourceIntent,
  issueRequestIntent,
  matchesActiveTabIntent,
  matchesRequestIntent,
} from "../project/projectIntent";
import { boundedResourceStateUpdate } from "./resourceStateHelpers";
import type { WorkbenchState } from "../storeTypes";
import type { AgentDiffRef } from "../../domain/agentDiff";
import { isSnapshotDiffTab } from "../../domain/agentDiffIdentity";

const MAX_CACHED_DIFFS = 32;

async function fetchWorkbenchFileDiff(
  resource: ResourceRef,
  repository: RepositoryRef | undefined,
  projectId: string,
  projectGeneration: number,
  expectedTransitionEpoch: number,
): Promise<FileDiff> {
  if (isNestedRepository(repository)) {
    const result =
      await getWorkbenchPorts().repository.getNestedRepositoryFileDiff({
        projectId,
        projectGeneration,
        expectedTransitionEpoch,
        ref: repository,
        resource,
      });
    return result.diff;
  }
  return getWorkbenchPorts().repository.getFileDiff(resource);
}

export async function runLoadDiff(
  get: () => WorkbenchState,
  set: (partial: object | ((state: WorkbenchState) => object)) => void,
  resource: ResourceRef,
  repository?: RepositoryRef,
  diffRef?: AgentDiffRef,
): Promise<void> {
  if (diffRef) {
    if (repository) return;
    const { runLoadAgentDiff } = await import("../chat/agentDiffLoad");
    return runLoadAgentDiff(get, set, resource, diffRef);
  }
  const generation = get().projectGeneration;
  const projectId = get().project?.id;
  const active = get().tabs.find((tab) => tab.id === get().activeTabId);
  if (
    active &&
    isSnapshotDiffTab(active) &&
    sameResource(active.resource, resource)
  )
    return;
  const resolvedRepository =
    repository ??
    (active?.kind === "diff" && sameResource(active.resource, resource)
      ? active.repository
      : undefined);
  if (
    !projectId ||
    !hasTabResourceIntent(get(), generation, projectId, "diff", resource)
  ) {
    return;
  }
  const key = diffCacheKey(resolvedRepository, resource);
  const requestKey = `diff:${key}`;
  const existing = get().diffs[key];
  if (existing?.phase === "loading" || existing?.phase === "ready") {
    return;
  }
  let requestGeneration = 0;
  set((state) => {
    const request = issueRequestIntent(
      state.requestGenerations,
      requestKey,
      state.requestIntentSequence,
    );
    requestGeneration = request.token;
    return {
      requestGenerations: request.intents,
      requestIntentSequence: request.sequence,
      diffs: boundedResourceStateUpdate(
        state.diffs,
        key,
        { phase: "loading" },
        MAX_CACHED_DIFFS,
      ),
    };
  });
  const commitDiff = (entry: WorkbenchState["diffs"][string]) => {
    if (
      !matchesActiveTabIntent(get(), generation, projectId, "diff", resource) ||
      !matchesRequestIntent(get(), requestKey, requestGeneration)
    ) {
      return;
    }
    set((state) => ({
      diffs: boundedResourceStateUpdate(
        state.diffs,
        key,
        entry,
        MAX_CACHED_DIFFS,
      ),
    }));
  };
  try {
    const value = await fetchWorkbenchFileDiff(
      resource,
      resolvedRepository,
      projectId,
      generation,
      get().nativeTransitionEpoch,
    );
    commitDiff({ phase: "ready", value });
  } catch (error) {
    commitDiff({ phase: "error", message: errorMessage(error) });
  }
}

import type { StoreApi } from "zustand";

import { errorMessage } from "../../domain/errors";
import type {
  BootstrapSnapshot,
  ProjectTransitionResult,
} from "../../domain/workbench";
import {
  nextProjectGeneration,
  validateTransitionIntent,
} from "../project/projectIntent";
import type { WorkbenchState } from "../storeTypes";

export type ProjectionOutcome = "committed" | "unchanged" | "diverged";

export async function flushBeforeChatMutation(
  set: StoreApi<WorkbenchState>["setState"],
  get: StoreApi<WorkbenchState>["getState"],
  label: string,
): Promise<boolean> {
  set({ projectTransitioning: true, error: null });
  try {
    await get().flushActiveEditor();
    return true;
  } catch (error) {
    set({
      projectTransitioning: false,
      error: `${label} blocked by editor snapshot failure: ${errorMessage(error)}`,
    });
    return false;
  }
}

export async function commitIdentityChatResult(input: {
  set: StoreApi<WorkbenchState>["setState"];
  get: StoreApi<WorkbenchState>["getState"];
  applyProjection: (
    snapshot: BootstrapSnapshot,
    generation: number,
  ) => Promise<void>;
  loadAuthoritativeProjection: (
    generation: number,
    classify: (snapshot: BootstrapSnapshot) => ProjectionOutcome | null,
  ) => Promise<ProjectionOutcome>;
  invoke: () => Promise<ProjectTransitionResult>;
  failedMessage: string;
  failureMessage?: string;
}): Promise<boolean> {
  const expectedTransitionEpoch = input.get().nativeTransitionEpoch;
  try {
    const result = await input.invoke();
    validateTransitionIntent(result, expectedTransitionEpoch);
    if (!result.committed) {
      input.set({
        projectTransitioning: false,
        error:
          input.failureMessage ?? result.recoveryError ?? input.failedMessage,
      });
      return false;
    }
    const generation = nextProjectGeneration(input.get().projectGeneration);
    input.set({ projectGeneration: generation, repositoryRefreshing: false });
    if (result.snapshot) {
      await input.applyProjection(result.snapshot, generation);
    } else {
      await input.loadAuthoritativeProjection(generation, () => "committed");
    }
    return true;
  } catch (error) {
    input.set({
      projectTransitioning: false,
      error: input.failureMessage ?? errorMessage(error),
    });
    return false;
  }
}

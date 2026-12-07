import { useWorkbenchStore } from "../../../app/store";
import type { HarnessDefinition, ModelOption } from "../../../domain/workbench";
import type { HarnessDiscoveryPhase } from "./types";
import type { ScopedWorkbenchStore } from "../../../app/storeTypes";

// <keys>
export type HarnessWorkbenchKey =
  | "agentCenter"
  | "chatUiById"
  | "harnessAccount"
  | "harnessAccountReadStartedAt"
  | "harnessDiscoveryPhase"
  | "harnessRequestGeneration"
  | "harnesses"
  | "models"
  | "nativeTransitionEpoch"
  | "newChatDraft"
  | "pendingHarnessSignIn"
  | "project"
  | "projectTransitioning"
  | "retryHarnessDiscovery"
  | "selectDraftHarness"
  | "selectHarness"
  | "selectedHarnessId"
  | "selectedModelId"
  | "signInHarnessWith";
// </keys>

export const useHarnessWorkbench: ScopedWorkbenchStore<HarnessWorkbenchKey> =
  useWorkbenchStore;

/** Every discovered harness, in discovery order. */
export function useHarnesses(): HarnessDefinition[] {
  return useHarnessWorkbench((state) => state.harnesses);
}

/** The harness new chats start with; models derive from it. */
export function useSelectedHarnessId(): string | null {
  return useHarnessWorkbench((state) => state.selectedHarnessId);
}

/** Where harness discovery stands (idle, running, ready or failed). */
export function useHarnessDiscoveryPhase(): HarnessDiscoveryPhase {
  return useHarnessWorkbench((state) => state.harnessDiscoveryPhase);
}

/** The models the selected harness offers. */
export function useHarnessModels(): ModelOption[] {
  return useHarnessWorkbench((state) => state.models);
}

/** The model new chats start with, or null for the harness default. */
export function useSelectedModelId(): string | null {
  return useHarnessWorkbench((state) => state.selectedModelId);
}

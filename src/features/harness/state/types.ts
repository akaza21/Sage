import type {
  CodexAccount,
  CodexAuthResponse,
  CodexAuthScope,
} from "../../../domain/acp";
import type { HarnessDefinition, ModelOption } from "../../../domain/workbench";

export type HarnessDiscoveryPhase =
  "idle" | "checking" | "signInRequired" | "waiting" | "ready" | "error";

export interface HarnessSlice {
  harnesses: HarnessDefinition[];
  selectedHarnessId: string | null;
  models: ModelOption[];
  selectedModelId: string | null;
  harnessRequestGeneration: number;
  harnessDiscoveryPhase: HarnessDiscoveryPhase;
  harnessDiscoveryError: string | null;
  /** Why discovery failed, when the harness reported it as unavailable. */
  harnessDiscoveryFailureReason: string | null;
  harnessAccount: CodexAccount | null;
  // Native epoch ms is comparable with persisted turn terminal times.
  harnessAccountReadStartedAt: number | null;
  pendingHarnessSignIn: CodexAuthScope | null;
  selectHarness: (
    harnessId: string,
    refresh?: boolean,
    preferredModel?: string | null,
  ) => Promise<void>;
  applyHarnessDiscovery: (harnesses: HarnessDefinition[]) => Promise<void>;
  loadHarnessModelsForProjection: (
    harnessId: string,
    selectedModelId: string | null,
    projectGeneration: number,
    projectId: string,
  ) => Promise<void>;
  retryHarnessDiscovery: () => Promise<void>;
  cancelHarnessSignIn: () => Promise<void>;
  logoutHarness: () => Promise<void>;
  signInHarnessWith: (
    call: (scope: CodexAuthScope) => Promise<CodexAuthResponse>,
    pending?: "checking" | "waiting",
  ) => Promise<void>;
  selectModel: (modelId: string) => void;
}

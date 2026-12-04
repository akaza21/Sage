import type { ComponentProps } from "react";
import type { HarnessDiscoveryPhase } from "../../app/harnessSlice";
import type { ChatUsage } from "./acp/chatUsage";
import type { ComposerContext } from "./ComposerContext";
import type { ComposerAccessTarget } from "./chatComposerRegionProps";
import type {
  AcpConfigValue,
  AcpSessionConfig,
} from "../../domain/acpSessionConfig";
import type { ComposerMenuActions } from "./ComposerAddActions";
import type { SessionAccessMode } from "../../domain/sessionAccessMode";
export interface ControlledDraftPickers {
  access: SessionAccessMode | null;
  effort: string | null;
  onAccessChange: (value: SessionAccessMode) => void;
  onEffortChange: (value: string) => void;
}
export interface ChatHarnessControlsProps {
  discoveryPhase?: HarnessDiscoveryPhase;
  modelsPending?: boolean;
  draftPickers?: ControlledDraftPickers;
  contextUsage?: ChatUsage | null;
  usageRequest?: ComponentProps<typeof ComposerContext>["usageRequest"];
  accessTarget?: ComposerAccessTarget;
  addActions?: ComposerMenuActions;
  optionsTriggerId?: string;
  availableBinding: boolean;
  canPrompt: boolean;
  modelLabelScope: string;
  /** The Chat whose parent-inherited model and effort may label the composer. */
  inheritScope?: string;
  sessionHarnessId?: string | null;
  sessionModelId?: string | null;
  selectedHarnessId: string | null;
  selectedModelId: string | null;
  projectName: string | null;
  projectReadOnly?: boolean;
  turnBusy: boolean;
  /** The harness takes a model or effort pick while a turn runs. */
  modelChangeDuringTurn?: boolean;
  sessionConfig: AcpSessionConfig | null;
  modePending: boolean;
  modeError?: string | null;
  focused: boolean;
  onSetSessionMode: (modeId: string) => Promise<unknown>;
  onSetSessionConfigOption: (
    configId: string,
    value: AcpConfigValue,
  ) => Promise<unknown>;
  onSelectHarness: (
    harnessId: string,
    modelId?: string | null,
  ) => Promise<void>;
  onSelectModel: (modelId: string) => void;
  onModeRemoved: () => void;
}

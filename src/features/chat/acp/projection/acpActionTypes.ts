import type {
  AcpChatPage,
  CuratedBindingId,
  ProjectGeneration,
  SageTurnId,
} from "../../../../domain/acp";
import type { AcpProjectionScope } from "../../../../app/acp/acpProjectionStore";
import type {
  AcpDesktopError,
  acpDesktop,
} from "../../../../services/acpDesktop";

export interface AcpActionContext {
  scope: AcpProjectionScope;
  ownershipEpoch: number;
  commandProjectGeneration: ProjectGeneration;
  page: AcpChatPage;
}

export type AcpActionOrigin = "chat" | "mode";

export interface AcpActionState {
  bindingId?: CuratedBindingId;
  scope: AcpProjectionScope | null;
  ownershipEpoch: number | null;
  transitionEpoch: number | null;
  origin: AcpActionOrigin;
  configOwner: { sessionId: string; runtimeEpoch: string } | null;
  busy: boolean;
  pendingPrompt?: string | null;
  cancellingTurnId: SageTurnId | null;
  error: AcpDesktopError | null;
}

export interface AcpActionCommands {
  startSession: typeof acpDesktop.startSession;
  activateSession: typeof acpDesktop.activateSession;
  sendTurn: typeof acpDesktop.sendTurn;
  cancelTurn: typeof acpDesktop.cancelTurn;
  steerTurn?: typeof acpDesktop.steerTurn;
  closeSession: typeof acpDesktop.closeSession;
  endSession: typeof acpDesktop.endSession;
  setSessionMode?: typeof acpDesktop.setSessionMode;
  setSessionConfigOption?: typeof acpDesktop.setSessionConfigOption;
  queueSessionConfigChoice?: typeof acpDesktop.queueSessionConfigChoice;
  runSessionAction?: typeof acpDesktop.runSessionAction;
}

export type AcpActionOutcome =
  "applied" | "ignoredStale" | "rejected" | "outcomeUnknown";

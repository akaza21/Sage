import type {
  AcpChatPage,
  AcpMutationResult,
  AcpProjectionChangedEvent,
  AcpProjectionDeltaEvent,
  ActivateAcpSessionRequest,
  AgentEditDisposition,
  CancelAcpTurnRequest,
  CloseAcpSessionRequest,
  EndAcpSessionRequest,
  GetAcpChatPageRequest,
  AnswerUserInputRequest,
  RunAcpSessionActionRequest,
  ResolvePermissionDecisionRequest,
  SendAcpTurnRequest,
  StartAcpSessionRequest,
  SteerAcpTurnRequest,
} from "../domain/acp";
import type { AcpGoalState } from "../domain/acp/acpGoal";
import type {
  AgentDiffSnapshot,
  GetAgentDiffRequest,
} from "../domain/agentDiff";
import type { PreviewProjectionChangedEvent } from "../domain/previewProjection";
import type { ResourceRef } from "../domain/resource";
import { isTauriRuntime, listenNative } from "../ports/desktopRuntime";
import { invokeNative } from "../ports/nativeInvoke";
import { resolvePermissionDecision } from "./acpDesktopPermission";
import { subscribePreviewProjectionChanges } from "./acpDesktopPreview";
import {
  getChatStatus,
  getChatStatuses,
  safeProjectionChanged,
  safeProjectionDelta,
} from "./acpDesktopProjection";
import { isRecord, safeIdentifier } from "./acpDesktopGuards";
import { safeAcpMutationResponse } from "./acpDesktopResponses";

import { AcpDesktopError, invokeAcp } from "./acpDesktopCommand";
import { sessionConfigDesktop } from "./acpSessionConfigDesktop";
export { AcpDesktopError, safeFailure } from "./acpDesktopCommand";

export const ACP_PROJECTION_CHANGED_EVENT = "acp-projection-changed-v1";
export const ACP_PROJECTION_DELTA_EVENT = "acp-projection-delta-v1";

export async function invokeAcpMutation<Request extends object>(
  command: string,
  request: Request,
  decodeGoal?: (value: unknown) => AcpGoalState | null,
): Promise<AcpMutationResult> {
  const response = await invokeAcp<unknown, Request>(command, request);
  const safe = safeAcpMutationResponse(response, decodeGoal);
  if (!safe) {
    throw new AcpDesktopError({
      kind: "internal",
      message: "ACP mutation returned an invalid bounded projection.",
    });
  }
  return safe;
}

const acpMut =
  <Request extends object>(command: string) =>
  (request: Request): Promise<AcpMutationResult> =>
    invokeAcpMutation(command, request);

const subscribeAcp =
  <Event>(eventName: string, decode: (value: unknown) => Event | null) =>
  async (onEvent: (event: Event) => void): Promise<() => void> =>
    isTauriRuntime()
      ? listenNative<unknown>(eventName, (event) => {
          const normalized = decode(event.payload);
          if (normalized) onEvent(normalized);
        })
      : () => undefined;

export const acpDesktop = {
  getChatStatus,
  getChatStatuses,
  ...sessionConfigDesktop(invokeAcpMutation, isTauriRuntime),
  runSessionAction: acpMut<RunAcpSessionActionRequest>("run_session_action"),
  async resolveChatFileReference(
    projectId: string,
    destination: string,
  ): Promise<{ resource: ResourceRef; lineNumber: number | null } | null> {
    const value = await invokeAcp<
      unknown,
      { projectId: string; destination: string }
    >("resolve_chat_file_reference", { projectId, destination });
    if (!isRecord(value) || !isRecord(value.resource)) return null;
    const rootId = safeIdentifier(value.resource.rootId);
    const relativePath = value.resource.relativePath;
    const lineNumber = value.lineNumber;
    if (
      !rootId ||
      typeof relativePath !== "string" ||
      !relativePath ||
      relativePath.length > 16_384 ||
      !(
        lineNumber === null ||
        (typeof lineNumber === "number" &&
          Number.isSafeInteger(lineNumber) &&
          lineNumber > 0)
      )
    )
      return null;
    return { resource: { rootId, relativePath }, lineNumber };
  },
  async getFileSnapshot(
    request: GetAgentDiffRequest,
  ): Promise<AgentDiffSnapshot> {
    return (await import("./acpFileSnapshot")).fetchAgentDiffSnapshot(
      request,
      (bounded) => invokeAcp("get_acp_file_snapshot", bounded),
      (kind, message) => new AcpDesktopError({ kind, message }),
    );
  },
  startClaudeAuthLogin: (): Promise<void> =>
    invokeNative("start_claude_auth_login"),
  async getClaudeAuthStatus(): Promise<{
    loggedIn: boolean;
    accountReadStartedAt: number;
  }> {
    const value: unknown = await invokeNative("get_claude_auth_status");
    if (
      !isRecord(value) ||
      typeof value.loggedIn !== "boolean" ||
      !Number.isSafeInteger(value.accountReadStartedAt)
    )
      throw new Error("Claude Code sign-in status was invalid.");
    return {
      loggedIn: value.loggedIn,
      accountReadStartedAt: value.accountReadStartedAt as number,
    };
  },
  async getChatPage(
    request: GetAcpChatPageRequest,
    decodeGoal?: (value: unknown) => AcpGoalState | null,
  ): Promise<AcpChatPage> {
    const page = await invokeAcp("get_acp_chat_page", request);
    const safe = safeAcpMutationResponse({ projection: page }, decodeGoal);
    if (!safe)
      throw new AcpDesktopError({
        kind: "internal",
        message: "ACP page returned an invalid bounded projection.",
      });
    return safe.projection;
  },
  startSession: acpMut<StartAcpSessionRequest>("start_acp_session"),
  activateSession: acpMut<ActivateAcpSessionRequest>("activate_acp_session"),
  sendTurn: acpMut<SendAcpTurnRequest>("send_acp_turn"),
  cancelTurn: acpMut<CancelAcpTurnRequest>("cancel_acp_turn"),
  steerTurn: acpMut<SteerAcpTurnRequest>("steer_acp_turn"),
  closeSession: acpMut<CloseAcpSessionRequest>("close_acp_session"),
  endSession: acpMut<EndAcpSessionRequest>("end_acp_session"),
  resolvePermissionDecision: (request: ResolvePermissionDecisionRequest) =>
    resolvePermissionDecision(
      request,
      invokeAcp,
      () =>
        new AcpDesktopError({
          kind: "internal",
          message: "Permission decision returned an invalid bounded response.",
        }),
    ),
  async answerUserInput(request: AnswerUserInputRequest) {
    return (await import("./acpDesktopUserInputAnswer")).answerUserInput(
      request,
      invokeAcp,
    );
  },
  recordAgentEditDisposition: acpMut<AgentEditDisposition>(
    "record_agent_edit_disposition",
  ),
  subscribeProjectionChanges: subscribeAcp<AcpProjectionChangedEvent>(
    ACP_PROJECTION_CHANGED_EVENT,
    safeProjectionChanged,
  ),
  subscribeProjectionDeltas: subscribeAcp<AcpProjectionDeltaEvent>(
    ACP_PROJECTION_DELTA_EVENT,
    safeProjectionDelta,
  ),
  subscribePreviewProjectionChanges,
};

export function getTurnWorkspaceChanges(request: {
  projectId: string;
  projectGeneration: string;
  chatId: string;
  turnId: string;
}): Promise<unknown> {
  return invokeNative("get_acp_turn_workspace_changes", { request });
}

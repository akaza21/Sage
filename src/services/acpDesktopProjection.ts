import { invokeNative } from "../ports/nativeInvoke";
import {
  TURN_STATES,
  type AcpChatStatus,
  type GetAcpChatPageRequest,
  type TurnState,
  type AcpProjectionChangedEvent,
  type AcpProjectionDeltaEvent,
} from "../domain/acp";
import {
  isOneOf,
  isRecord,
  safeCounter,
  safeIdentifier,
  safeList,
  safeText,
  safeTimestamp,
} from "./acpDesktopGuards";
import { safeItem } from "./acpDesktopResponseItems";

const MAX_DELTA_ITEMS = 8;

export function safeProjectionChanged(
  value: unknown,
): AcpProjectionChangedEvent | null {
  if (!isRecord(value)) return null;
  const projectId = safeIdentifier(value.projectId);
  const chatId = safeIdentifier(value.chatId);
  const sessionId = safeIdentifier(value.sessionId);
  const projectionRevision =
    typeof value.projectionRevision === "string"
      ? value.projectionRevision
      : null;
  if (
    !projectId ||
    !chatId ||
    !sessionId ||
    !projectionRevision ||
    !/^[1-9][0-9]{0,19}$/.test(projectionRevision)
  ) {
    return null;
  }
  return {
    projectId,
    chatId,
    sessionId,
    projectionRevision,
  } as AcpProjectionChangedEvent;
}

export function safeProjectionDelta(
  value: unknown,
): AcpProjectionDeltaEvent | null {
  if (!isRecord(value)) return null;
  const projectId = safeIdentifier(value.projectId);
  const chatId = safeIdentifier(value.chatId);
  const sessionId = safeIdentifier(value.sessionId);
  const turnId = safeIdentifier(value.turnId);
  const projectionRevision = safeCounter(value.projectionRevision, false);
  const turnRevision =
    value.turnRevision === undefined
      ? undefined
      : safeCounter(value.turnRevision, true);
  const items = safeList(value.items, MAX_DELTA_ITEMS, safeItem);
  if (
    !projectId ||
    !chatId ||
    !sessionId ||
    !turnId ||
    !projectionRevision ||
    turnRevision === null ||
    !items ||
    items.length === 0 ||
    items.some(
      (item) =>
        item.projectId !== projectId ||
        item.chatId !== chatId ||
        item.sessionId !== sessionId ||
        item.turnId !== turnId,
    )
  ) {
    return null;
  }
  return {
    projectId: projectId as AcpProjectionDeltaEvent["projectId"],
    chatId: chatId as AcpProjectionDeltaEvent["chatId"],
    sessionId: sessionId as AcpProjectionDeltaEvent["sessionId"],
    projectionRevision:
      projectionRevision as AcpProjectionDeltaEvent["projectionRevision"],
    turnId: turnId as AcpProjectionDeltaEvent["turnId"],
    ...(turnRevision
      ? {
          turnRevision: turnRevision as NonNullable<
            AcpProjectionDeltaEvent["turnRevision"]
          >,
        }
      : {}),
    items,
  };
}

export function safeChatStatus(value: unknown): AcpChatStatus | null {
  if (!isRecord(value)) return null;
  const projectId = safeIdentifier(value.projectId);
  const chatId = safeIdentifier(value.chatId);
  const title = safeText(value.title, 8192);
  if (!projectId || !chatId || title === null) return null;
  let latestTurn: AcpChatStatus["latestTurn"] = null;
  if (value.latestTurn !== null) {
    const turn = value.latestTurn;
    if (!isRecord(turn) || !isOneOf<TurnState>(turn.state, TURN_STATES))
      return null;
    const updatedAt = safeTimestamp(turn.updatedAt);
    const createdAt = safeTimestamp(turn.createdAt);
    const terminalAt =
      turn.terminalAt === null ? null : safeTimestamp(turn.terminalAt);
    if (
      updatedAt === null ||
      createdAt === null ||
      (terminalAt === null && turn.terminalAt !== null)
    )
      return null;
    latestTurn = {
      state: turn.state,
      updatedAt,
      createdAt,
      terminalAt,
      signIn: turn.signIn === true || undefined,
      background: turn.background === true || undefined,
    };
  }
  return {
    projectId: projectId as AcpChatStatus["projectId"],
    chatId: chatId as AcpChatStatus["chatId"],
    title,
    latestTurn,
  };
}

const MAX_CHAT_STATUS_BATCH = 64;

export async function getChatStatus(
  request: Omit<GetAcpChatPageRequest, "cursor">,
): Promise<AcpChatStatus> {
  const status = safeChatStatus(
    await invokeNative("get_acp_chat_status", { request }),
  );
  if (
    !status ||
    status.projectId !== request.projectId ||
    status.chatId !== request.chatId
  )
    throw new Error("Invalid bounded ACP chat status");
  return status;
}

export async function getChatStatuses(request: {
  projectId: GetAcpChatPageRequest["projectId"];
  projectGeneration: GetAcpChatPageRequest["projectGeneration"];
  chatIds: readonly GetAcpChatPageRequest["chatId"][];
}): Promise<AcpChatStatus[]> {
  const chatIds = request.chatIds.slice(0, MAX_CHAT_STATUS_BATCH);
  if (chatIds.length === 0) return [];
  const raw = await invokeNative<unknown>("get_acp_chat_statuses", {
    request: {
      projectId: request.projectId,
      projectGeneration: request.projectGeneration,
      chatIds,
    },
  });
  if (!Array.isArray(raw)) throw new Error("Invalid bounded ACP chat statuses");
  const requested = new Set<string>(chatIds);
  const statuses: AcpChatStatus[] = [];
  for (const item of raw.slice(0, MAX_CHAT_STATUS_BATCH)) {
    const status = safeChatStatus(item);
    if (
      status &&
      status.projectId === request.projectId &&
      requested.has(status.chatId)
    ) {
      statuses.push(status);
    }
  }
  return statuses;
}

import { invokeNative } from "../ports/nativeInvoke";
import {
  TURN_STATES,
  type AcpChatStatus,
  type AcpProjectionItemAppend,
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
  safeIds,
  safeList,
  safeOrdinal,
  safeText,
  safeTimestamp,
  safeTurnTimes,
} from "./acpDesktopGuards";
import { safeItemOrDegrade } from "./acpDesktopResponseItems";

const MAX_DELTA_ITEMS = 8;

function safeItemAppend(value: unknown): AcpProjectionItemAppend | null {
  if (!isRecord(value)) return null;
  const itemId = safeIdentifier(value.itemId);
  const revision = safeCounter(value.revision, true);
  const offset = safeOrdinal(value.offset);
  const appendText = safeText(value.appendText, 262_144);
  const updatedAt = safeTimestamp(value.updatedAt);
  if (
    !itemId ||
    !revision ||
    !isOneOf(value.field, ["text", "summary"] as const) ||
    offset === null ||
    !appendText ||
    updatedAt === null
  ) {
    return null;
  }
  return {
    itemId: itemId as AcpProjectionItemAppend["itemId"],
    revision: revision as AcpProjectionItemAppend["revision"],
    field: value.field,
    offset,
    appendText,
    updatedAt,
  };
}

export function safeProjectionChanged(
  value: unknown,
): AcpProjectionChangedEvent | null {
  if (!isRecord(value)) return null;
  const ids = safeIds(value, ["projectId", "chatId", "sessionId"] as const);
  const projectionRevision = safeCounter(value.projectionRevision, false);
  return ids && projectionRevision
    ? ({ ...ids, projectionRevision } as AcpProjectionChangedEvent)
    : null;
}

export function safeProjectionDelta(
  value: unknown,
): AcpProjectionDeltaEvent | null {
  const base = safeProjectionChanged(value);
  if (!base || !isRecord(value)) return null;
  const turnId = safeIdentifier(value.turnId);
  const turnRevision =
    value.turnRevision === undefined
      ? undefined
      : safeCounter(value.turnRevision, true);
  const items = safeList(value.items, MAX_DELTA_ITEMS, safeItemOrDegrade);
  const itemAppends =
    value.itemAppends === undefined
      ? []
      : safeList(value.itemAppends, MAX_DELTA_ITEMS, safeItemAppend);
  if (
    !turnId ||
    turnRevision === null ||
    !items ||
    !itemAppends ||
    (items.length === 0 && itemAppends.length === 0) ||
    items.some(
      (item) =>
        item.projectId !== base.projectId ||
        item.chatId !== base.chatId ||
        item.sessionId !== base.sessionId ||
        item.turnId !== turnId,
    )
  ) {
    return null;
  }
  return {
    ...base,
    turnId: turnId as AcpProjectionDeltaEvent["turnId"],
    ...(turnRevision
      ? {
          turnRevision: turnRevision as NonNullable<
            AcpProjectionDeltaEvent["turnRevision"]
          >,
        }
      : {}),
    items,
    ...(itemAppends.length > 0 ? { itemAppends } : {}),
  };
}

const RAIL_STATUSES = [
  "idle",
  "working",
  "waiting",
  "recovering",
  "complete",
  "failed",
] as const;
const RAIL_ATTENTIONS = ["approval", "input", "signIn"] as const;

export function safeChatStatus(value: unknown): AcpChatStatus | null {
  if (!isRecord(value)) return null;
  const ids = safeIds(value, ["projectId", "chatId"] as const);
  const title = safeText(value.title, 8192);
  if (!ids || title === null) return null;
  let latestTurn: AcpChatStatus["latestTurn"] = null;
  if (value.latestTurn !== null) {
    const turn = value.latestTurn;
    if (!isRecord(turn) || !isOneOf<TurnState>(turn.state, TURN_STATES))
      return null;
    const times = safeTurnTimes(turn);
    if (!times) return null;
    latestTurn = {
      state: turn.state,
      ...times,
      signIn: turn.signIn === true || undefined,
      background: turn.background === true || undefined,
    };
  }
  const rawRail = value.rail;
  if (
    !isRecord(rawRail) ||
    !isOneOf(rawRail.status, RAIL_STATUSES) ||
    typeof rawRail.live !== "boolean"
  )
    return null;
  const label = safeText(rawRail.label, 64);
  if (label === null) return null;
  const attention =
    rawRail.attention === undefined
      ? undefined
      : isOneOf(rawRail.attention, RAIL_ATTENTIONS)
        ? rawRail.attention
        : null;
  if (attention === null) return null;
  return {
    ...ids,
    title,
    latestTurn,
    rail: {
      status: rawRail.status,
      ...(attention ? { attention } : {}),
      label,
      live: rawRail.live,
    },
  } as AcpChatStatus;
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

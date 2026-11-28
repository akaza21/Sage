import {
  isOneOf,
  isRecord,
  safeCounter,
  safeIdentifier,
  safeOrdinal,
  safeNullableCounter,
  safeNullableIdentifier,
  safeText,
} from "./acpDesktopGuards";
import type {
  AcpChatPage,
  AcpMutationResult,
  AgentSessionProjection,
} from "../domain/acp";
import { decodeGoalCapabilities, type AcpGoalState } from "../domain/acpGoal";
import { safeTurn } from "./acpDesktopResponseTurns";
import { safeSessionNotices } from "./acpSessionNotices";

// ACP page limits; plain constants so the build inlines them.
const MAX_PAGE_SESSIONS = 32;
const MAX_PAGE_TURNS = 20;
const MAX_PAGE_ITEMS = 256;
const MAX_PAGE_ACTIVITIES = 128;

const REQUIRED_CAPABILITIES = [
  "newSession",
  "resumeSession",
  "loadSession",
  "closeSession",
  "prompt",
  "cancel",
  "activeTurnSteer",
  "childConversationProjection",
  "childTranscriptRead",
  "collaborationEventProjection",
] as const;
const OPTIONAL_CAPABILITIES = [
  "promptResources",
  "promptImages",
  "nativeSessionCompact",
  "nativeSessionImport",
  "nativeReview",
  "nativeBackgroundTerminals",
  "backgroundTaskOutputRead",
  "permissionRejectReason",
  "modelChangeDuringTurn",
] as const;

function safeCapabilities(
  value: unknown,
): AgentSessionProjection["capabilities"] | null {
  if (!isRecord(value)) return null;
  const protocolVersion = safeText(value.protocolVersion, 64);
  const extensionSchemaId = safeNullableIdentifier(
    value.multiRootExtensionSchemaId,
  );
  const modelCount = safeOrdinal(value.modelCount);
  const configCount = safeOrdinal(value.configCount);
  if (
    value.schemaVersion !== 1 ||
    !protocolVersion ||
    extensionSchemaId === undefined ||
    modelCount === null ||
    modelCount > 128 ||
    configCount === null ||
    configCount > 128
  )
    return null;
  const capabilities = {
    schemaVersion: 1,
    protocolVersion,
    rewind: safeRewind(value.rewind),
    goal: decodeGoalCapabilities(value.goal),
    multiRootExtensionSchemaId: extensionSchemaId,
    modelCount,
    configCount,
  } as AgentSessionProjection["capabilities"];
  for (const flag of REQUIRED_CAPABILITIES) {
    if (typeof value[flag] !== "boolean") return null;
    capabilities[flag] = value[flag] as boolean;
  }
  for (const flag of OPTIONAL_CAPABILITIES)
    if (value[flag] === true) capabilities[flag] = true;
  return capabilities;
}

function safeRewind(
  value: unknown,
): AgentSessionProjection["capabilities"]["rewind"] {
  if (!isRecord(value) || !isRecord(value.effects)) return undefined;
  const {
    effects: { conversation, files },
    targets,
    forkAt,
    onResume,
    forkLatest = false,
  } = value;
  if (
    [conversation, files, forkAt, onResume, forkLatest].some(
      (flag) => typeof flag !== "boolean",
    ) ||
    !isOneOf(targets, ["latestTurn", "anyTurn", "anyUserMessage"])
  )
    return undefined;
  return {
    effects: { conversation, files },
    targets,
    forkAt,
    onResume,
    forkLatest,
  } as AgentSessionProjection["capabilities"]["rewind"];
}

import { decodeSessionConfig } from "../domain/acpSessionConfig";
import {
  decodeRestoredSessionConfig,
  decodeSavedChoiceNotice,
} from "../domain/acpRestoredSessionConfig";

function safeSession(value: unknown): AgentSessionProjection | null {
  if (!isRecord(value)) return null;
  const id = safeIdentifier(value.id);
  const bindingId = safeIdentifier(value.bindingId);
  const modelId = safeNullableIdentifier(value.modelId);
  const runtimeEpoch = safeNullableCounter(value.runtimeEpoch, false);
  const nextRuntimeEpoch = safeNullableCounter(value.nextRuntimeEpoch, false);
  const ordinal = safeOrdinal(value.ordinal);
  const revision = safeCounter(value.revision, true);
  const projectionRevision = safeCounter(value.projectionRevision, false);
  const capabilities = safeCapabilities(value.capabilities);
  if (
    !id ||
    ordinal === null ||
    !bindingId ||
    modelId === undefined ||
    !isOneOf(value.state, [
      "created",
      "starting",
      "ready",
      "active",
      "recovering",
      "closing",
      "closed",
      "failed",
      "incompatible",
    ] as const) ||
    !isOneOf(value.residency, ["hot", "cold"] as const) ||
    runtimeEpoch === undefined ||
    nextRuntimeEpoch === undefined ||
    !capabilities ||
    typeof value.permissionRequests !== "boolean" ||
    !revision ||
    !projectionRevision ||
    typeof value.legacy !== "boolean"
  )
    return null;
  return {
    id: id as AgentSessionProjection["id"],
    ordinal,
    bindingId: bindingId as AgentSessionProjection["bindingId"],
    modelId: modelId as AgentSessionProjection["modelId"],
    state: value.state,
    residency: value.residency,
    runtimeEpoch: runtimeEpoch as AgentSessionProjection["runtimeEpoch"],
    nextRuntimeEpoch:
      nextRuntimeEpoch as AgentSessionProjection["nextRuntimeEpoch"],
    capabilities,
    permissionRequests: value.permissionRequests,
    revision: revision as AgentSessionProjection["revision"],
    projectionRevision:
      projectionRevision as AgentSessionProjection["projectionRevision"],
    legacy: value.legacy,
  };
}

export function safeAcpMutationResponse(
  value: unknown,
  decodeGoal?: (value: unknown) => AcpGoalState | null,
): AcpMutationResult | null {
  if (!isRecord(value) || !isRecord(value.projection)) return null;
  const projection = value.projection;
  const projectId = safeIdentifier(projection.projectId);
  const chatId = safeIdentifier(projection.chatId);
  const title = safeText(projection.title, 8192);
  const projectionRevision = safeCounter(projection.projectionRevision, true);
  const currentSessionId =
    projection.currentSessionId === null
      ? null
      : safeIdentifier(projection.currentSessionId);
  const nextCursor =
    projection.nextCursor === null
      ? null
      : safeIdentifier(projection.nextCursor);
  const forkedFrom =
    projection.forkedFrom === undefined
      ? undefined
      : safeIdentifier(projection.forkedFrom);
  // Display-only extras: an unsafe value is dropped, never trusted.
  const forkedFromTurnId = safeIdentifier(projection.forkedFromTurnId);
  const epoch = projection.childProjectionEpoch as number;
  const sessionNotices = safeSessionNotices(projection.sessionNotices);
  if (
    forkedFrom === null ||
    !projectId ||
    !chatId ||
    title === null ||
    !projectionRevision ||
    (projection.currentSessionId !== null && !currentSessionId) ||
    !Array.isArray(projection.sessions) ||
    !Array.isArray(projection.turns) ||
    projection.sessions.length > MAX_PAGE_SESSIONS ||
    projection.turns.length > MAX_PAGE_TURNS ||
    (projection.nextCursor !== null && !nextCursor)
  )
    return null;
  const sessions = projection.sessions.map(safeSession);
  const turns = projection.turns.map(safeTurn);
  if (sessions.some((session) => !session) || turns.some((turn) => !turn))
    return null;
  const safeSessions = sessions as AgentSessionProjection[];
  const sessionConfig =
    projection.sessionConfig == null
      ? null
      : decodeSessionConfig(projection.sessionConfig);
  if (projection.sessionConfig != null && !sessionConfig) return null;
  // Restored config belongs to the session the next send runs: the current
  // one, or with none the chat's last session, which a started session goes
  // on from. It never sits beside a live one; anything else is dropped
  // rather than shown.
  const restoredConfig =
    projection.restoredSessionConfig == null || sessionConfig
      ? null
      : decodeRestoredSessionConfig(projection.restoredSessionConfig);
  const restoredOwner =
    currentSessionId === null
      ? safeSessions.filter((session) => !session.legacy).at(-1)?.id
      : currentSessionId;
  const restoredSessionConfig =
    restoredConfig &&
    restoredConfig.sageAgentSessionId === restoredOwner &&
    (restoredConfig.awaiting === "start") === (currentSessionId === null)
      ? restoredConfig
      : null;
  const sessionConfigNotice =
    projection.sessionConfigNotice == null
      ? null
      : decodeSavedChoiceNotice(projection.sessionConfigNotice);
  const goal =
    projection.goal === undefined || !decodeGoal
      ? undefined
      : (decodeGoal(projection.goal) ?? { kind: "unavailable" as const });
  const configOwner = safeSessions.find(
    (session) => session.id === currentSessionId,
  );
  if (
    sessionConfig &&
    (sessionConfig.sageAgentSessionId !== currentSessionId ||
      sessionConfig.runtimeEpoch !== configOwner?.runtimeEpoch ||
      configOwner.residency !== "hot" ||
      !["ready", "active"].includes(configOwner.state))
  )
    return null;
  if (
    safeSessions.some(
      (session) =>
        session.capabilities.configCount !==
        (session.id === currentSessionId && !sessionConfig?.removed
          ? (sessionConfig?.configOptions.length ?? 0)
          : 0),
    )
  )
    return null;
  const safeTurns = turns as NonNullable<(typeof turns)[number]>[];

  let itemCount = 0;
  let activityCount = 0;
  for (const turn of safeTurns) {
    itemCount += turn.items.length;
    activityCount += turn.activities.length;
  }
  const sessionIds = new Set(safeSessions.map((session) => session.id));
  if (
    itemCount > MAX_PAGE_ITEMS ||
    activityCount > MAX_PAGE_ACTIVITIES ||
    (currentSessionId !== null &&
      !sessionIds.has(currentSessionId as AgentSessionProjection["id"])) ||
    safeTurns.some(
      (turn) =>
        !sessionIds.has(turn.sessionId) ||
        turn.items.some(
          (item) =>
            item.projectId !== projectId ||
            item.chatId !== chatId ||
            item.sessionId !== turn.sessionId ||
            item.turnId !== turn.id,
        ) ||
        turn.activities.some((activity) => activity.turnId !== turn.id),
    )
  )
    return null;
  return {
    projection: {
      projectId: projectId as AcpChatPage["projectId"],
      chatId: chatId as AcpChatPage["chatId"],
      title,
      projectionRevision:
        projectionRevision as AcpChatPage["projectionRevision"],
      currentSessionId: currentSessionId as AcpChatPage["currentSessionId"],
      sessions: safeSessions,
      sessionConfig,
      ...(restoredSessionConfig && { restoredSessionConfig }),
      ...(sessionConfigNotice && { sessionConfigNotice }),
      ...(goal && { goal }),
      ...(projection.usage === true && { usage: true }),
      // Decoded where it is shown, in the panel's lazy chunk.
      ...(projection.sessionSurface != null && {
        sessionSurface: projection.sessionSurface,
      }),
      turns: safeTurns,
      nextCursor: nextCursor as AcpChatPage["nextCursor"],
      ...(forkedFrom
        ? { forkedFrom: forkedFrom as AcpChatPage["chatId"] }
        : {}),
      ...(forkedFromTurnId && {
        forkedFromTurnId: forkedFromTurnId as AcpChatPage["forkedFromTurnId"],
      }),
      ...(projection.importedHistory === true && { importedHistory: true }),
      ...(Number.isSafeInteger(epoch) &&
        epoch > 0 && { childProjectionEpoch: epoch }),
      ...(sessionNotices.length > 0 && { sessionNotices }),
    },
  };
}

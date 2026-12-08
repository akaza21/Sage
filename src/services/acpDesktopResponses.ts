import {
  isOneOf,
  isRecord,
  safeCounter,
  safeIdentifier,
  safeIds,
  safeInt,
  safeList,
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
import {
  decodeGoalCapabilities,
  type AcpGoalState,
} from "../domain/acp/acpGoal";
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
  const modelCount = safeInt(value.modelCount, 0, 128);
  const configCount = safeInt(value.configCount, 0, 128);
  if (
    value.schemaVersion !== 1 ||
    !protocolVersion ||
    extensionSchemaId === undefined ||
    modelCount === null ||
    configCount === null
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
      (f) => typeof f !== "boolean",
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

import { decodeSessionConfig } from "../domain/acp/acpSessionConfig";
import {
  decodeRestoredSessionConfig,
  decodeSavedChoiceNotice,
} from "../domain/acp/acpRestoredSessionConfig";

function safeSession(value: unknown): AgentSessionProjection | null {
  if (!isRecord(value)) return null;
  const ids = safeIds(value, ["id", "bindingId"] as const);
  const modelId = safeNullableIdentifier(value.modelId);
  const runtimeEpoch = safeNullableCounter(value.runtimeEpoch, false);
  const nextRuntimeEpoch = safeNullableCounter(value.nextRuntimeEpoch, false);
  const ordinal = safeOrdinal(value.ordinal);
  const revision = safeCounter(value.revision, true);
  const projectionRevision = safeCounter(value.projectionRevision, false);
  const capabilities = safeCapabilities(value.capabilities);
  if (
    !ids ||
    ordinal === null ||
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
    ...(ids as Pick<AgentSessionProjection, "id" | "bindingId">),
    ordinal,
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
  const ids = safeIds(projection, ["projectId", "chatId"] as const);
  const title = safeText(projection.title, 8192);
  const projectionRevision = safeCounter(projection.projectionRevision, true);
  const currentSessionId = safeNullableIdentifier(projection.currentSessionId);
  const nextCursor = safeNullableIdentifier(projection.nextCursor);
  const forkedFrom =
    projection.forkedFrom === undefined
      ? undefined
      : safeIdentifier(projection.forkedFrom);
  // Display-only extras: an unsafe value is dropped, never trusted.
  const forkedFromTurnId = safeIdentifier(projection.forkedFromTurnId);
  const epoch = projection.childProjectionEpoch as number;
  const sessionNotices = safeSessionNotices(projection.sessionNotices);
  const sessions = safeList(
    projection.sessions,
    MAX_PAGE_SESSIONS,
    safeSession,
  );
  const turns = safeList(projection.turns, MAX_PAGE_TURNS, safeTurn);
  if (
    forkedFrom === null ||
    !ids ||
    title === null ||
    !projectionRevision ||
    currentSessionId === undefined ||
    !sessions ||
    !turns ||
    nextCursor === undefined
  )
    return null;
  const { projectId, chatId } = ids;
  const sessionConfig =
    projection.sessionConfig == null
      ? null
      : decodeSessionConfig(projection.sessionConfig);
  if (projection.sessionConfig != null && !sessionConfig) return null;
  const restoredConfig =
    projection.restoredSessionConfig == null || sessionConfig
      ? null
      : decodeRestoredSessionConfig(projection.restoredSessionConfig);
  const restoredOwner =
    currentSessionId ?? sessions.filter((s) => !s.legacy).at(-1)?.id;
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
  const configOwner = sessions.find((s) => s.id === currentSessionId);
  if (
    (sessionConfig &&
      (sessionConfig.sageAgentSessionId !== currentSessionId ||
        sessionConfig.runtimeEpoch !== configOwner?.runtimeEpoch ||
        configOwner.residency !== "hot" ||
        !isOneOf(configOwner.state, ["ready", "active"]))) ||
    sessions.some(
      (s) =>
        s.capabilities.configCount !==
        (s.id === currentSessionId && !sessionConfig?.removed
          ? (sessionConfig?.configOptions.length ?? 0)
          : 0),
    )
  )
    return null;

  let itemCount = 0;
  let activityCount = 0;
  const sessionIds = new Set(sessions.map((session) => session.id));
  if (
    (currentSessionId !== null &&
      !sessionIds.has(currentSessionId as AgentSessionProjection["id"])) ||
    turns.some(
      (turn) =>
        (itemCount += turn.items.length) > MAX_PAGE_ITEMS ||
        (activityCount += turn.activities.length) > MAX_PAGE_ACTIVITIES ||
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
      sessions,
      sessionConfig,
      ...(restoredSessionConfig && { restoredSessionConfig }),
      ...(sessionConfigNotice && { sessionConfigNotice }),
      ...(goal && { goal }),
      ...(projection.usage === true && { usage: true }),
      // Decoded where it is shown, in the panel's lazy chunk.
      ...(projection.sessionSurface != null && {
        sessionSurface: projection.sessionSurface,
      }),
      turns,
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

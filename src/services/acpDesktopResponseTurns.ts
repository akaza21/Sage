import {
  TURN_STATES,
  type HarnessActivityProjection,
  type TurnProjection,
  type TurnSessionActivity,
} from "../domain/acp";
import { SESSION_ACTIVITIES_MAX } from "../domain/acp/acpProjection";
import type { BrowserOperationProjection } from "../domain/browserOperation";
import {
  isOneOf,
  isRecord,
  safeCounter,
  safeIds,
  safeInt,
  safeList,
  safeNullableIdentifier,
  safeNullableText,
  safeOrdinal,
  safeText,
  safeTimestamp,
  safeTurnTimes,
} from "./acpDesktopGuards";
import { safeItemOrDegrade } from "./acpDesktopResponseItems";
import { validateAttachedContexts } from "../domain/attachedContext";
import { decodeSessionAction } from "../domain/acp/acpSessionAction";
import { decodeTurnCommand } from "../domain/acp/acpCommand";

const opt = <T>(v: unknown, fn: (x: unknown) => T) =>
  v === undefined ? undefined : fn(v);

/** Native caps: kind 64, label 256 and progress 512 bytes, none empty. */
function safeSessionActivity(value: unknown): TurnSessionActivity | null {
  if (!isRecord(value)) return null;
  const kind = safeText(value.kind, 64);
  const label = safeText(value.label, 256);
  const progress = opt(value.progress, (v) => safeText(v, 512));
  if (
    !kind ||
    !label ||
    progress === null ||
    progress === "" ||
    !isOneOf(value.state, [
      "running",
      "completed",
      "failed",
      "cancelled",
    ] as const)
  )
    return null;
  return progress === undefined
    ? { kind, label, state: value.state }
    : { kind, label, state: value.state, progress };
}

function safeBrowserOperation(
  value: unknown,
): BrowserOperationProjection | null {
  if (!isRecord(value)) return null;
  const ids = safeIds(value, [
    "projectId",
    "chatId",
    "sessionId",
    "turnId",
    "operationId",
  ] as const);
  const tabId = safeText(value.tabId, 128);
  const origin = safeText(value.origin, 512);
  const summary = safeText(value.summary, 512);
  const resultSummary = opt(value.resultSummary, (v) => safeText(v, 512));
  const createdAt = safeTimestamp(value.createdAt);
  const updatedAt = safeTimestamp(value.updatedAt);
  const operationKind = safeText(value.operation, 128);
  const known = isOneOf(operationKind, [
    "openTab",
    "navigate",
    "snapshotPage",
    "act",
    "waitFor",
    "screenshot",
    "readConsole",
    "readNetwork",
    "cdp",
  ] as const);
  if (
    !ids ||
    !tabId ||
    !origin ||
    !summary ||
    resultSummary === null ||
    createdAt === null ||
    updatedAt === null ||
    !operationKind ||
    !isOneOf(value.phase, [
      "started",
      "completed",
      "denied",
      "failed",
      "outcomeUnknown",
    ] as const)
  )
    return null;
  const rs = known
    ? resultSummary
    : "This browser operation is not supported by this version of Sage.";
  return {
    ...ids,
    tabId,
    operation: known ? operationKind : "unsupported",
    phase: known ? value.phase : "failed",
    origin,
    summary: known ? summary : "Unsupported browser operation",
    ...(rs !== undefined && { resultSummary: rs }),
    createdAt,
    updatedAt,
  } as BrowserOperationProjection;
}

function safeUsage(value: unknown): TurnProjection["usage"] | undefined | null {
  if (value === undefined) return undefined;
  if (!isRecord(value)) return null;
  const inputTokens = safeOrdinal(value.inputTokens);
  const outputTokens = safeOrdinal(value.outputTokens);
  const totalTokens = safeOrdinal(value.totalTokens);
  const contextWindow = opt(value.contextWindow, (v) =>
    safeInt(v, 0, 0xffff_ffff),
  );
  if (
    inputTokens === null ||
    outputTokens === null ||
    totalTokens === null ||
    contextWindow === null
  )
    return null;
  return contextWindow === undefined
    ? { inputTokens, outputTokens, totalTokens }
    : { inputTokens, outputTokens, totalTokens, contextWindow };
}

function safeActivity(value: unknown): HarnessActivityProjection | null {
  if (!isRecord(value) || !isRecord(value.provenance)) return null;
  const p = value.provenance;
  const ids = safeIds(value, ["id", "turnId", "parentItemId"] as const);
  const parentActivityId = safeNullableIdentifier(value.parentActivityId);
  const revision = safeCounter(value.revision, true);
  const externalKind = safeText(p.externalKind, 128);
  const extensionSchemaId = safeNullableIdentifier(p.extensionSchemaId);
  const safeLabel = safeNullableText(p.safeLabel, 512);
  const depth = safeInt(value.depth, 0, 255);
  if (
    !ids ||
    parentActivityId === undefined ||
    !isOneOf(value.role, ["root", "fork", "child", "unknown"] as const) ||
    !isOneOf(value.lifecycle, [
      "observed",
      "active",
      "completed",
      "failed",
      "cancelled",
      "unsupported",
    ] as const) ||
    depth === null ||
    p.schemaVersion !== 1 ||
    !isOneOf(p.sourceKind, [
      "tool",
      "extension",
      "collaboration",
      "unknown",
    ] as const) ||
    !externalKind ||
    extensionSchemaId === undefined ||
    safeLabel === undefined ||
    !revision
  )
    return null;
  return {
    ...(ids as Pick<
      HarnessActivityProjection,
      "id" | "turnId" | "parentItemId"
    >),
    parentActivityId:
      parentActivityId as HarnessActivityProjection["parentActivityId"],
    role: value.role,
    lifecycle: value.lifecycle,
    depth,
    provenance: {
      schemaVersion: 1,
      sourceKind: p.sourceKind,
      externalKind,
      extensionSchemaId,
      safeLabel,
    },
    revision: revision as HarnessActivityProjection["revision"],
  };
}

const TERMINAL_REASON_KINDS = [
  "authRequired",
  "harnessExited",
  "protocolError",
  "cancelledByUser",
  "refusedVersion",
  "timeout",
  "usageLimit",
  "other",
] as const;

function safeTerminalReason(
  value: unknown,
): TurnProjection["terminalReason"] | undefined | null {
  if (value === undefined) return undefined;
  if (!isRecord(value)) return null;
  if (typeof value.kind !== "string" || !value.kind || value.kind.length > 128)
    return null;
  const kind = isOneOf(value.kind, TERMINAL_REASON_KINDS)
    ? value.kind
    : "other";
  const message = opt(value.message, (v) => safeText(v, 8192));
  const remediation = opt(value.remediation, (v) => safeText(v, 8192));
  const resetsAtMs = opt(value.resetsAtMs, (r) =>
    safeInt(r, 1, Number.MAX_SAFE_INTEGER),
  );
  if (message === null || remediation === null || resetsAtMs === null)
    return null;
  return {
    kind,
    ...(message !== undefined && { message }),
    ...(remediation !== undefined && { remediation }),
    ...(resetsAtMs !== undefined && { resetsAtMs }),
  };
}

export function safeTurn(value: unknown): TurnProjection | null {
  if (!isRecord(value)) return null;
  const items = safeList(value.items, 512, safeItemOrDegrade);
  const activities = safeList(value.activities, 128, safeActivity);
  const rawContext = value.attachedContext ?? [];
  if (!items || !activities || !Array.isArray(rawContext)) return null;
  const ids = safeIds(value, ["id", "sessionId"] as const);
  let attachedContext: TurnProjection["attachedContext"];
  try {
    // Bounded like the composer: at most eight entries, each UTF-8 bounded.
    attachedContext = validateAttachedContexts(rawContext);
  } catch {
    return null;
  }
  const sessionAction = opt(value.sessionAction, decodeSessionAction);
  // Presentation only: a mark this build cannot show leaves plain text.
  const command =
    value.command === undefined ? null : decodeTurnCommand(value.command);
  const runtimeEpoch = safeCounter(value.runtimeEpoch, false);
  const revision = safeCounter(value.revision, true);
  const ordinal = safeOrdinal(value.ordinal);
  const times = safeTurnTimes(value);
  const usage = safeUsage(value.usage);
  const terminalReason = safeTerminalReason(value.terminalReason);
  const browserOperations = safeList(
    value.browserOperations ?? [],
    32,
    safeBrowserOperation,
  );
  const browserOperationsCollapsed = safeOrdinal(
    value.browserOperationsCollapsed ?? 0,
  );
  // Absent or an array; null is malformed.
  const sessionActivities = safeList(
    value.sessionActivities === undefined ? [] : value.sessionActivities,
    SESSION_ACTIVITIES_MAX,
    safeSessionActivity,
  );
  if (
    !ids ||
    !runtimeEpoch ||
    ordinal === null ||
    !isOneOf(value.state, TURN_STATES) ||
    !revision ||
    !times ||
    usage === null ||
    terminalReason === null ||
    !browserOperations ||
    !sessionActivities ||
    browserOperationsCollapsed === null
  )
    return null;
  return {
    ...(attachedContext.length > 0 && { attachedContext }),
    ...(sessionAction === null
      ? { unrecognizedAction: true }
      : sessionAction && { sessionAction }),
    ...(command && { command }),
    ...(value.conversationTarget === true && { conversationTarget: true }),
    ...(ids as Pick<TurnProjection, "id" | "sessionId">),
    runtimeEpoch: runtimeEpoch as TurnProjection["runtimeEpoch"],
    ordinal,
    state: value.state,
    revision: revision as TurnProjection["revision"],
    ...times,
    ...(usage && { usage }),
    ...(terminalReason && { terminalReason }),
    items,
    activities,
    browserOperations,
    browserOperationsCollapsed,
    ...(sessionActivities.length > 0 && { sessionActivities }),
  };
}

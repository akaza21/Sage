import {
  ITEM_LIFECYCLES,
  type AcpItem,
  type AcpItemIdentity,
  type ToolPresentation,
} from "../domain/acp";
import { utf8ByteLength } from "../domain/text";
import {
  isOneOf,
  isRecord,
  safeCounter,
  safeIdentifier,
  safeIds,
  safeList,
  safeNullableIdentifier,
  safeNullableText,
  safeOrdinal,
  safeText,
  safeTurnTimes,
} from "./acpDesktopGuards";
import { safeCollaborationItem } from "./acpDesktopCollaboration";
import { admittedImageDataUrl } from "./acpDesktopResponseImage";
import { safeUserInputRequest } from "./acpDesktopUserInput";
import { safeAlwaysScopes, safeKeptAnswers } from "./acpDesktopPermission";
import {
  MAX_FILE_CHANGES,
  safeFileChange,
  safeToolPresentation,
} from "./acpDesktopResponsePayloads";

// Matches the native `NormalizedPayload::Plan` bound (`BoundedVec<_, 128>`).
const MAX_PLAN_ENTRIES = 128;
const TOOL_STATES = [
  "pending",
  "inProgress",
  "waitingForApproval",
  "completed",
  "failed",
  "declined",
  "cancelled",
] as const;

function safeItemIdentity(
  value: Record<string, unknown>,
): AcpItemIdentity | null {
  const ids = safeIds(value, [
    "id",
    "projectId",
    "chatId",
    "sessionId",
    "turnId",
  ] as const);
  const activityId = safeNullableIdentifier(value.activityId);
  const runtimeEpoch = safeCounter(value.runtimeEpoch, false);
  const revision = safeCounter(value.revision, true);
  const ordinal = safeOrdinal(value.ordinal);
  const times = safeTurnTimes(value);
  if (
    !ids ||
    !runtimeEpoch ||
    !revision ||
    activityId === undefined ||
    ordinal === null ||
    !isOneOf(value.origin, ["primary", "harnessActivity"] as const) ||
    !isOneOf(value.lifecycle, ITEM_LIFECYCLES) ||
    !times
  )
    return null;
  return {
    ...(ids as Pick<
      AcpItemIdentity,
      "id" | "projectId" | "chatId" | "sessionId" | "turnId"
    >),
    runtimeEpoch: runtimeEpoch as AcpItemIdentity["runtimeEpoch"],
    ordinal,
    origin: value.origin,
    activityId: activityId as AcpItemIdentity["activityId"],
    lifecycle: value.lifecycle,
    revision: revision as AcpItemIdentity["revision"],
    ...times,
  };
}

export function safeItem(value: unknown): AcpItem | null {
  if (!isRecord(value) || !isRecord(value.payload)) return null;
  const identity = safeItemIdentity(value);
  if (!identity) return null;
  const { payload, kind, toolState } = value;
  if (
    kind !== "toolCall" &&
    kind !== "permissionRequest" &&
    toolState !== null
  ) {
    return null;
  }
  const out = <K extends AcpItem["kind"]>(
    k: K,
    p: Extract<AcpItem, { kind: K }>["payload"],
  ) => ({ ...identity, kind: k, toolState, payload: p }) as AcpItem;
  switch (kind) {
    case "text":
    case "userPrompt": {
      const text = safeText(payload.text, 262_144);
      if (text === null) return null;
      const { role } = payload;
      if (kind === "userPrompt")
        return Object.keys(payload).length === 1 ? out(kind, { text }) : null;
      return isOneOf(role, ["user", "assistant", "system"] as const)
        ? out(kind, { role, text })
        : null;
    }
    case "thoughtSummary": {
      const summary = safeText(payload.summary, 262_144);
      return summary !== null ? out(kind, { summary }) : null;
    }
    case "compactionNotice":
      return Object.keys(payload).length === 0 ? out(kind, {}) : null;
    // An extension message's payload is decoded by its lazy view.
    case "extensionMessage":
      return out(kind, payload);
    case "plan": {
      const entries = safeList(payload.entries, MAX_PLAN_ENTRIES, (entry) => {
        if (!isRecord(entry)) return null;
        const label = safeText(entry.label, 512);
        return label !== null &&
          isOneOf(entry.state, [
            "pending",
            "inProgress",
            "completed",
            "failed",
            "skipped",
          ] as const)
          ? { label, state: entry.state }
          : null;
      });
      return entries ? out(kind, { entries }) : null;
    }
    case "toolCall": {
      const presentation = safeToolPresentation(payload.presentation);
      const inputSummary = safeNullableText(payload.inputSummary, 65_536);
      const outputSummary = safeNullableText(
        payload.outputSummary ?? null,
        65_536,
      );
      return !isOneOf(toolState, TOOL_STATES) ||
        !presentation ||
        inputSummary === undefined ||
        outputSummary === undefined
        ? null
        : out(kind, { presentation, inputSummary, outputSummary });
    }
    case "fileChangeDiff": {
      if (typeof payload.truncated !== "boolean") return null;
      const changes = safeList(
        payload.changes,
        MAX_FILE_CHANGES,
        safeFileChange,
      );
      return changes
        ? out(kind, { changes, truncated: payload.truncated })
        : null;
    }
    case "image": {
      const image = admittedImageDataUrl(payload.mediaType, payload.dataUrl);
      const source = isOneOf(payload.source, ["user", "agent"] as const)
        ? payload.source
        : undefined;
      return image ? out(kind, source ? { ...image, source } : image) : null;
    }
    case "permissionRequest": {
      const requestId = safeIdentifier(payload.requestId);
      const label = safeText(payload.label, 512);
      const summary = safeText(payload.summary, 65_536);
      const offeredOptionKinds =
        safeList(payload.offeredOptionKinds, 8, (k) =>
          isOneOf(k, [
            "allow_once",
            "allow_always",
            "reject_once",
            "reject_always",
          ] as const)
            ? k
            : null,
        ) ?? undefined;
      const source = isOneOf(payload.source, [
        "harness",
        "browser",
        "browserDeveloper",
      ] as const)
        ? payload.source
        : undefined;
      const userInput = safeUserInputRequest(payload.userInput);
      const alwaysAllowScopes = safeAlwaysScopes(payload.alwaysAllowScopes);
      const answers = safeKeptAnswers(payload.answers);
      return userInput === undefined ||
        alwaysAllowScopes === null ||
        answers === null ||
        !isOneOf(toolState, TOOL_STATES) ||
        !requestId ||
        label === null ||
        summary === null ||
        !isOneOf(payload.state, [
          "received",
          "asked",
          "allowPending",
          "allowCommitted",
          "declinePending",
          "declineCommitted",
          "responseQueued",
          "resolvedAllowed",
          "resolvedDeclined",
          "cancelled",
        ] as const)
        ? null
        : out(kind, {
            requestId: requestId as Extract<
              AcpItem,
              { kind: "permissionRequest" }
            >["payload"]["requestId"],
            state: payload.state,
            label,
            summary,
            source,
            offeredOptionKinds,
            ...(alwaysAllowScopes && { alwaysAllowScopes }),
            ...(answers && { answers }),
            ...(payload.acceptsDenyReason === true && {
              acceptsDenyReason: true,
            }),
            category:
              typeof payload.category === "string"
                ? (payload.category as ToolPresentation["kind"] | "extension")
                : undefined,
            reason: safeNullableText(payload.reason ?? null, 2048) ?? null,
            ...(userInput && { userInput }),
          });
    }
    case "error": {
      const code = safeText(payload.code, 128);
      const message = safeText(payload.message, 8192);
      return code !== null &&
        message !== null &&
        typeof payload.recoverable === "boolean"
        ? out(kind, {
            code,
            message,
            recoverable: payload.recoverable,
            ...(isOneOf(payload.kind, ["attempt", "notice"] as const) && {
              kind: payload.kind,
            }),
          })
        : null;
    }
    case "unsupported": {
      const category = safeText(payload.category, 128);
      const summary = safeText(payload.summary, 16_384);
      return category !== null &&
        summary !== null &&
        typeof payload.truncated === "boolean"
        ? out(kind, { category, summary, truncated: payload.truncated })
        : null;
    }
    case "collaboration":
      return safeCollaborationItem(identity, payload);
    default:
      return null;
  }
}

function isDisplayTextOverflow(value: Record<string, unknown>): boolean {
  const { kind, payload, toolState } = value;
  if (!isRecord(payload)) return false;
  if (
    kind === "text" &&
    toolState === null &&
    isOneOf(payload.role, ["user", "assistant", "system"] as const) &&
    typeof payload.text === "string"
  ) {
    return utf8ByteLength(payload.text) > 262_144;
  }
  if (
    kind === "thoughtSummary" &&
    toolState === null &&
    typeof payload.summary === "string"
  ) {
    return utf8ByteLength(payload.summary) > 262_144;
  }
  if (
    kind === "toolCall" &&
    isOneOf(toolState, TOOL_STATES) &&
    isRecord(payload.presentation)
  ) {
    const outOver =
      typeof payload.outputSummary === "string" &&
      utf8ByteLength(payload.outputSummary) > 65_536;
    const inOver =
      typeof payload.inputSummary === "string" &&
      utf8ByteLength(payload.inputSummary) > 65_536;
    const tailOver =
      payload.presentation.kind === "execute" &&
      typeof payload.presentation.outputTail === "string" &&
      utf8ByteLength(payload.presentation.outputTail) > 16_384;
    if (!outOver && !inOver && !tailOver) return false;
    const strippedPresentation = tailOver
      ? { ...payload.presentation, outputTail: null }
      : payload.presentation;
    if (!safeToolPresentation(strippedPresentation)) return false;
    if (!inOver && safeNullableText(payload.inputSummary, 65_536) === undefined)
      return false;
    if (
      !outOver &&
      safeNullableText(payload.outputSummary ?? null, 65_536) === undefined
    )
      return false;
    return true;
  }
  return false;
}

/**
 * Decodes one transcript item, degrading a single observation item whose
 * display text (`outputSummary`, `inputSummary`, `outputTail`, `text`,
 * `thoughtSummary.summary`) exceeded its UTF-8 byte bound to an honest
 * `unsupported` placeholder instead of wiping the entire chat page. Security,
 * identity, discriminant, array-limit, and control-plane `permissionRequest`
 * violations remain strictly fail-closed (`null`).
 */
export function safeItemOrDegrade(value: unknown): AcpItem | null {
  const decoded = safeItem(value);
  if (decoded !== null) return decoded;
  if (!isRecord(value) || !isDisplayTextOverflow(value)) return null;
  const identity = safeItemIdentity(value);
  if (!identity) return null;
  const category =
    typeof value.kind === "string"
      ? (safeText(value.kind, 128) ?? "oversizedItem")
      : "unknown";
  return {
    ...identity,
    kind: "unsupported",
    toolState: null,
    payload: {
      category,
      summary: "Item omitted because its payload exceeded the display limit.",
      truncated: true,
    },
  };
}

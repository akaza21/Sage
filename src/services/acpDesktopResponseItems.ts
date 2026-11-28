import type { AcpItem, AcpItemIdentity, ToolPresentation } from "../domain/acp";
import {
  isOneOf,
  isRecord,
  safeCounter,
  safeIdentifier,
  safeNullableIdentifier,
  safeNullableText,
  safeOrdinal,
  safeText,
  safeTimestamp,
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

const MAX_PLAN_ENTRIES = 512;

function safeItemIdentity(
  value: Record<string, unknown>,
): AcpItemIdentity | null {
  const id = safeIdentifier(value.id);
  const projectId = safeIdentifier(value.projectId);
  const chatId = safeIdentifier(value.chatId);
  const sessionId = safeIdentifier(value.sessionId);
  const turnId = safeIdentifier(value.turnId);
  const activityId = safeNullableIdentifier(value.activityId);
  const runtimeEpoch = safeCounter(value.runtimeEpoch, false);
  const revision = safeCounter(value.revision, true);
  const ordinal = safeOrdinal(value.ordinal);
  const createdAt = safeTimestamp(value.createdAt);
  const updatedAt = safeTimestamp(value.updatedAt);
  const terminalAt =
    value.terminalAt === null ? null : safeTimestamp(value.terminalAt);
  if (
    !id ||
    !projectId ||
    !chatId ||
    !sessionId ||
    !turnId ||
    !runtimeEpoch ||
    !revision ||
    activityId === undefined ||
    ordinal === null ||
    !isOneOf(value.origin, ["primary", "harnessActivity"] as const) ||
    !isOneOf(value.lifecycle, [
      "started",
      "streaming",
      "completed",
      "failed",
      "cancelled",
      "unsupported",
    ] as const) ||
    createdAt === null ||
    updatedAt === null ||
    (terminalAt === null && value.terminalAt !== null)
  )
    return null;
  return {
    id: id as AcpItemIdentity["id"],
    projectId: projectId as AcpItemIdentity["projectId"],
    chatId: chatId as AcpItemIdentity["chatId"],
    sessionId: sessionId as AcpItemIdentity["sessionId"],
    turnId: turnId as AcpItemIdentity["turnId"],
    runtimeEpoch: runtimeEpoch as AcpItemIdentity["runtimeEpoch"],
    ordinal,
    origin: value.origin,
    activityId: activityId as AcpItemIdentity["activityId"],
    lifecycle: value.lifecycle,
    revision: revision as AcpItemIdentity["revision"],
    createdAt,
    updatedAt,
    terminalAt,
  };
}

export function safeItem(value: unknown): AcpItem | null {
  if (!isRecord(value) || !isRecord(value.payload)) return null;
  const identity = safeItemIdentity(value);
  if (!identity) return null;
  const { payload, kind, toolState } = value;
  switch (kind) {
    case "text":
    case "userPrompt": {
      const text = safeText(payload.text, 262_144);
      if (toolState !== null || text === null) return null;
      const { role } = payload;
      if (kind === "userPrompt")
        return Object.keys(payload).length === 1
          ? {
              ...identity,
              kind,
              toolState,
              payload: { text },
            }
          : null;
      return isOneOf(role, ["user", "assistant", "system"] as const)
        ? {
            ...identity,
            kind,
            toolState,
            payload: { role, text },
          }
        : null;
    }
    case "thoughtSummary": {
      const summary = safeText(payload.summary, 262_144);
      return toolState === null && summary !== null
        ? {
            ...identity,
            kind,
            toolState,
            payload: { summary },
          }
        : null;
    }
    case "compactionNotice":
      return toolState === null && Object.keys(payload).length === 0
        ? { ...identity, kind, toolState, payload: {} }
        : null;
    // An extension message's payload is decoded by its lazy view.
    case "extensionMessage":
      return toolState === null
        ? { ...identity, kind, toolState, payload }
        : null;
    case "plan": {
      if (
        toolState !== null ||
        !Array.isArray(payload.entries) ||
        payload.entries.length > MAX_PLAN_ENTRIES
      )
        return null;
      const entries = payload.entries.map((entry) => {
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
      return entries.some((entry) => !entry)
        ? null
        : {
            ...identity,
            kind,
            toolState,
            payload: {
              entries: entries as {
                label: string;
                state:
                  "pending" | "inProgress" | "completed" | "failed" | "skipped";
              }[],
            },
          };
    }
    case "toolCall": {
      const presentation = safeToolPresentation(payload.presentation);
      const inputSummary = safeNullableText(payload.inputSummary, 65_536);
      const outputSummary =
        payload.outputSummary === undefined
          ? null
          : safeNullableText(payload.outputSummary, 65_536);
      return !isOneOf(toolState, [
        "pending",
        "inProgress",
        "waitingForApproval",
        "completed",
        "failed",
        "declined",
        "cancelled",
      ] as const) ||
        !presentation ||
        inputSummary === undefined ||
        outputSummary === undefined
        ? null
        : {
            ...identity,
            kind,
            toolState,
            payload: { presentation, inputSummary, outputSummary },
          };
    }
    case "fileChangeDiff": {
      if (
        toolState !== null ||
        !Array.isArray(payload.changes) ||
        payload.changes.length > MAX_FILE_CHANGES ||
        typeof payload.truncated !== "boolean"
      )
        return null;
      const changes = payload.changes.map(safeFileChange);
      return changes.some((change) => !change)
        ? null
        : {
            ...identity,
            kind,
            toolState,
            payload: {
              changes: changes as NonNullable<(typeof changes)[number]>[],
              truncated: payload.truncated,
            },
          };
    }
    case "image": {
      const image = admittedImageDataUrl(payload.mediaType, payload.dataUrl);
      return toolState === null && image
        ? {
            ...identity,
            kind,
            toolState,
            payload: image,
          }
        : null;
    }
    case "permissionRequest": {
      const requestId = safeIdentifier(payload.requestId);
      const label = safeText(payload.label, 512);
      const summary = safeText(payload.summary, 65_536);
      const offeredOptionKinds =
        Array.isArray(payload.offeredOptionKinds) &&
        payload.offeredOptionKinds.length <= 8 &&
        payload.offeredOptionKinds.every((kind) =>
          isOneOf(kind, [
            "allow_once",
            "allow_always",
            "reject_once",
            "reject_always",
          ] as const),
        )
          ? (payload.offeredOptionKinds as Array<
              "allow_once" | "allow_always" | "reject_once" | "reject_always"
            >)
          : undefined;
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
        !isOneOf(toolState, [
          "pending",
          "inProgress",
          "waitingForApproval",
          "completed",
          "failed",
          "declined",
          "cancelled",
        ] as const) ||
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
        : {
            ...identity,
            kind,
            toolState,
            payload: {
              requestId: requestId as Extract<
                AcpItem,
                { kind: "permissionRequest" }
              >["payload"]["requestId"],
              state: payload.state,
              label,
              summary,
              source,
              offeredOptionKinds,
              ...(alwaysAllowScopes ? { alwaysAllowScopes } : {}),
              ...(answers ? { answers } : {}),
              ...(payload.acceptsDenyReason === true
                ? { acceptsDenyReason: true }
                : {}),
              category:
                typeof payload.category === "string"
                  ? (payload.category as ToolPresentation["kind"] | "extension")
                  : undefined,
              reason: safeNullableText(payload.reason ?? null, 2048) ?? null,
              ...(userInput ? { userInput } : {}),
            },
          };
    }
    case "error": {
      const code = safeText(payload.code, 128);
      const message = safeText(payload.message, 8192);
      return toolState === null &&
        code !== null &&
        message !== null &&
        typeof payload.recoverable === "boolean"
        ? {
            ...identity,
            kind,
            toolState,
            payload: {
              code,
              message,
              recoverable: payload.recoverable,
              ...(payload.kind === "attempt" || payload.kind === "notice"
                ? { kind: payload.kind }
                : {}),
            },
          }
        : null;
    }
    case "unsupported": {
      const category = safeText(payload.category, 128);
      const summary = safeText(payload.summary, 16_384);
      return toolState === null &&
        category !== null &&
        summary !== null &&
        typeof payload.truncated === "boolean"
        ? {
            ...identity,
            kind,
            toolState,
            payload: { category, summary, truncated: payload.truncated },
          }
        : null;
    }
    case "collaboration":
      return toolState === null
        ? safeCollaborationItem(identity, payload)
        : null;
    default:
      return null;
  }
}

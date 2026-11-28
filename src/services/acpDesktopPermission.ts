import type {
  ResolvePermissionDecisionRequest,
  ResolvePermissionDecisionResponse,
  UserInputAnswer,
} from "../domain/acp";
import {
  isRecord,
  safeCounter,
  safeIdentifier,
  safeText,
} from "./acpDesktopGuards";

type AlwaysAllowScope = { id: string; label: string };

/** The non-secret answers the host kept with a settled question: absent is
 * `undefined`; a malformed or over-long list is `null` (the item is refused).
 * Bounds mirror the host's (8 answers, 4 KiB kept per request). */
export function safeKeptAnswers(
  value: unknown,
): UserInputAnswer[] | undefined | null {
  if (value === undefined || value === null) return undefined;
  if (!Array.isArray(value) || value.length > 8) return null;
  const answers: UserInputAnswer[] = [];
  for (const entry of value) {
    if (!isRecord(entry)) return null;
    const questionId = safeText(entry.questionId, 128);
    if (!questionId) return null;
    const answer: UserInputAnswer = { questionId };
    if (entry.selectedOption !== undefined) {
      const option = safeText(entry.selectedOption, 256);
      if (!option) return null;
      answer.selectedOption = option;
    }
    if (entry.selectedOptions !== undefined) {
      const options = entry.selectedOptions;
      if (!Array.isArray(options) || options.length > 50) return null;
      const labels = options.map((label) => safeText(label, 256));
      if (labels.some((label) => !label)) return null;
      answer.selectedOptions = labels as string[];
    }
    if (entry.text !== undefined) {
      const text = safeText(entry.text, 4096);
      if (text === null) return null;
      answer.text = text;
    }
    answers.push(answer);
  }
  return answers;
}

/** The harness's named always-allow scopes: absent is `undefined`, a
 * malformed or over-long list is `null` (the item is refused). */
export function safeAlwaysScopes(
  value: unknown,
): AlwaysAllowScope[] | undefined | null {
  if (value === undefined || value === null) return undefined;
  if (!Array.isArray(value) || value.length > 4) return null;
  const scopes: AlwaysAllowScope[] = [];
  for (const scope of value) {
    if (!isRecord(scope)) return null;
    const id = safeText(scope.id, 64);
    const label = safeText(scope.label, 128);
    if (!id || !label) return null;
    scopes.push({ id, label });
  }
  return scopes;
}

export function safePermissionIdentity(
  value: unknown,
  request: Omit<ResolvePermissionDecisionRequest, "decision">,
) {
  if (!isRecord(value)) return null;
  const identity = {
    projectId: safeIdentifier(value.projectId),
    chatId: safeIdentifier(value.chatId),
    sessionId: safeIdentifier(value.sessionId),
    turnId: safeIdentifier(value.turnId),
    runtimeEpoch: safeCounter(value.runtimeEpoch, false),
    requestId: safeIdentifier(value.requestId),
  };
  return Object.entries(identity).every(
    ([key, field]) => field && field === request[key as keyof typeof request],
  )
    ? (identity as typeof request)
    : null;
}

function safePermissionDecision(
  value: unknown,
  request: ResolvePermissionDecisionRequest,
): ResolvePermissionDecisionResponse | null {
  if (!isRecord(value)) return null;
  const identity = safePermissionIdentity(value, request);
  const browser = value.source === "browser";
  // One table per source: its keys are the decisions that source accepts,
  // so a decision outside it has no expected state and is refused.
  const states: Record<string, string> = browser
    ? {
        allowOnce: "resolvedAllowed",
        allowForOriginSession: "resolvedAllowed",
        allowDeveloperMode: "resolvedAllowed",
        deny: "resolvedDeclined",
      }
    : {
        ask: "asked",
        allowOnce: "allowPending",
        allowAlways: "allowPending",
        deny: "declinePending",
      };
  const expectedState = Object.hasOwn(states, request.decision)
    ? states[request.decision]
    : null;
  if (
    !identity ||
    value.decision !== request.decision ||
    (value.source !== undefined && value.source !== "browser") ||
    !expectedState ||
    value.state !== expectedState
  ) {
    return null;
  }
  return {
    ...identity,
    // Equal to the checked response values; the table holds only known states.
    decision: request.decision,
    state: expectedState,
    ...(browser ? { source: "browser" as const } : {}),
  } as ResolvePermissionDecisionResponse;
}

export async function resolvePermissionDecision(
  request: ResolvePermissionDecisionRequest,
  invoke: (
    command: string,
    request: ResolvePermissionDecisionRequest,
  ) => Promise<unknown>,
  invalidResponse: () => Error,
): Promise<ResolvePermissionDecisionResponse> {
  const response = await invoke("resolve_permission_decision", request);
  const safe = safePermissionDecision(response, request);
  if (!safe) throw invalidResponse();
  return safe;
}

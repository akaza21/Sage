import type { AcpCommandFailure } from "../domain/acp";
import { isTauriRuntime } from "../ports/desktopRuntime";
import { invokeNative } from "../ports/nativeInvoke";
import { isOneOf, isRecord, safeMessage } from "./acpDesktopGuards";

export function safeFailure(value: unknown): AcpCommandFailure {
  if (value instanceof AcpDesktopError) return value.failure;
  if (isRecord(value)) {
    const { terminalAt, accountReadStartedAt, ...detail } = value;
    if (terminalAt !== undefined || accountReadStartedAt !== undefined)
      return {
        ...safeFailure(detail),
        ...(Number.isSafeInteger(terminalAt)
          ? { terminalAt: terminalAt as number }
          : {}),
        ...(Number.isSafeInteger(accountReadStartedAt)
          ? { accountReadStartedAt: accountReadStartedAt as number }
          : {}),
      };
    if (isOneOf(value.promptDispatch, ["notStarted", "unknown"] as const)) {
      const { promptDispatch, ...detail } = value;
      const failure = safeFailure(
        isRecord(value.failure) ? value.failure : detail,
      );
      return { ...failure, promptDispatch };
    }
    const kind = value.kind;
    const message = safeMessage(value.message);
    if (
      kind === "unavailable" &&
      message &&
      isOneOf(value.reason, [
        "desktopRuntimeUnavailable",
        "bindingUnavailable",
        "capabilityUnavailable",
        "platformUnsupported",
        "sessionUnavailable",
        "imageInputUnsupported",
      ])
    ) {
      return { kind, reason: value.reason, message };
    }
    if (
      kind === "conflict" &&
      message &&
      isOneOf(value.resource, [
        "projectGeneration",
        "configRevision",
        "projectionRevision",
        "session",
        "runtimeEpoch",
        "turnState",
        "turnRevision",
        "clientIntent",
        "steerOutcomeUnknown",
      ])
    ) {
      return { kind, resource: value.resource, message };
    }
    if (
      kind === "capacity" &&
      message &&
      isOneOf(value.resource, [
        "activeTurn",
        "liveTree",
        "history",
        "pageRead",
        "storage",
        "queue",
      ]) &&
      Number.isSafeInteger(value.limit) &&
      (value.limit as number) >= 0
    ) {
      return {
        kind,
        resource: value.resource,
        limit: value.limit as number,
        message,
      };
    }
    if (
      (kind === "signInRequired" ||
        kind === "invalidRequest" ||
        kind === "rejected" ||
        kind === "recoveryRequired" ||
        kind === "internal") &&
      message
    ) {
      return { kind, message };
    }
  }
  return { kind: "internal", message: "The ACP request failed safely." };
}

export class AcpDesktopError extends Error {
  readonly failure: AcpCommandFailure;
  readonly receivedAt: number | null;

  constructor(failure: AcpCommandFailure) {
    super(failure.message);
    this.name = "AcpDesktopError";
    this.failure = failure;
    // Local recovery only: native account-read starts use the same epoch clock.
    this.receivedAt = failure.terminalAt == null ? Date.now() : null;
  }
}

export async function invokeAcp<
  T,
  Request extends object = Record<string, never>,
>(command: string, request?: Request): Promise<T> {
  if (!isTauriRuntime()) {
    throw new AcpDesktopError({
      kind: "unavailable",
      reason: "desktopRuntimeUnavailable",
      message: "Sage desktop required.",
    });
  }

  try {
    return await invokeNative<T>(command, request && { request });
  } catch (error: unknown) {
    if (error instanceof AcpDesktopError) {
      throw error;
    }
    throw new AcpDesktopError(safeFailure(error));
  }
}

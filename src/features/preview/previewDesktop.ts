import type {
  PreviewProjectionOwner,
  PreviewTargetRef,
} from "../../domain/previewProjection";
import { invokeNative } from "../../ports/nativeInvoke";
import { isTauriRuntime } from "../../ports/desktopRuntime";
import {
  boundedIdentifier,
  decimalU64Counter,
  isRecord,
} from "../../domain/guards";
import { utf8ByteLength } from "../../domain/text";

export type { PreviewTargetRef } from "../../domain/previewProjection";

export type PreviewDiscoveryRequest = Omit<
  PreviewProjectionOwner,
  "transitionEpoch"
> & { expectedTransitionEpoch: number };

export type PreviewDiscoveryResponse = {
  projectId: string;
  transitionEpoch: number;
  targets: PreviewTargetRef[];
  truncated: boolean;
};

export type PreviewHealthResponse = {
  ref: PreviewTargetRef;
  origin: string | null;
  healthy: boolean;
};

export type PreviewStartResponse = { ref: PreviewTargetRef; origin: string };
export type PreviewStopResponse = { ref: PreviewTargetRef };

type PreviewFailure = {
  kind: "invalidRequest" | "conflict" | "unavailable" | "internal";
  message: string;
  resource?: string;
};

const MAX_PREVIEW_TARGETS = 16;
const REQUEST_KEYS = [
  "projectId",
  "projectGeneration",
  "expectedTransitionEpoch",
  "chatId",
  "sessionId",
  "runtimeEpoch",
] as const;
const TARGET_KEYS = [...REQUEST_KEYS, "rootId", "scriptName"] as const;

export function previewDesktopAvailable(): boolean {
  return isTauriRuntime();
}

function safeIdentifier(value: unknown): value is string {
  return boundedIdentifier(value) !== null;
}

function safeCounter(value: unknown, allowZero: boolean): value is string {
  return decimalU64Counter(value, { allowZero }) !== null;
}

function isLoopbackOrigin(value: unknown): value is string {
  if (
    typeof value !== "string" ||
    value.length === 0 ||
    utf8ByteLength(value) > 2048
  ) {
    return false;
  }
  try {
    const url = new URL(value);
    return (
      (url.protocol === "http:" || url.protocol === "https:") &&
      url.username === "" &&
      url.password === "" &&
      (url.hostname === "127.0.0.1" || url.hostname === "[::1]") &&
      url.port !== ""
    );
  } catch {
    return false;
  }
}

function validIdentity(value: Record<string, unknown>, numericMatch: boolean) {
  return (
    safeIdentifier(value.projectId) &&
    safeCounter(value.projectGeneration, true) &&
    safeEpoch(value.expectedTransitionEpoch) &&
    (numericMatch
      ? Number(value.projectGeneration) === value.expectedTransitionEpoch
      : value.projectGeneration === String(value.expectedTransitionEpoch)) &&
    safeIdentifier(value.chatId) &&
    safeIdentifier(value.sessionId) &&
    safeCounter(value.runtimeEpoch, false)
  );
}

function assertTarget(value: unknown): asserts value is PreviewTargetRef {
  if (
    !isRecord(value) ||
    !hasExactKeys(value, TARGET_KEYS) ||
    !validIdentity(value, false) ||
    !safeIdentifier(value.rootId) ||
    (value.scriptName !== "dev" && value.scriptName !== "start")
  ) {
    throw new PreviewDesktopError(invalid("Preview target is invalid."));
  }
}

function hasExactKeys(
  value: Record<string, unknown>,
  keys: readonly string[],
): boolean {
  const actual = Object.keys(value);
  return (
    actual.length === keys.length && actual.every((key) => keys.includes(key))
  );
}

function sameRequest(
  left: PreviewDiscoveryRequest,
  right: PreviewDiscoveryRequest,
): boolean {
  return REQUEST_KEYS.every((key) => left[key] === right[key]);
}

function sameTarget(left: PreviewTargetRef, right: PreviewTargetRef): boolean {
  return TARGET_KEYS.every((key) => left[key] === right[key]);
}

function assertRequest(
  value: unknown,
): asserts value is PreviewDiscoveryRequest {
  if (
    !isRecord(value) ||
    !hasExactKeys(value, REQUEST_KEYS) ||
    !validIdentity(value, true)
  ) {
    throw new PreviewDesktopError(
      invalid("Preview request identity is invalid."),
    );
  }
}

function invalid(message: string): PreviewFailure {
  return { kind: "invalidRequest", message };
}

function safeFailure(value: unknown): PreviewFailure {
  if (
    isRecord(value) &&
    typeof value.message === "string" &&
    value.message.length > 0 &&
    utf8ByteLength(value.message) <= 8192 &&
    (value.kind === "invalidRequest" ||
      value.kind === "conflict" ||
      value.kind === "unavailable" ||
      value.kind === "internal")
  ) {
    return {
      kind: value.kind,
      message: value.message,
      ...(safeIdentifier(value.resource) ? { resource: value.resource } : {}),
    };
  }
  return { kind: "internal", message: "The Preview request failed safely." };
}

class PreviewDesktopError extends Error {
  constructor(readonly failure: PreviewFailure) {
    super(failure.message);
    this.name = "PreviewDesktopError";
  }
}

async function invokePreview<T>(command: string, request: object): Promise<T> {
  if (!isTauriRuntime()) {
    throw new PreviewDesktopError({
      kind: "unavailable",
      message: "Preview is available only in the Sage desktop runtime.",
    });
  }
  try {
    return await invokeNative<T>(command, { request });
  } catch (error) {
    throw new PreviewDesktopError(safeFailure(error));
  }
}

export async function discoverPreviewTargets(
  request: PreviewDiscoveryRequest,
): Promise<PreviewDiscoveryResponse> {
  assertRequest(request);
  const exactRequest: PreviewDiscoveryRequest = {
    projectId: request.projectId,
    projectGeneration: request.projectGeneration,
    expectedTransitionEpoch: request.expectedTransitionEpoch,
    chatId: request.chatId,
    sessionId: request.sessionId,
    runtimeEpoch: request.runtimeEpoch,
  };
  const response = await invokePreview<unknown>(
    "discover_preview_targets",
    exactRequest,
  );
  if (!isRecord(response) || !Array.isArray(response.targets)) {
    throw new PreviewDesktopError(
      invalid("Preview discovery returned an invalid response."),
    );
  }
  response.targets.forEach(assertTarget);
  if (
    response.projectId !== exactRequest.projectId ||
    response.transitionEpoch !== exactRequest.expectedTransitionEpoch ||
    response.targets.length > MAX_PREVIEW_TARGETS ||
    typeof response.truncated !== "boolean" ||
    !response.targets.every((target) => sameRequest(target, exactRequest))
  ) {
    throw new PreviewDesktopError(
      invalid("Preview discovery returned an invalid response."),
    );
  }
  return response as PreviewDiscoveryResponse;
}

function safeEpoch(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

async function invokeTarget<T extends { ref: PreviewTargetRef }>(
  command: string,
  ref: PreviewTargetRef,
  invalidMessage: string,
  check?: (response: Record<string, unknown>) => string | null,
): Promise<T> {
  assertTarget(ref);
  const response = await invokePreview<unknown>(command, ref);
  if (!isRecord(response) || response.ref === undefined) {
    throw new PreviewDesktopError(invalid(invalidMessage));
  }
  const extraError = check?.(response);
  if (extraError) throw new PreviewDesktopError(invalid(extraError));
  assertTarget(response.ref);
  if (!sameTarget(response.ref, ref)) {
    throw new PreviewDesktopError(invalid(invalidMessage));
  }
  return response as T;
}

export async function getPreviewHealth(
  ref: PreviewTargetRef,
): Promise<PreviewHealthResponse> {
  return invokeTarget<PreviewHealthResponse>(
    "get_preview_health",
    ref,
    "Preview health returned an invalid response.",
    (response) =>
      typeof response.healthy === "boolean" &&
      (response.origin === null || isLoopbackOrigin(response.origin))
        ? null
        : "Preview health returned an invalid response.",
  );
}

export async function startPreviewTarget(
  ref: PreviewTargetRef,
): Promise<PreviewStartResponse> {
  return invokeTarget<PreviewStartResponse>(
    "start_preview_target",
    ref,
    "Preview start returned an invalid response.",
    (response) =>
      isLoopbackOrigin(response.origin)
        ? null
        : "Preview start returned an invalid origin.",
  );
}

export async function stopPreviewTarget(
  ref: PreviewTargetRef,
): Promise<PreviewStopResponse> {
  return invokeTarget<PreviewStopResponse>(
    "stop_preview_target",
    ref,
    "Preview stop returned an invalid response.",
  );
}

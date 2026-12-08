import { isRecord } from "../../../domain/guards";
import type { ResourceRef } from "../../../domain/resource";
import { invokeNative, isTauriRuntime } from "../../../ports/nativeInvoke";
import { registerWorkbenchSlots } from "../../../shared/state/workbenchSlots";

export interface QuickOpenRequest {
  projectId: string;
  expectedTransitionEpoch: number;
  query: string;
  limit: number;
  generation: number;
  session: number;
  recent: readonly ResourceRef[];
  browse?: boolean;
}

export interface QuickOpenMatch extends ResourceRef {
  positions: number[];
}

export interface QuickOpenResponse {
  state: "ready" | "superseded";
  results: QuickOpenMatch[];
  indexedFiles: number;
  truncated: boolean;
  refreshing: boolean;
}

export type QuickOpenInvoke = (
  command: string,
  args: Record<string, unknown>,
) => Promise<unknown>;

export const QUICK_OPEN_LIMIT = 50;

function parseMatch(value: unknown): QuickOpenMatch | null {
  if (
    !isRecord(value) ||
    typeof value.rootId !== "string" ||
    typeof value.relativePath !== "string" ||
    !Array.isArray(value.positions) ||
    !value.positions.every(
      (position) =>
        Number.isInteger(position) &&
        position >= 0 &&
        position < (value.relativePath as string).length,
    )
  ) {
    return null;
  }
  return {
    rootId: value.rootId,
    relativePath: value.relativePath,
    positions: value.positions as number[],
  };
}

export function parseQuickOpenResponse(value: unknown): QuickOpenResponse {
  const results =
    isRecord(value) && Array.isArray(value.results)
      ? value.results.map(parseMatch)
      : null;
  if (
    !isRecord(value) ||
    (value.state !== "ready" && value.state !== "superseded") ||
    !results ||
    results.length > QUICK_OPEN_LIMIT ||
    results.some((result) => result === null) ||
    !Number.isInteger(value.indexedFiles) ||
    typeof value.truncated !== "boolean" ||
    typeof value.refreshing !== "boolean"
  ) {
    throw new Error("invalid Quick Open response");
  }
  return {
    state: value.state,
    results: results as QuickOpenMatch[],
    indexedFiles: value.indexedFiles as number,
    truncated: value.truncated,
    refreshing: value.refreshing,
  };
}

function invokeDesktop(command: string, args: Record<string, unknown>) {
  if (!isTauriRuntime()) {
    return Promise.reject(
      new Error("Quick Open is available in the Sage desktop runtime."),
    );
  }
  return invokeNative(command, args);
}

let invoke: QuickOpenInvoke = invokeDesktop;

export function setQuickOpenInvoke(next: QuickOpenInvoke | null) {
  invoke = next ?? invokeDesktop;
  if (next) {
    registerWorkbenchSlots({ queryQuickOpen });
  }
}

export async function queryQuickOpen(
  request: QuickOpenRequest,
): Promise<QuickOpenResponse> {
  return parseQuickOpenResponse(await invoke("quick_open_query", { request }));
}

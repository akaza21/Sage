import { decimalU64Counter, isRecord } from "../domain/guards";
import { listenNative } from "../ports/desktopRuntime";
import { invokeNative } from "../ports/nativeInvoke";
import { decodeBase64, isBase64, utf8ByteLength } from "../domain/text";

function bad(msg: string): never {
  throw new Error(`Invalid terminal ${msg}`);
}

/**
 * Native limits, mirrored from `src-tauri/src/user_terminal.rs`. Both sides
 * test the same literal bounds, so a change to one side fails its tests.
 */
export const TERMINAL_MAX_COLUMNS = 500;
export const TERMINAL_MAX_ROWS = 300;
export const TERMINAL_INPUT_BYTES = 4_096;

function dims(
  columns: number,
  rows: number,
): { columns: number; rows: number } {
  if (!(
    columns >= 1 &&
    columns <= TERMINAL_MAX_COLUMNS &&
    !(columns % 1) &&
    rows >= 1 &&
    rows <= TERMINAL_MAX_ROWS &&
    !(rows % 1)
  )) {
    bad("dimensions");
  }
  return { columns, rows };
}

export interface UserTerminalScope {
  projectId: string;
  projectGeneration: string;
  chatId?: string;
}

export interface UserTerminalHandle {
  sessionId: string;
  revision: string;
}

export interface UserTerminalSession extends UserTerminalHandle {
  shellPath: string;
}

export interface UserTerminalPage {
  bytes: Uint8Array;
  nextCursor: string;
  truncated: boolean;
}

export interface UserTerminalPushChunk extends UserTerminalPage {
  cursor: string;
}

const detached = "Terminal detached.";

const ERROR_LABELS: Readonly<Record<string, string>> = {
  unavailable: "Terminal unavailable.",
  capacity: "Terminal limit.",
  invalid_scope: detached,
  unknown_session: detached,
  ended: "Session ended",
  busy: "Input was not sent: the program in the terminal is not reading it.",
};

export function terminalErrorLabel(error: unknown): string {
  return (
    ERROR_LABELS[String((error as { code?: unknown } | null)?.code)] ??
    "Terminal failed."
  );
}

const handlePattern = /^[\da-f]{8}(-[\da-f]{4}){3}-[\da-f]{12}$/;

function record(value: unknown): Record<string, unknown> {
  if (!isRecord(value)) bad("response");
  return value;
}

function decimal(value: unknown): string {
  return decimalU64Counter(value, { allowZero: true }) ?? bad("cursor");
}

function wireHandle({
  sessionId,
  revision,
}: UserTerminalHandle): UserTerminalHandle {
  if (
    typeof sessionId !== "string" ||
    !handlePattern.test(sessionId) ||
    decimal(revision) === "0"
  )
    bad("handle");
  return { sessionId, revision };
}

function send<T>(
  op: string,
  scope: UserTerminalScope,
  handle: UserTerminalHandle | null,
  extra?: Record<string, unknown>,
): Promise<T> {
  return invokeNative<T>(`terminal_${op}`, {
    request: {
      scope,
      ...(handle && { handle: wireHandle(handle) }),
      ...extra,
    },
  });
}

export async function createUserTerminal(
  scope: UserTerminalScope,
  columns: number,
  rows: number,
): Promise<UserTerminalSession> {
  const res = record(await send("create", scope, null, dims(columns, rows)));
  const shellPath = String(res.shellPath ?? "");
  if (!shellPath || shellPath.length > 32_767) {
    bad("shell");
  }
  return { ...wireHandle(res as unknown as UserTerminalHandle), shellPath };
}

export async function writeUserTerminal(
  scope: UserTerminalScope,
  handle: UserTerminalHandle,
  text: string,
): Promise<void> {
  if (!text) bad("input");
  if (utf8ByteLength(text) > TERMINAL_INPUT_BYTES) {
    bad(`input: exceeds ${TERMINAL_INPUT_BYTES}-byte limit`);
  }
  return send<void>("write", scope, handle, { text });
}

export async function resizeUserTerminal(
  scope: UserTerminalScope,
  handle: UserTerminalHandle,
  columns: number,
  rows: number,
): Promise<void> {
  return send<void>("resize", scope, handle, dims(columns, rows));
}

function parseOutputPage({
  bytesBase64: encoded,
  nextCursor,
  truncated,
}: Record<string, unknown>): UserTerminalPage {
  if (
    typeof encoded !== "string" ||
    encoded.length > 64_000 ||
    !isBase64(encoded) ||
    typeof truncated !== "boolean"
  )
    bad("output page");
  return {
    bytes: decodeBase64(encoded),
    nextCursor: decimal(nextCursor),
    truncated,
  };
}

export async function readUserTerminal(
  scope: UserTerminalScope,
  handle: UserTerminalHandle,
  cursor: string,
  wait = true,
): Promise<UserTerminalPage> {
  return parseOutputPage(
    record(
      await send("read", scope, handle, {
        cursor: decimal(cursor),
        ...(!wait && { wait }),
      }),
    ),
  );
}

export function subscribeUserTerminalOutput(
  handle: UserTerminalHandle,
  onChunk: (chunk: UserTerminalPushChunk) => void,
): Promise<() => void> {
  const h = wireHandle(handle);
  return listenNative<unknown>("terminal:output", ({ payload }) => {
    try {
      const raw = record(payload);
      if (raw.sessionId === h.sessionId && raw.revision === h.revision)
        onChunk({ ...parseOutputPage(raw), cursor: decimal(raw.cursor) });
    } catch {
      // Ignore malformed push frames; catch-up read resynchronizes cursor.
    }
  });
}

export function closeUserTerminal(
  scope: UserTerminalScope,
  handle: UserTerminalHandle,
): Promise<void> {
  return send<void>("close", scope, handle);
}

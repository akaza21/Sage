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
    (columns | 0) === columns &&
    rows >= 1 &&
    rows <= TERMINAL_MAX_ROWS &&
    (rows | 0) === rows
  )) {
    bad("dimensions");
  }
  return { columns, rows };
}

export interface UserTerminalScope {
  projectId: string;
  projectGeneration: string;
  chatId: string;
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

export function terminalErrorCode(error: unknown): unknown {
  return (error as { code?: unknown } | null)?.code;
}

export function terminalErrorLabel(error: unknown): string {
  const code = (error as { code?: unknown } | null)?.code;
  if (code === "unavailable")
    return "Terminal is unavailable on this platform.";
  if (code === "capacity")
    return "Terminal limit reached for this chat or project.";
  if (code === "invalid_scope" || code === "unknown_session")
    return "This terminal is no longer attached to the current chat.";
  if (code === "ended") return "Session ended";
  if (code === "busy")
    return "Input was not sent: the program in the terminal is not reading it.";
  return "Terminal operation failed. The native session may need cleanup.";
}

const handlePattern = /^[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12}$/;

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
  ) {
    bad("handle");
  }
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
  if (!text || utf8ByteLength(text) > TERMINAL_INPUT_BYTES) {
    throw new Error("Terminal input must be 1–4096 UTF-8 bytes");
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

function parseOutputPage(page: Record<string, unknown>): UserTerminalPage {
  const encoded = page.bytesBase64;
  if (
    typeof encoded !== "string" ||
    encoded.length > 64_000 ||
    !isBase64(encoded) ||
    typeof page.truncated !== "boolean"
  ) {
    bad("output page");
  }
  // The validated base64 is at most 64,000 characters: at most 48,000 bytes.
  return {
    bytes: decodeBase64(encoded),
    nextCursor: decimal(page.nextCursor),
    truncated: page.truncated,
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
        ...(wait ? null : { wait }),
      }),
    ),
  );
}

export function subscribeUserTerminalOutput(
  handle: UserTerminalHandle,
  onChunk: (chunk: UserTerminalPushChunk) => void,
): Promise<() => void> {
  const { sessionId, revision } = wireHandle(handle);
  return listenNative<unknown>("terminal:output", ({ payload }) => {
    try {
      const raw = record(payload);
      if (raw.sessionId === sessionId && raw.revision === revision) {
        onChunk({ ...parseOutputPage(raw), cursor: decimal(raw.cursor) });
      }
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

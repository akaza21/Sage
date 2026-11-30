import { invokeNative } from "../ports/nativeInvoke";
import { utf8ByteLength } from "../domain/text";

/**
 * Native limits, mirrored from `src-tauri/src/user_terminal.rs`. Both sides
 * test the same literal bounds, so a change to one side fails its tests.
 */
export const TERMINAL_MAX_COLUMNS = 500;
export const TERMINAL_MAX_ROWS = 300;
export const TERMINAL_INPUT_BYTES = 4_096;

const inGrid = (value: number, max: number) =>
  Number.isInteger(value) && value >= 1 && value <= max;

function validateDimensions(columns: number, rows: number): void {
  if (
    !inGrid(columns, TERMINAL_MAX_COLUMNS) ||
    !inGrid(rows, TERMINAL_MAX_ROWS)
  )
    throw new Error("Invalid terminal dimensions");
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

export function terminalErrorCode(error: unknown): unknown {
  return (error as { code?: unknown } | null)?.code;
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
  return ERROR_LABELS[String(terminalErrorCode(error))] ?? "Terminal failed.";
}

const handlePattern = /^[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12}$/u;
const decimalPattern = /^(0|[1-9]\d{0,19})$/u;
const base64Pattern =
  /^(?:[A-Za-z\d+/]{4})*(?:[A-Za-z\d+/]{2}==|[A-Za-z\d+/]{3}=)?$/u;

function record(value: unknown): Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new Error("Invalid response");
  }
  return value as Record<string, unknown>;
}

function decimal(value: unknown): string {
  if (typeof value !== "string" || !decimalPattern.test(value)) {
    throw new Error("Invalid cursor");
  }
  return value;
}

function validHandle(handle: UserTerminalHandle): void {
  if (
    !handlePattern.test(handle.sessionId) ||
    decimal(handle.revision) === "0"
  ) {
    throw new Error("Invalid handle");
  }
}

function sendHandle<T>(
  command: string,
  scope: UserTerminalScope,
  handle: UserTerminalHandle,
  extra?: Record<string, unknown>,
) {
  validHandle(handle);
  return invokeNative<T>(command, {
    request: Object.assign(
      {
        scope,
        handle: { sessionId: handle.sessionId, revision: handle.revision },
      },
      extra,
    ),
  });
}

export async function createUserTerminal(
  scope: UserTerminalScope,
  columns: number,
  rows: number,
): Promise<UserTerminalSession> {
  validateDimensions(columns, rows);
  const response = record(
    await invokeNative<unknown>("terminal_create", {
      request: { scope, columns, rows },
    }),
  );
  const session: UserTerminalSession = {
    sessionId: String(response.sessionId ?? ""),
    revision: decimal(response.revision),
    shellPath: String(response.shellPath ?? ""),
  };
  validHandle(session);
  if (!session.shellPath || session.shellPath.length > 32_767) {
    throw new Error("Invalid shell");
  }
  return session;
}

export async function writeUserTerminal(
  scope: UserTerminalScope,
  handle: UserTerminalHandle,
  text: string,
): Promise<void> {
  if (!text || utf8ByteLength(text) > TERMINAL_INPUT_BYTES) {
    throw new Error("Input > 4096 bytes");
  }
  await sendHandle<void>("terminal_write", scope, handle, { text });
}

export async function resizeUserTerminal(
  scope: UserTerminalScope,
  handle: UserTerminalHandle,
  columns: number,
  rows: number,
): Promise<void> {
  validateDimensions(columns, rows);
  await sendHandle<void>("terminal_resize", scope, handle, { columns, rows });
}

export async function readUserTerminal(
  scope: UserTerminalScope,
  handle: UserTerminalHandle,
  cursor: string,
): Promise<UserTerminalPage> {
  decimal(cursor);
  const response = record(
    await sendHandle<unknown>("terminal_read", scope, handle, { cursor }),
  );
  const encoded = response.bytesBase64;
  if (
    typeof encoded !== "string" ||
    encoded.length > 64_000 ||
    !base64Pattern.test(encoded) ||
    typeof response.truncated !== "boolean"
  ) {
    throw new Error("Invalid terminal output page");
  }
  // The validated base64 is at most 64,000 characters: at most 48,000 bytes.
  return {
    bytes: Uint8Array.from(atob(encoded), (character) =>
      character.charCodeAt(0),
    ),
    nextCursor: decimal(response.nextCursor),
    truncated: response.truncated,
  };
}

export async function closeUserTerminal(
  scope: UserTerminalScope,
  handle: UserTerminalHandle,
): Promise<void> {
  await sendHandle<void>("terminal_close", scope, handle);
}

import type { AcpUsageRequest } from "../domain/acpUsage";
import { AcpDesktopError, invokeAcp } from "./acpDesktopCommand";
import { isRecord } from "./acpDesktopGuards";

/** Rust `READ_BYTES`: one read answers at most this many bytes. */
const READ_BYTES = 64 * 1024;

/**
 * One read of a background task's output: `text` covers bytes `start` up to
 * `next`, the cursor for the following read; `dropped` bytes before `start`
 * fell out of the task's bounded window.
 */
export interface BackgroundOutputChunk {
  text: string;
  start: number;
  next: number;
  dropped: number;
  size: number;
}

const offset = (value: unknown) =>
  typeof value === "number" && Number.isSafeInteger(value) && value >= 0
    ? value
    : null;

export function decodeBackgroundOutput(
  value: unknown,
): BackgroundOutputChunk | null {
  if (!isRecord(value) || typeof value.text !== "string") return null;
  const [start, next, dropped, size] = [
    offset(value.start),
    offset(value.next),
    offset(value.dropped),
    offset(value.size),
  ];
  if (start === null || next === null || dropped === null || size === null)
    return null;
  // A replacement character can stand for up to three cut bytes.
  if (next < start || next > size || value.text.length > READ_BYTES * 3)
    return null;
  return { text: value.text, start, next, dropped, size };
}

/** Reads `taskId`'s output from `cursor` for the current runtime. */
export async function readBackgroundTaskOutput(
  runtime: AcpUsageRequest,
  taskId: string,
  cursor: number,
): Promise<BackgroundOutputChunk> {
  const decoded = decodeBackgroundOutput(
    await invokeAcp("get_background_task_output", { runtime, taskId, cursor }),
  );
  if (!decoded)
    throw new AcpDesktopError({
      kind: "internal",
      message: "Background task output returned an invalid bounded response.",
    });
  return decoded;
}

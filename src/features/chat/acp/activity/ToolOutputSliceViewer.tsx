import { useCallback, useEffect, useState } from "react";
import "./ToolOutputSliceViewer.css";
import {
  AcpDesktopError,
  invokeAcp,
} from "../../../../services/acpDesktopCommand";
import { isRecord } from "../../../../services/acpDesktopGuards";
import type { ToolOutputSpillTarget } from "./toolCommandContent";

const SLICE_PAGE_BYTES = 128 * 1024;
const MAX_SLICE_BYTES = 256 * 1024;
const MAX_RENDERED_CHARS = 1024 * 1024;

export interface ToolOutputSliceChunk {
  text: string;
  start: number;
  next: number;
  dropped: number;
  size: number;
}

export function decodeToolOutputSlice(
  value: unknown,
): ToolOutputSliceChunk | null {
  if (!isRecord(value) || typeof value.text !== "string") return null;
  const nums = [value.start, value.next, value.dropped, value.size];
  if (
    !nums.every(
      (n): n is number =>
        typeof n === "number" && Number.isSafeInteger(n) && n >= 0,
    )
  ) {
    return null;
  }
  const [start, next, dropped, size] = nums;
  if (next < start || next > size || value.text.length > MAX_SLICE_BYTES * 3) {
    return null;
  }
  return { text: value.text, start, next, dropped, size };
}

export async function readToolOutputSlice(
  target: ToolOutputSpillTarget,
  cursor: number,
  maxBytes = SLICE_PAGE_BYTES,
): Promise<ToolOutputSliceChunk> {
  const decoded = decodeToolOutputSlice(
    await invokeAcp("get_acp_tool_output_slice", {
      projectId: target.projectId,
      chatId: target.chatId,
      sessionId: target.sessionId,
      itemId: target.itemId,
      digest: target.digest,
      cursor,
      maxBytes,
    }),
  );
  if (!decoded) {
    throw new AcpDesktopError({
      kind: "internal",
      message: "Tool output slice returned an invalid bounded response.",
    });
  }
  return decoded;
}

function formatByteSize(bytes: number): string {
  if (bytes >= 1_048_576) return `${(bytes / 1_048_576).toFixed(1)} MB`;
  if (bytes >= 1_024) return `${(bytes / 1_024).toFixed(1)} KB`;
  return `${bytes} B`;
}

interface SliceWindowState {
  text: string;
  windowStart: number;
  nextCursor: number;
  totalBytes: number;
  loading: boolean;
  unavailable: boolean;
  error: string | null;
}

export function ToolOutputSliceViewer({
  target,
  onCollapse,
}: {
  target: ToolOutputSpillTarget;
  onCollapse: () => void;
}) {
  const { projectId, chatId, sessionId, itemId, digest, totalBytes } = target;
  const [state, setState] = useState<SliceWindowState>({
    text: "",
    windowStart: 0,
    nextCursor: 0,
    totalBytes,
    loading: true,
    unavailable: false,
    error: null,
  });

  const loadSlice = useCallback(
    async (cursor: number, append: boolean, isCancelled: () => boolean) => {
      setState((prev) => ({
        ...prev,
        loading: true,
        error: null,
        unavailable: false,
      }));
      try {
        const chunk = await readToolOutputSlice(
          {
            projectId,
            chatId,
            sessionId,
            itemId,
            digest,
            totalBytes,
            lines: 0,
          },
          cursor,
          SLICE_PAGE_BYTES,
        );
        if (isCancelled()) return;
        setState((prev) => {
          let nextText = append ? prev.text + chunk.text : chunk.text;
          let windowStart = append ? prev.windowStart : chunk.start;
          if (nextText.length > MAX_RENDERED_CHARS) {
            const trim = nextText.length - MAX_RENDERED_CHARS;
            nextText = nextText.slice(trim);
            windowStart = Math.max(
              windowStart,
              chunk.next - MAX_RENDERED_CHARS,
            );
          }
          return {
            text: nextText,
            windowStart,
            nextCursor: chunk.next,
            totalBytes: chunk.size,
            loading: false,
            unavailable: false,
            error: null,
          };
        });
      } catch (err) {
        if (isCancelled()) return;
        const unavailable =
          err instanceof AcpDesktopError && err.failure.kind === "unavailable";
        setState((prev) => ({
          ...prev,
          loading: false,
          unavailable,
          error: unavailable
            ? null
            : err instanceof Error
              ? err.message
              : "Could not load full output.",
        }));
      }
    },
    [projectId, chatId, sessionId, itemId, digest, totalBytes],
  );

  useEffect(() => {
    let cancelled = false;
    void loadSlice(0, false, () => cancelled);
    return () => {
      cancelled = true;
    };
  }, [loadSlice]);

  const hasMore =
    !state.loading &&
    !state.unavailable &&
    !state.error &&
    state.nextCursor < state.totalBytes;

  return (
    <div
      className="acp-tool-slice-viewer"
      role="region"
      aria-label="Full tool output"
    >
      <div className="acp-tool-slice-viewer__bar">
        <span className="acp-tool-slice-viewer__meta">
          {state.unavailable
            ? "Full output no longer available"
            : state.loading && state.nextCursor === 0
              ? "Loading full output…"
              : `Showing ${formatByteSize(state.windowStart)} – ${formatByteSize(state.nextCursor)} of ${formatByteSize(state.totalBytes)}`}
        </span>
        <div className="acp-tool-slice-viewer__actions">
          {hasMore ? (
            <button
              type="button"
              className="acp-tool-slice-viewer__btn"
              onClick={() =>
                void loadSlice(state.nextCursor, true, () => false)
              }
            >
              Load next slice
            </button>
          ) : null}
          {state.error ? (
            <button
              type="button"
              className="acp-tool-slice-viewer__btn"
              onClick={() =>
                void loadSlice(
                  state.nextCursor,
                  state.nextCursor > 0,
                  () => false,
                )
              }
            >
              Retry
            </button>
          ) : null}
          <button
            type="button"
            className="acp-tool-slice-viewer__btn"
            onClick={onCollapse}
          >
            Collapse
          </button>
        </div>
      </div>
      {state.error ? (
        <p className="acp-tool-slice-viewer__status" role="alert">
          {state.error}
        </p>
      ) : null}
      {state.text ? (
        <pre
          className="acp-tool-command acp-tool-command--output acp-tool-slice-viewer__pre"
          aria-label="Full output slice"
          tabIndex={0}
        >
          {state.text}
        </pre>
      ) : null}
    </div>
  );
}

export default ToolOutputSliceViewer;

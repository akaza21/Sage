import { useEffect, useRef, useState } from "react";
import { useStore } from "zustand";
import { useWorkbenchStore } from "../app/store";
import { acpProjectionStoreFor } from "../app/acpProjectionRegistry";
import { decodeSessionSurface } from "../services/acpSessionSurface";
import { readBackgroundTaskOutput } from "../services/acpBackgroundTaskOutput";
import { useUsageRequest } from "../features/chat/acp/useUsageRequest";

/** Characters the view keeps; older output scrolls out of it. */
const KEPT_CHARS = 256 * 1024;
/** How often a running task's output is read again. */
export const OUTPUT_POLL_MS = 1_500;

type Shown = {
  text: string;
  /** Bytes the window or the view dropped before `text`. */
  dropped: number;
  waiting: boolean;
};

/**
 * One background task's output, read from its harness's report in bounded
 * increments: again every OUTPUT_POLL_MS while the task runs or output is
 * still unread, then never again.
 */
export function BackgroundTaskOutput({
  chatId,
  taskId,
}: {
  chatId: string;
  taskId: string;
}) {
  const page = useStore(acpProjectionStoreFor(chatId), (state) => state.page);
  const generation = useWorkbenchStore((state) => state.nativeTransitionEpoch);
  const readable =
    page?.sessions.find(({ id }) => id === page.currentSessionId)?.capabilities
      ?.backgroundTaskOutputRead === true;
  const request = useUsageRequest(page, generation, readable);
  // A Codex terminal is listed only while it runs; a Claude Code task says.
  const activity = decodeSessionSurface(page?.sessionSurface)?.activities.find(
    ({ key }) => key === taskId,
  );
  const running = activity ? activity.state === "running" : true;
  const runningRef = useRef(running);
  useEffect(() => {
    runningRef.current = running;
  }, [running]);
  const [shown, setShown] = useState<Shown>({
    text: "",
    dropped: 0,
    waiting: false,
  });
  useEffect(() => {
    setShown({ text: "", dropped: 0, waiting: false });
    if (!request) return;
    let cursor = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let live = true;
    const read = () => {
      readBackgroundTaskOutput(request, taskId, cursor).then(
        (chunk) => {
          if (!live) return;
          cursor = chunk.next;
          setShown((before) => {
            const text = before.text + chunk.text;
            const cut = Math.max(0, text.length - KEPT_CHARS);
            return {
              text: text.slice(cut),
              dropped: before.dropped + chunk.dropped + cut,
              waiting: false,
            };
          });
          if (runningRef.current || chunk.next < chunk.size)
            timer = setTimeout(read, OUTPUT_POLL_MS);
        },
        () => {
          if (!live) return;
          // Claude Code names its output file when the task ends.
          setShown((before) => ({ ...before, waiting: true }));
          if (runningRef.current) timer = setTimeout(read, OUTPUT_POLL_MS);
        },
      );
    };
    read();
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [request, taskId]);
  if (!request) return <p role="status">Not available for this harness yet.</p>;
  return (
    <div className="agent-pane-view__output">
      {shown.dropped > 0 ? (
        <p role="note">Earlier output not shown ({shown.dropped} bytes).</p>
      ) : null}
      {shown.text ? (
        <pre aria-label="Task output">{shown.text}</pre>
      ) : (
        <p role="status">
          {shown.waiting
            ? running
              ? "Output shows when the task finishes."
              : "No output was reported for this task."
            : running
              ? "Waiting for output…"
              : "No output."}
        </p>
      )}
    </div>
  );
}

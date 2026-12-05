import { useEffect, useRef, useState } from "react";
import { useStore } from "zustand";
import { useWorkbenchStore } from "../app/store";
import { acpProjectionStoreFor } from "../app/acpProjectionRegistry";
import { readBackgroundTaskOutput } from "../services/acpBackgroundTaskOutput";
import { controlAcpSession } from "../services/acpSessionSurface";
import { useUsageRequest } from "../features/chat/acp/useUsageRequest";
import { useAgentPaneViews } from "./agentPaneViews";

/** Characters the view keeps; older output scrolls out of it. */
const KEPT_CHARS = 256 * 1024;
/** How often a running task's output is read again. */
export const OUTPUT_POLL_MS = 1_500;

type Activity = {
  key?: string;
  label?: string;
  progress?: string | null;
  state?: string;
  stoppable?: boolean;
};

type Shown = {
  key: string;
  text: string;
  /** Bytes the window or the view dropped before `text`. */
  dropped: number;
  waiting: boolean;
};

const emptyShown = (key: string): Shown => ({
  key,
  text: "",
  dropped: 0,
  waiting: false,
});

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
  const paneTitle = useAgentPaneViews(
    (s) =>
      s.views.find((v) => v.chatId === chatId && v.source === taskId)?.title,
  );
  const generation = useWorkbenchStore((state) => state.nativeTransitionEpoch);
  const readable = !!page?.sessions.find(
    ({ id }) => id === page.currentSessionId,
  )?.capabilities?.backgroundTaskOutputRead;
  const request = useUsageRequest(page, generation, readable);
  // A Codex terminal is listed only while it runs; a Claude Code task says.
  const activity = (
    page?.sessionSurface as { activities?: readonly Activity[] } | undefined
  )?.activities?.find((entry) => entry?.key === taskId);
  const taskState = activity?.state ?? "running";
  const running = taskState === "running";
  const stateLabel =
    { completed: "Done", failed: "Failed", cancelled: "Stopped" }[taskState] ??
    "Running";
  const title = activity?.label || paneTitle || "Background task";
  const runningRef = useRef(running);
  useEffect(() => {
    runningRef.current = running;
  }, [running]);
  const scopeKey = `${request?.sessionId}\0${request?.runtimeEpoch}\0${taskId}`;
  const [shown, setShown] = useState<Shown>(() => emptyShown(scopeKey));
  const [action, setAction] = useState<"Copied" | "Stop" | null>(null);
  useEffect(() => {
    if (action !== "Copied") return;
    const timer = setTimeout(setAction, OUTPUT_POLL_MS, null);
    return () => clearTimeout(timer);
  }, [action]);
  useEffect(() => {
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
            const base =
              before.key === scopeKey ? before : emptyShown(scopeKey);
            const text = base.text + chunk.text;
            const cut = text.length > KEPT_CHARS ? text.length - KEPT_CHARS : 0;
            return {
              key: scopeKey,
              text: text.slice(cut),
              dropped: base.dropped + chunk.dropped + cut,
              waiting: false,
            };
          });
          if (runningRef.current || chunk.next < chunk.size)
            timer = setTimeout(read, OUTPUT_POLL_MS);
        },
        () => {
          if (!live) return;
          // Claude Code names its output file when the task ends.
          setShown((before) => ({
            ...(before.key === scopeKey ? before : emptyShown(scopeKey)),
            waiting: true,
          }));
          if (runningRef.current) timer = setTimeout(read, OUTPUT_POLL_MS);
        },
      );
    };
    read();
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [request, scopeKey, taskId]);
  if (!request) return <p role="status">Not available for this harness yet.</p>;
  const current = shown.key === scopeKey ? shown : emptyShown(scopeKey);
  return (
    <div className="agent-pane-view__output">
      <header>
        <h2>{title}</h2>
        <span data-state={taskState}>{stateLabel}</span>
        <div>
          <button
            type="button"
            aria-label="Copy output"
            disabled={!current.text}
            onClick={() =>
              navigator.clipboard?.writeText(current.text).then(
                () => setAction("Copied"),
                () => 0,
              )
            }
          >
            {action === "Copied" ? action : "Copy"}
          </button>
          {activity?.stoppable && running && (
            <button
              type="button"
              disabled={action === "Stop"}
              onClick={() => {
                setAction("Stop");
                void controlAcpSession({
                  ...request,
                  control: { kind: "stopActivity", activityKey: taskId },
                })
                  .catch(() => undefined)
                  .finally(() => setAction(null));
              }}
            >
              Stop
            </button>
          )}
        </div>
        {activity?.progress && <p>{activity.progress}</p>}
      </header>
      {current.dropped > 0 && (
        <p role="note">Earlier output not shown ({current.dropped} bytes).</p>
      )}
      {current.text ? (
        <pre aria-label="Task output">{current.text}</pre>
      ) : (
        <p role="status">
          {current.waiting
            ? running
              ? "Output shows when the task finishes."
              : "No output was reported."
            : running
              ? "Waiting for output…"
              : "No output."}
        </p>
      )}
    </div>
  );
}

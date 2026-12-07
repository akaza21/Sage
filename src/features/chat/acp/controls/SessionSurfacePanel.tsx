import { useState } from "react";
import { useStore } from "zustand";
import { acpProjectionStoreFor } from "../../../../app/acp/acpProjectionRegistry";
import { openBackgroundTaskView } from "../../../../shared/state/agentPaneViewOpen";
import { decodeSessionSurface } from "../../../../services/acpSessionSurface";
import {
  FileRewindPreview,
  useFileRewindPreview,
} from "../../conversation/FileRewindPreview";
import "./session-surface.css";
import { useSessionControl } from "./useSessionControl";

const STATE_LABEL = {
  running: "Running",
  completed: "Done",
  failed: "Failed",
  cancelled: "Stopped",
} as const;

// `backgroundTask` is the protocol's kind for a harness process that
// outlives its turn. Overview's BackgroundProcesses also includes stoppable
// running subagents so users can stop them from one place, while the inline
// transcript SessionSurfacePanel lists only true backgroundTask processes so
// subagents are never duplicated right below CollaborationItem.
const backgroundTasks = (surface: unknown, includeSubagents = true) =>
  decodeSessionSurface(surface)?.activities.filter(
    ({ kind, state, stoppable }) =>
      kind === "backgroundTask" ||
      (includeSubagents &&
        kind === "subagent" &&
        state === "running" &&
        stoppable),
  ) ?? [];

function SessionStatus({
  status,
}: {
  status: ReturnType<typeof useSessionControl>["status"];
}) {
  return status.kind === "done" || status.kind === "failed" ? (
    <p
      className="acp-session-surface__notice"
      data-level={status.kind === "failed" ? "error" : undefined}
      role="status"
    >
      {status.message}
    </p>
  ) : null;
}

const MAX_COLLAPSED_BG_TASKS = 4;

/** The session's background processes, with Stop where the harness offers it. */
export function BackgroundProcesses({
  surface,
  chatId,
  includeSubagents = true,
}: {
  surface: unknown;
  chatId: string;
  includeSubagents?: boolean;
}) {
  const { status, run } = useSessionControl(chatId || undefined);
  const [showAll, setShowAll] = useState(false);
  const tasks = backgroundTasks(surface, includeSubagents);
  // Only a harness whose task output Sage can read gets an Output view.
  const readable = useStore(acpProjectionStoreFor(chatId), ({ page }) =>
    page?.sessions.some(
      ({ id, capabilities }) =>
        id === page.currentSessionId &&
        capabilities?.backgroundTaskOutputRead === true,
    ),
  );
  if (!tasks.length) return <p>No background processes reported.</p>;
  const visible =
    showAll || tasks.length <= MAX_COLLAPSED_BG_TASKS
      ? tasks
      : tasks.slice(0, MAX_COLLAPSED_BG_TASKS);
  return (
    <>
      <ul
        className="acp-session-surface__activities"
        aria-label="Background tasks"
      >
        {visible.map((activity) => {
          const title =
            activity.kind === "subagent"
              ? `Subagent: ${activity.label}`
              : activity.label;
          return (
            <li key={activity.key} data-state={activity.state}>
              <div className="acp-ss-main">
                <i className="acp-ss-ico" aria-hidden="true" />
                <div className="acp-ss-copy">
                  <span title={title}>{title}</span>
                  {activity.progress ? (
                    <span title={activity.progress}>{activity.progress}</span>
                  ) : null}
                </div>
              </div>
              <div className="acp-ss-acts">
                <span className="acp-ss-tag">
                  {STATE_LABEL[activity.state]}
                </span>
                {readable && activity.kind === "backgroundTask" ? (
                  <button
                    type="button"
                    aria-label={`Show output of ${activity.label}`}
                    onClick={() =>
                      openBackgroundTaskView(
                        chatId,
                        activity.key,
                        activity.label,
                      )
                    }
                  >
                    Output
                  </button>
                ) : null}
                {activity.stoppable && activity.state === "running" ? (
                  <button
                    type="button"
                    disabled={status.kind === "pending"}
                    onClick={() =>
                      void run(
                        { kind: "stopActivity", activityKey: activity.key },
                        `Stopping ${activity.label}`,
                      )
                    }
                  >
                    Stop
                  </button>
                ) : null}
              </div>
            </li>
          );
        })}
      </ul>
      {tasks.length > MAX_COLLAPSED_BG_TASKS ? (
        <button
          type="button"
          className="acp-ss-see-all"
          onClick={() => setShowAll((prev) => !prev)}
        >
          {showAll ? "Show less" : "See all"}
        </button>
      ) : null}
      <SessionStatus status={status} />
    </>
  );
}

export function SessionSurfacePanel({
  surface,
  chatId,
  hideUndo = false,
}: {
  surface: unknown;
  chatId: string;
  hideUndo?: boolean;
}) {
  const { status, run } = useSessionControl(chatId || undefined);
  const [confirming, setConfirming] = useState(false);
  // Each confirm asks the native side again for what the undo would restore.
  const [asked, setAsked] = useState(0);
  const decoded = decodeSessionSurface(surface);
  const tasks = backgroundTasks(surface, false);
  const keepsFiles = decoded?.undoKeepsFiles === true;
  const undoTurn = hideUndo ? undefined : decoded?.undoTurn;
  // Only a session whose rewinds preview files is asked for one; any other
  // undoes as its harness offers.
  const previews = decoded?.undoPreviewsFiles;
  const found = useFileRewindPreview(
    chatId,
    confirming && previews ? undoTurn : null,
    asked,
  );
  // Files restore only once the preview lists nothing they would keep; a
  // failed check or a changed file leaves the conversation-only undo.
  const held =
    confirming &&
    previews &&
    !(typeof found === "object" && (!!found?.caveat || !found?.fileCount));
  const undo = (keepFiles?: true) => {
    setConfirming(false);
    void run(
      { kind: "undoTurn", turnId: undoTurn!, ...(keepFiles && { keepFiles }) },
      keepsFiles || keepFiles
        ? "Last turn removed; files unchanged"
        : "Changes undone",
    );
  };
  if (!tasks.length && !undoTurn) return null;
  return (
    <section className="acp-session-surface" aria-label="Session activity">
      {tasks.length ? (
        <BackgroundProcesses
          surface={surface}
          chatId={chatId}
          includeSubagents={false}
        />
      ) : null}
      {undoTurn ? (
        <div
          className="acp-session-surface__undo-group"
          onBlur={(event) => {
            if (!event.currentTarget.contains(event.relatedTarget))
              setConfirming(false);
          }}
        >
          <button
            type="button"
            className="acp-session-surface__undo"
            disabled={status.kind === "pending"}
            // Not `disabled`: that would drop focus and end the confirm.
            aria-disabled={held || undefined}
            title={
              keepsFiles
                ? "Remove the last turn from the chat; files stay as they are"
                : "Remove the last turn from the chat and restore the files it changed"
            }
            onClick={() => {
              if (!confirming) {
                setAsked((count) => count + 1);
                return setConfirming(true);
              }
              if (!held) undo();
            }}
          >
            {confirming ? "Confirm undo" : "Undo last turn"}
          </button>
          {confirming ? (
            <div className="acp-session-surface__preview">
              <FileRewindPreview found={found} />
              {held && found !== undefined ? (
                <button
                  type="button"
                  className="acp-session-surface__undo"
                  onClick={() => undo(true)}
                >
                  Undo conversation only; files stay
                </button>
              ) : null}
            </div>
          ) : null}
        </div>
      ) : null}
      <SessionStatus status={status} />
    </section>
  );
}

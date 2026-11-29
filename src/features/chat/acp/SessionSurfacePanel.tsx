import { useId, useRef, useState } from "react";
import { useStore } from "zustand";
import { acpProjectionStoreFor } from "../../../app/acpProjectionRegistry";
import { openBackgroundTaskView } from "../../../workbench/agentPaneViewOpen";
import { decodeSessionSurface } from "../../../services/acpSessionSurface";
import { lucideIcon } from "../../../ui/leanIconCore";
import { MenuPopover } from "../../../ui/MenuPopover";
import { isSideChatId } from "../../../workbench/sideChatState";
import { AnswerActionButton } from "../AnswerActions";
import { FileRewindPreview, useFileRewindPreview } from "../FileRewindPreview";
import "./session-surface.css";
import { useSessionControl } from "./useSessionControl";

const Undo2 = lucideIcon("undo-2", [
  "M9 14 4 9l5-5",
  "M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5a5.5 5.5 0 0 1-5.5 5.5H11",
]);

const STATE_LABEL = {
  running: "Running",
  completed: "Done",
  failed: "Failed",
  cancelled: "Stopped",
} as const;

// `backgroundTask` is the protocol's kind for a harness process that
// outlives its turn. A running background subagent joins them while it can be
// stopped; Subagents lists it too, without a Stop. Hooks, retries and
// compaction show in their Turn instead.
const backgroundTasks = (surface: unknown) =>
  decodeSessionSurface(surface)?.activities.filter(
    ({ kind, state, stoppable }) =>
      kind === "backgroundTask" ||
      (kind === "subagent" && state === "running" && stoppable),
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

/** The session's background processes, with Stop where the harness offers it. */
export function BackgroundProcesses({
  surface,
  chatId,
}: {
  surface: unknown;
  chatId: string;
}) {
  const { status, run } = useSessionControl(chatId || undefined);
  const tasks = backgroundTasks(surface);
  // Only a harness whose task output Sage can read gets an Output view.
  const readable = useStore(acpProjectionStoreFor(chatId), ({ page }) =>
    page?.sessions.some(
      ({ id, capabilities }) =>
        id === page.currentSessionId &&
        capabilities?.backgroundTaskOutputRead === true,
    ),
  );
  if (!tasks.length) return <p>No background processes reported.</p>;
  return (
    <>
      <ul className="acp-session-surface__activities">
        {tasks.map((activity) => (
          <li key={activity.key} data-state={activity.state}>
            <span className="acp-session-surface__label">
              {activity.kind === "subagent"
                ? `Subagent: ${activity.label}`
                : activity.label}
            </span>
            {activity.progress ? (
              <span className="acp-session-surface__progress">
                {activity.progress}
              </span>
            ) : null}
            <span className="acp-session-surface__state">
              {STATE_LABEL[activity.state]}
            </span>
            {readable && activity.kind === "backgroundTask" ? (
              <button
                type="button"
                aria-label={`Show output of ${activity.label}`}
                onClick={() =>
                  openBackgroundTaskView(chatId, activity.key, activity.label)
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
          </li>
        ))}
      </ul>
      <SessionStatus status={status} />
    </>
  );
}

/** Compact inline "Undo last turn" icon button placed between Copy and Retry. */
export function InlineUndoTurnAction({
  surface,
  chatId,
}: {
  surface: unknown;
  chatId: string;
}) {
  const { status, run } = useSessionControl(chatId || undefined);
  const [confirming, setConfirming] = useState(false);
  const [asked, setAsked] = useState(0);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuId = useId();
  const decoded = decodeSessionSurface(surface);
  const undoTurn = decoded?.undoTurn;
  const keepsFiles = decoded?.undoKeepsFiles === true;
  const previews = decoded?.undoPreviewsFiles;
  const found = useFileRewindPreview(
    chatId,
    confirming && previews ? undoTurn : null,
    asked,
  );
  const held =
    confirming &&
    previews &&
    !(typeof found === "object" && (!!found?.caveat || !found?.fileCount));
  if (!undoTurn) return null;
  const undo = (keepFiles?: true) => {
    setConfirming(false);
    void run(
      { kind: "undoTurn", turnId: undoTurn, ...(keepFiles && { keepFiles }) },
      keepsFiles || keepFiles
        ? "Last turn removed; files unchanged"
        : "Changes undone",
    );
  };
  return (
    <>
      <AnswerActionButton
        ref={triggerRef}
        label="Undo last turn"
        disabled={status.kind === "pending"}
        aria-haspopup="dialog"
        aria-expanded={confirming}
        aria-controls={confirming ? menuId : undefined}
        onClick={() => {
          setAsked((count) => count + 1);
          setConfirming((open) => !open);
        }}
      >
        <Undo2 size={14} aria-hidden="true" />
      </AnswerActionButton>
      {confirming ? (
        <MenuPopover
          id={menuId}
          open
          role="dialog"
          ariaLabel="Undo last turn"
          placement="above-start"
          triggerRef={triggerRef}
          onDismiss={() => setConfirming(false)}
          className="answer-more-menu"
        >
          <div className="acp-session-surface__preview">
            <FileRewindPreview found={found} />
            <button
              type="button"
              className="acp-session-surface__undo"
              disabled={status.kind === "pending"}
              aria-disabled={held || undefined}
              onClick={() => {
                if (!held) undo();
              }}
            >
              Confirm undo
            </button>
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
        </MenuPopover>
      ) : null}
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
  const [listed, setListed] = useState(false);
  const decoded = decodeSessionSurface(surface);
  const tasks = backgroundTasks(surface);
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
  const running = tasks.filter(({ state }) => state === "running").length;
  // The task chat's header lists them under its resources; a side chat
  // has no such header, so its list opens here.
  const resources = () =>
    isSideChatId(chatId)
      ? null
      : document.querySelector<HTMLButtonElement>(
          'button[aria-label="Overview"]',
        );
  return (
    <section className="acp-session-surface" aria-label="Session activity">
      {tasks.length ? (
        <button
          type="button"
          className="acp-session-surface__summary"
          {...(resources()
            ? { "aria-haspopup": "dialog" as const }
            : { "aria-expanded": listed })}
          onClick={() => {
            const trigger = resources();
            if (!trigger) setListed((open) => !open);
            else if (trigger.getAttribute("aria-expanded") !== "true")
              trigger.click();
          }}
        >
          {`${tasks.length} background ${tasks.length === 1 ? "task" : "tasks"}${running ? ` · ${running} running` : ""}`}
        </button>
      ) : null}
      {listed && tasks.length ? (
        <BackgroundProcesses surface={surface} chatId={chatId} />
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

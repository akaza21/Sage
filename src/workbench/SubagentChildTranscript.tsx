import type { AcpItem } from "../domain/acp";
import { ItemView } from "../features/chat/acp/TurnActivityItem";
import { AnswerActions } from "../features/chat/AnswerActions";
import type { ChildTranscript } from "../services/acpChildTranscript";
import {
  Check,
  ChevronDown,
  ChevronRight,
  Circle,
  CircleX,
  LoaderCircle,
} from "../ui/leanIcons";
import { childActivityLabel } from "./SubagentResourceRows";

export const MAX_VISIBLE_CHILD_ITEMS = 256;

export type ChildRead = Extract<ChildTranscript, { turns: unknown }>;
export type SubagentReadValue = ChildTranscript | "error" | "loading";

export function childRows(read: ChildRead | undefined) {
  const seen = new Set<string>();
  const rows: AcpItem[] = [];
  for (const [turnIndex, childTurn] of (read?.turns ?? []).entries())
    for (const [index, child] of childTurn.items.entries()) {
      const prompt =
        turnIndex === 0 &&
        index === 0 &&
        child.kind === "text" &&
        child.payload.role === "user";
      if (prompt || seen.has(child.id)) continue;
      seen.add(child.id);
      rows.push(child);
    }
  return rows;
}

const COLLAPSIBLE_WORK_KINDS = new Set<AcpItem["kind"]>([
  "toolCall",
  "thoughtSummary",
  "plan",
  "collaboration",
]);

function splitWorkAndAnswer(visible: readonly AcpItem[], settled: boolean) {
  let finalAnswerIndex = -1;
  for (let i = visible.length - 1; i >= 0; i -= 1) {
    const candidate = visible[i];
    if (
      candidate.kind === "text" &&
      candidate.payload.role === "assistant" &&
      candidate.payload.text.trim().length > 0
    ) {
      finalAnswerIndex = i;
      break;
    }
  }
  const hasCollapsibleWork =
    finalAnswerIndex > 0 &&
    settled &&
    visible
      .slice(0, finalAnswerIndex)
      .some((entry) => COLLAPSIBLE_WORK_KINDS.has(entry.kind));
  if (!hasCollapsibleWork) {
    return {
      workItems: [] as AcpItem[],
      remainderItems: visible,
    };
  }
  const workItems: AcpItem[] = [];
  const remainderItems: AcpItem[] = [];
  for (const [index, entry] of visible.entries()) {
    if (index < finalAnswerIndex && COLLAPSIBLE_WORK_KINDS.has(entry.kind)) {
      workItems.push(entry);
    } else {
      remainderItems.push(entry);
    }
  }
  return { workItems, remainderItems };
}

function CapturedActivityIcon({
  lifecycle,
}: {
  lifecycle: AcpItem["lifecycle"];
}) {
  if (lifecycle === "streaming" || lifecycle === "started") {
    return (
      <LoaderCircle
        size={13}
        className="subagent-surface__activity-spinner"
        aria-hidden="true"
      />
    );
  }
  if (lifecycle === "completed") return <Check size={13} aria-hidden="true" />;
  if (lifecycle === "failed" || lifecycle === "cancelled")
    return <CircleX size={13} aria-hidden="true" />;
  return <Circle size={13} aria-hidden="true" />;
}

const TRANSCRIPT_ERROR_MESSAGES = {
  tooLarge: "Child transcript is too large to display.",
  stale:
    "Child transcript read is stale. Reopen this view after the chat updates.",
  rejected: "Child transcript read was rejected. No transcript was loaded.",
  recoveryRequired: "Child transcript read needs recovery. Reload the session.",
  unavailable: "Child transcript is unavailable. Try reopening this view.",
} as const;

export function SubagentReadableTranscript({
  state,
  rows,
  visible,
  settled,
  duration,
  live,
  workExpanded,
  onToggleWork,
}: {
  state: SubagentReadValue;
  rows: readonly AcpItem[];
  visible: readonly AcpItem[];
  settled: boolean;
  duration: string | null;
  live: boolean;
  workExpanded: boolean;
  onToggleWork: () => void;
}) {
  const { workItems, remainderItems } = splitWorkAndAnswer(visible, settled);
  const last =
    settled && !isRetentionLimited(state) && rows.length === visible.length
      ? rows.at(-1)
      : undefined;
  const answer =
    last?.kind === "text" && last.payload.role === "assistant"
      ? last.payload.text
      : "";
  const effectiveExpanded =
    workItems.length > 0 && remainderItems.length === 0 ? true : workExpanded;

  return (
    <div className="subagent-surface__transcript" aria-live="polite">
      {state === "loading" ? <p>Loading child transcript…</p> : null}
      {state === "error" ? (
        <p>Child transcript is unavailable. Try reopening this view.</p>
      ) : null}
      {typeof state === "object" && !("turns" in state) ? (
        <p>{TRANSCRIPT_ERROR_MESSAGES[state.kind]}</p>
      ) : null}
      {typeof state === "object" && "turns" in state ? (
        <>
          {state.kind === "fromEarlierSession" ? (
            <p>From an earlier session</p>
          ) : null}
          {state.retentionLimited ? (
            <p>Some later child activity was not retained.</p>
          ) : null}
          {rows.length > visible.length ? (
            <p>
              Showing the first {MAX_VISIBLE_CHILD_ITEMS} retained child items.
            </p>
          ) : null}
          {visible.length === 0 ? (
            <p>No child activity was captured.</p>
          ) : (
            <>
              {workItems.length > 0 ? (
                <div className="chat-transcript-work subagent-surface__work">
                  <button
                    type="button"
                    className={`chat-transcript-work__toggle subagent-surface__duration${live ? " acp-live-shimmer" : ""}`}
                    aria-expanded={effectiveExpanded}
                    onClick={onToggleWork}
                  >
                    <span>{duration ?? (live ? "Working" : "Worked")}</span>
                    {effectiveExpanded ? (
                      <ChevronDown size={14} aria-hidden="true" />
                    ) : (
                      <ChevronRight size={14} aria-hidden="true" />
                    )}
                  </button>
                  {effectiveExpanded ? (
                    <div
                      className="acp-turn__items chat-transcript-work__groups"
                      aria-label="Child transcript"
                    >
                      {workItems.map((child) => (
                        <ItemView
                          key={child.id}
                          item={child}
                          interactive={false}
                        />
                      ))}
                    </div>
                  ) : null}
                </div>
              ) : duration ? (
                <div
                  className={`subagent-surface__duration subagent-surface__duration--row${live ? " acp-live-shimmer" : ""}`}
                >
                  <span>{duration}</span>
                  <ChevronRight size={14} aria-hidden="true" />
                </div>
              ) : null}
              {remainderItems.length > 0 ? (
                <div
                  className="acp-turn__items"
                  aria-label={
                    workItems.length === 0 ? "Child transcript" : undefined
                  }
                >
                  {remainderItems.map((child) => (
                    <ItemView key={child.id} item={child} interactive={false} />
                  ))}
                </div>
              ) : null}
            </>
          )}
          {answer ? <AnswerActions text={answer} /> : null}
        </>
      ) : null}
    </div>
  );
}

function isRetentionLimited(state: SubagentReadValue): boolean {
  return (
    typeof state === "object" && "turns" in state && state.retentionLimited
  );
}

export function SubagentCapturedTranscript({
  childItems,
  duration,
  live,
  workExpanded,
  onToggleWork,
}: {
  childItems: readonly AcpItem[];
  duration: string | null;
  live: boolean;
  workExpanded: boolean;
  onToggleWork: () => void;
}) {
  if (childItems.length === 0) {
    return <p>No separate child activity was captured for this row.</p>;
  }
  return (
    <div className="chat-transcript-work subagent-surface__work">
      <button
        type="button"
        className={`chat-transcript-work__toggle subagent-surface__duration${live ? " acp-live-shimmer" : ""}`}
        aria-expanded={workExpanded}
        onClick={onToggleWork}
      >
        <span>{duration ?? "Captured child activity"}</span>
        {workExpanded ? (
          <ChevronDown size={14} aria-hidden="true" />
        ) : (
          <ChevronRight size={14} aria-hidden="true" />
        )}
      </button>
      {workExpanded ? (
        <div
          className="acp-turn__items chat-transcript-work__groups"
          aria-label="Captured child activity"
        >
          {childItems.map((child) => (
            <div key={child.id} className="subagent-surface__activity-row">
              <CapturedActivityIcon lifecycle={child.lifecycle} />
              <span>{childActivityLabel(child)}</span>
            </div>
          ))}
        </div>
      ) : null}
    </div>
  );
}

import type { AcpItem } from "../domain/acp";
import { PrimaryActivities } from "../features/chat/acp/PrimaryActivities";
import { ItemView } from "../features/chat/acp/TurnActivityItem";
import { WorkedTurnTerminal } from "../features/chat/acp/WorkedTurnTerminal";
import { AnswerActions } from "../features/chat/AnswerActions";
import { ChevronDown, ChevronRight } from "../ui/leanIcons";
import {
  MAX_VISIBLE_CHILD_ITEMS,
  normalizeChildItem,
  splitTranscriptParts,
  type SubagentReadValue,
} from "./subagentTranscriptParts";

export {
  childRows,
  MAX_VISIBLE_CHILD_ITEMS,
  type ChildRead,
  type SubagentReadValue,
} from "./subagentTranscriptParts";

const assistantText = (item: AcpItem | undefined) =>
  item?.kind === "text" && item.payload.role === "assistant"
    ? item.payload.text
    : "";

const renderChild = (child: AcpItem) => (
  <ItemView key={child.id} item={child} interactive={false} />
);

const promptNode = (
  promptItems: readonly AcpItem[],
  promptText?: string | null,
) =>
  promptItems.length > 0 ? (
    promptItems.map(renderChild)
  ) : promptText ? (
    <article className="acp-message acp-message--user subagent-surface__prompt">
      <p className="acp-user-prompt">{promptText}</p>
    </article>
  ) : null;

const renderActivityList = (
  items: readonly AcpItem[],
  settled: boolean,
  live: boolean,
  className: string,
  ariaLabel?: string,
) => (
  <div className={className} aria-label={ariaLabel}>
    <WorkedTurnTerminal.Provider value={settled}>
      <PrimaryActivities
        items={items.map(normalizeChildItem)}
        running={live}
        interactive={false}
        renderItem={renderChild}
      />
    </WorkedTurnTerminal.Provider>
  </div>
);

const renderWorkDisclosure = (
  items: readonly AcpItem[],
  label: string,
  ariaLabel: string,
  settled: boolean,
  live: boolean,
  expanded: boolean,
  onToggle: () => void,
) => {
  const Icon = expanded ? ChevronDown : ChevronRight;
  return (
    <div className="chat-transcript-work subagent-surface__work">
      <button
        type="button"
        className={`chat-transcript-work__toggle subagent-surface__duration${live ? " acp-live-shimmer" : ""}`}
        aria-expanded={expanded}
        onClick={onToggle}
      >
        <span>{label}</span>
        <Icon size={14} aria-hidden="true" />
      </button>
      {expanded
        ? renderActivityList(
            items,
            settled,
            live,
            "acp-turn__items chat-transcript-work__groups",
            ariaLabel,
          )
        : null}
    </div>
  );
};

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
  promptText,
}: {
  state: SubagentReadValue;
  rows: readonly AcpItem[];
  visible: readonly AcpItem[];
  settled: boolean;
  duration: string | null;
  live: boolean;
  workExpanded: boolean;
  onToggleWork: () => void;
  promptText?: string | null;
}) {
  const { promptItems, workItems, remainderItems } = splitTranscriptParts(
    visible,
    settled,
  );
  const retentionLimited =
    typeof state === "object" && "turns" in state && state.retentionLimited;
  const last =
    settled && !retentionLimited && rows.length === visible.length
      ? rows.at(-1)
      : undefined;
  const answer = assistantText(last);

  return (
    <div className="subagent-surface__transcript" aria-live="polite">
      {promptItems.length === 0 ? promptNode([], promptText) : null}
      {state === "loading" ? (
        <p className="load-delay">Loading child transcript…</p>
      ) : null}
      {state === "error" ? (
        <p>{TRANSCRIPT_ERROR_MESSAGES.unavailable}</p>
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
              {promptItems.map(renderChild)}
              {workItems.length > 0 ? (
                renderWorkDisclosure(
                  workItems,
                  duration ?? (live ? "Working" : "Worked"),
                  "Child transcript",
                  settled,
                  live,
                  workExpanded,
                  onToggleWork,
                )
              ) : duration ? (
                <div
                  className={`subagent-surface__duration subagent-surface__duration--row${live ? " acp-live-shimmer" : ""}`}
                >
                  <span>{duration}</span>
                </div>
              ) : null}
              {remainderItems.length > 0
                ? renderActivityList(
                    remainderItems,
                    settled,
                    live,
                    "acp-turn__items",
                    workItems.length === 0 && promptItems.length === 0
                      ? "Child transcript"
                      : undefined,
                  )
                : null}
            </>
          )}
          {answer ? <AnswerActions text={answer} /> : null}
        </>
      ) : null}
    </div>
  );
}

export function SubagentCapturedTranscript({
  childItems,
  duration,
  live,
  workExpanded,
  onToggleWork,
  promptText,
}: {
  childItems: readonly AcpItem[];
  duration: string | null;
  live: boolean;
  workExpanded: boolean;
  onToggleWork: () => void;
  promptText?: string | null;
}) {
  const { promptItems, workItems, remainderItems } = splitTranscriptParts(
    childItems,
    !live,
  );
  let cut = remainderItems.length;
  for (let i = cut - 1; i >= 0; i -= 1) {
    const c = remainderItems[i];
    if (
      c.kind === "text" &&
      c.payload.role === "assistant" &&
      c.payload.text.trim()
    ) {
      cut = i;
      break;
    }
  }
  const workRows = [...workItems, ...remainderItems.slice(0, cut)];
  const answerRows = remainderItems.slice(cut);
  const answer = !live ? assistantText(answerRows.at(-1)) : "";

  return (
    <div className="subagent-surface__transcript">
      {promptNode(promptItems, promptText)}
      {childItems.length === 0 ? (
        <p>No separate child activity was captured for this row.</p>
      ) : (
        <>
          {workRows.length > 0
            ? renderWorkDisclosure(
                workRows,
                duration ?? (live ? "Working" : "Captured child activity"),
                "Captured child activity",
                !live,
                live,
                workExpanded,
                onToggleWork,
              )
            : null}
          {answerRows.length > 0
            ? renderActivityList(answerRows, !live, live, "acp-turn__items")
            : null}
          {answer ? <AnswerActions text={answer} /> : null}
        </>
      )}
    </div>
  );
}

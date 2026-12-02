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

function PromptBubble({ text }: { text: string }) {
  return (
    <article className="acp-message acp-message--user subagent-surface__prompt">
      <p className="acp-user-prompt">{text}</p>
    </article>
  );
}

function renderChildItem(child: AcpItem) {
  return <ItemView key={child.id} item={child} interactive={false} />;
}

function ChildActivityList({
  items,
  settled,
  live,
  className,
  ariaLabel,
}: {
  items: readonly AcpItem[];
  settled: boolean;
  live: boolean;
  className: string;
  ariaLabel?: string;
}) {
  return (
    <div className={className} aria-label={ariaLabel}>
      <WorkedTurnTerminal.Provider value={settled}>
        <PrimaryActivities
          items={items.map(normalizeChildItem)}
          running={live}
          interactive={false}
          renderItem={renderChildItem}
        />
      </WorkedTurnTerminal.Provider>
    </div>
  );
}

function SubagentWorkDisclosure({
  items,
  label,
  ariaLabel,
  settled,
  live,
  expanded,
  onToggle,
}: {
  items: readonly AcpItem[];
  label: string;
  ariaLabel: string;
  settled: boolean;
  live: boolean;
  expanded: boolean;
  onToggle: () => void;
}) {
  return (
    <div className="chat-transcript-work subagent-surface__work">
      <button
        type="button"
        className={`chat-transcript-work__toggle subagent-surface__duration${live ? " acp-live-shimmer" : ""}`}
        aria-expanded={expanded}
        onClick={onToggle}
      >
        <span>{label}</span>
        {expanded ? (
          <ChevronDown size={14} aria-hidden="true" />
        ) : (
          <ChevronRight size={14} aria-hidden="true" />
        )}
      </button>
      {expanded ? (
        <ChildActivityList
          items={items}
          settled={settled}
          live={live}
          className="acp-turn__items chat-transcript-work__groups"
          ariaLabel={ariaLabel}
        />
      ) : null}
    </div>
  );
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
      {promptItems.length === 0 && promptText ? (
        <PromptBubble text={promptText} />
      ) : null}
      {state === "loading" ? (
        <p className="load-delay">Loading child transcript…</p>
      ) : null}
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
              {promptItems.map((child) => (
                <ItemView key={child.id} item={child} interactive={false} />
              ))}
              {workItems.length > 0 ? (
                <SubagentWorkDisclosure
                  items={workItems}
                  label={duration ?? (live ? "Working" : "Worked")}
                  ariaLabel="Child transcript"
                  settled={settled}
                  live={live}
                  expanded={effectiveExpanded}
                  onToggle={onToggleWork}
                />
              ) : duration ? (
                <div
                  className={`subagent-surface__duration subagent-surface__duration--row${live ? " acp-live-shimmer" : ""}`}
                >
                  <span>{duration}</span>
                  <ChevronRight size={14} aria-hidden="true" />
                </div>
              ) : null}
              {remainderItems.length > 0 ? (
                <ChildActivityList
                  items={remainderItems}
                  settled={settled}
                  live={live}
                  className="acp-turn__items"
                  ariaLabel={
                    workItems.length === 0 && promptItems.length === 0
                      ? "Child transcript"
                      : undefined
                  }
                />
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
  const workRows: AcpItem[] = [...workItems];
  const answerRows: AcpItem[] = [];
  let trailingAnswer = -1;
  for (let i = remainderItems.length - 1; i >= 0; i -= 1) {
    const c = remainderItems[i];
    if (
      c.kind === "text" &&
      c.payload.role === "assistant" &&
      c.payload.text.trim().length > 0
    ) {
      trailingAnswer = i;
      break;
    }
  }
  remainderItems.forEach((entry, index) => {
    if (trailingAnswer >= 0 && index >= trailingAnswer) answerRows.push(entry);
    else workRows.push(entry);
  });
  const answerItem = !live ? answerRows.at(-1) : undefined;
  const answer =
    answerItem?.kind === "text" && answerItem.payload.role === "assistant"
      ? answerItem.payload.text
      : "";

  return (
    <div className="subagent-surface__transcript">
      {promptItems.length > 0 ? (
        promptItems.map((child) => (
          <ItemView key={child.id} item={child} interactive={false} />
        ))
      ) : promptText ? (
        <PromptBubble text={promptText} />
      ) : null}
      {childItems.length === 0 ? (
        <p>No separate child activity was captured for this row.</p>
      ) : (
        <>
          {workRows.length > 0 ? (
            <SubagentWorkDisclosure
              items={workRows}
              label={duration ?? (live ? "Working" : "Captured child activity")}
              ariaLabel="Captured child activity"
              settled={!live}
              live={live}
              expanded={workExpanded}
              onToggle={onToggleWork}
            />
          ) : null}
          {answerRows.length > 0 ? (
            <ChildActivityList
              items={answerRows}
              settled={!live}
              live={live}
              className="acp-turn__items"
            />
          ) : null}
          {answer ? <AnswerActions text={answer} /> : null}
        </>
      )}
    </div>
  );
}

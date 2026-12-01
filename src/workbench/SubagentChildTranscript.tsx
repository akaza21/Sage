import type { AcpItem, ToolPresentation } from "../domain/acp";
import { ItemView } from "../features/chat/acp/TurnActivityItem";
import { AnswerActions } from "../features/chat/AnswerActions";
import type { ChildTranscript } from "../services/acpChildTranscript";
import { ChevronDown, ChevronRight } from "../ui/leanIcons";

export const MAX_VISIBLE_CHILD_ITEMS = 256;

export type ChildRead = Extract<ChildTranscript, { turns: unknown }>;
export type SubagentReadValue = ChildTranscript | "error" | "loading";

export function childRows(read: ChildRead | undefined) {
  const seen = new Set<string>();
  const rows: AcpItem[] = [];
  for (const childTurn of read?.turns ?? [])
    for (const child of childTurn.items) {
      if (seen.has(child.id)) continue;
      seen.add(child.id);
      rows.push(child);
    }
  return rows;
}

const WORK_KINDS = new Set<AcpItem["kind"]>([
  "toolCall",
  "thoughtSummary",
  "plan",
  "collaboration",
]);

function normalizeChildItem(item: AcpItem): AcpItem {
  if (item.kind !== "toolCall") return item;
  const raw = item.payload.presentation as Partial<ToolPresentation> & {
    summary?: string | null;
  };
  const kind = raw.kind;
  const lifecycle = (item as { lifecycle?: string }).lifecycle;
  const toolState =
    item.toolState ??
    (lifecycle === "completed"
      ? "completed"
      : lifecycle === "failed" || lifecycle === "cancelled"
        ? "failed"
        : "running");
  let presentation: ToolPresentation;
  if (!kind) {
    presentation = {
      kind: "other",
      rawKind: null,
      label: raw.label ?? "Tool call",
      summary: raw.summary ?? null,
    };
  } else if (
    kind === "read" ||
    kind === "edit" ||
    kind === "delete" ||
    kind === "imageView" ||
    kind === "execute" ||
    kind === "search"
  ) {
    presentation = {
      ...raw,
      kind,
      resources: raw.resources ?? [],
    } as ToolPresentation;
  } else if (kind === "move") {
    presentation = {
      ...raw,
      kind,
      resources: raw.resources ?? [],
      originalResources:
        (raw as Extract<ToolPresentation, { kind: "move" }>)
          .originalResources ?? [],
    } as ToolPresentation;
  } else {
    presentation = raw as ToolPresentation;
  }
  return {
    ...item,
    toolState,
    payload: { ...item.payload, presentation },
  };
}

function splitTranscriptParts(visible: readonly AcpItem[], settled: boolean) {
  const promptItems: AcpItem[] = [];
  const rest: AcpItem[] = [];
  for (const entry of visible) {
    if (
      rest.length === 0 &&
      entry.kind === "text" &&
      entry.payload.role === "user"
    ) {
      promptItems.push(entry);
    } else {
      rest.push(entry);
    }
  }
  let finalAnswerIndex = -1;
  for (let i = rest.length - 1; i >= 0; i -= 1) {
    const c = rest[i];
    if (
      c.kind === "text" &&
      c.payload.role === "assistant" &&
      c.payload.text.trim().length > 0
    ) {
      finalAnswerIndex = i;
      break;
    }
  }
  const hasCollapsibleWork =
    finalAnswerIndex > 0 &&
    settled &&
    rest.slice(0, finalAnswerIndex).some((e) => WORK_KINDS.has(e.kind));
  if (!hasCollapsibleWork) {
    return {
      promptItems,
      workItems: [] as AcpItem[],
      remainderItems: rest,
    };
  }
  const workItems: AcpItem[] = [];
  const remainderItems: AcpItem[] = [];
  for (const [index, entry] of rest.entries()) {
    if (index < finalAnswerIndex && WORK_KINDS.has(entry.kind)) {
      workItems.push(entry);
    } else {
      remainderItems.push(entry);
    }
  }
  return { promptItems, workItems, remainderItems };
}

function PromptBubble({ text }: { text: string }) {
  return (
    <article className="acp-message acp-message--user subagent-surface__prompt">
      <p className="acp-user-prompt">{text}</p>
    </article>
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
                    workItems.length === 0 && promptItems.length === 0
                      ? "Child transcript"
                      : undefined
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
            <div className="chat-transcript-work subagent-surface__work">
              <button
                type="button"
                className={`chat-transcript-work__toggle subagent-surface__duration${live ? " acp-live-shimmer" : ""}`}
                aria-expanded={workExpanded}
                onClick={onToggleWork}
              >
                <span>
                  {duration ?? (live ? "Working" : "Captured child activity")}
                </span>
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
                  {workRows.map((child) => (
                    <ItemView
                      key={child.id}
                      item={normalizeChildItem(child)}
                      interactive={false}
                    />
                  ))}
                </div>
              ) : null}
            </div>
          ) : null}
          {answerRows.length > 0 ? (
            <div className="acp-turn__items">
              {answerRows.map((child) => (
                <ItemView key={child.id} item={child} interactive={false} />
              ))}
            </div>
          ) : null}
          {answer ? <AnswerActions text={answer} /> : null}
        </>
      )}
    </div>
  );
}

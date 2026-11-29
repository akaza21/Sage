import { memo, useId } from "react";
import { openSubagentTab } from "../../../app/openSubagentTab";
import { attributedSubagentKey } from "../../../app/subagentPaneStore";
import {
  Check,
  ChevronRight,
  Circle,
  CircleX,
  LoaderCircle,
} from "../../../ui/leanIcons";
import { LazyModuleBoundary } from "../../../ui/LazyModuleBoundary";
import {
  collaborationRows,
  subagentMessages,
  subagentSummary,
  type CollaborationProjectionItem,
  type SubagentEntry,
  type SubagentRowState,
} from "./subagentActivity";

const INLINE_SUBAGENT_LIMIT = 8;
const loadMarkdown = () =>
  import("./ChatMarkdown").then(({ ChatMarkdown }) => ({
    default: ChatMarkdown,
  }));

const collaborationStateLabels = {
  started: "Observed",
  streaming: "Active",
  completed: "Completed",
  failed: "Failed",
  cancelled: "Cancelled",
  unsupported: "Unsupported",
} as const;

type SubagentRowEntry = SubagentEntry & {
  source?: CollaborationProjectionItem;
  state: SubagentRowState;
};

const ROW_VERBS: Record<SubagentRowState, string> = {
  "started working": "Started",
  finished: "Started",
  "failed to start": "Failed to start",
  failed: "Failed",
  stopped: "Stopped",
  "outcome unknown": "Outcome unknown",
};

function SubagentInlineIcon({ state }: { state: SubagentRowState }) {
  if (state === "started working") {
    return (
      <LoaderCircle
        size={13}
        className="acp-subagent-row__spinner"
        aria-hidden="true"
      />
    );
  }
  if (state === "finished") {
    return (
      <Check size={13} className="acp-subagent-row__check" aria-hidden="true" />
    );
  }
  if (
    state === "failed to start" ||
    state === "failed" ||
    state === "stopped"
  ) {
    return (
      <CircleX
        size={13}
        className="acp-subagent-row__error"
        aria-hidden="true"
      />
    );
  }
  return <Circle size={13} aria-hidden="true" />;
}

function targetFor(agent?: SubagentRowEntry) {
  return agent?.source
    ? {
        owner: {
          projectId: agent.source.projectId,
          chatId: agent.source.chatId,
          sessionId: agent.source.sessionId,
        },
        itemId: agent.source.id,
        agentKey: agent.key,
      }
    : null;
}

function CollaborationItemContent({
  item,
  items = [item],
}: {
  item: CollaborationProjectionItem;
  items?: readonly CollaborationProjectionItem[];
}) {
  const descriptionId = useId();
  const status = collaborationStateLabels[item.lifecycle];
  const participants = item.payload.receiverLabels.filter((label) =>
    label.trim(),
  );
  const agents = new Map<string, SubagentRowEntry>();
  for (const member of items) {
    for (const row of collaborationRows(member)) {
      for (const entry of row.entries) {
        const previous = agents.get(entry.key);
        // A grouped event without its own child identity still names each
        // declared key; the pane routes that key to the child's own spawn.
        const source =
          attributedSubagentKey(member, [entry.key]) ||
          (!member.payload.agentKey &&
            !row.state.startsWith("failed") &&
            member.payload.agentKeys?.includes(entry.key))
            ? member
            : undefined;
        agents.set(entry.key, {
          ...(entry.label || !previous ? entry : previous),
          state: row.state,
          source:
            source?.payload.agentKey && !previous?.source?.payload.agentKey
              ? source
              : (previous?.source ?? source),
        });
      }
    }
  }

  const allAgents = [...agents.values()];
  if (allAgents.length > 0) {
    const working = allAgents.some(
      (agent) => agent.state === "started working",
    );
    const knownNames = new Map<string, string>();
    for (const entry of allAgents) {
      if (entry.label) knownNames.set(entry.key, entry.label);
    }
    const messages = subagentMessages(items, knownNames);
    const unnamedGroup =
      allAgents.length > 1 && allAgents.every((entry) => !entry.label);
    const visibleAgents = unnamedGroup
      ? []
      : allAgents.slice(0, INLINE_SUBAGENT_LIMIT);
    const remaining = unnamedGroup
      ? 0
      : allAgents.length - visibleAgents.length;
    const summaryLabel = (Object.keys(ROW_VERBS) as SubagentRowState[])
      .map((state) => {
        const matching = allAgents.filter((entry) => entry.state === state);
        return matching.length > 0
          ? subagentSummary(
              matching.map((entry) => entry.label),
              state,
            )
          : "";
      })
      .filter(Boolean)
      .join("; ");
    const fallbackOpen = targetFor(allAgents.find((entry) => entry.source));
    const rootState = working ? "started working" : allAgents[0].state;
    const owner = item.projectId
      ? {
          projectId: item.projectId,
          chatId: item.chatId,
          sessionId: item.sessionId,
        }
      : undefined;

    const renderEntry = (
      verb: string,
      state: typeof rootState,
      text: string,
      onOpen?: () => void,
      key?: string,
    ) => (
      <div key={key} className="acp-subagent-row__entry">
        <span className="acp-subagent-row__verb">{verb}</span>
        <SubagentInlineIcon state={state} />
        {onOpen ? (
          <button
            type="button"
            className="acp-subagent-name"
            aria-label={`Open Subagent: ${text}`}
            onClick={onOpen}
          >
            {text}
          </button>
        ) : (
          <span className="acp-subagent-row__label">{text}</span>
        )}
      </div>
    );

    return (
      <div className="acp-subagent-row" data-state={rootState}>
        <div
          className="acp-subagent-row__entries"
          role="status"
          aria-label={summaryLabel}
        >
          {unnamedGroup
            ? renderEntry(
                ROW_VERBS[allAgents[0].state],
                rootState,
                `${allAgents.length} subagents`,
              )
            : visibleAgents.map((agent) => {
                const displayName = agent.label || "Subagent";
                const open = targetFor(agent);
                return renderEntry(
                  ROW_VERBS[agent.state],
                  agent.state,
                  displayName,
                  open
                    ? () => openSubagentTab({ ...open, label: displayName })
                    : undefined,
                  agent.key,
                );
              })}
          {remaining > 0
            ? renderEntry(
                "Started",
                working ? "started working" : "finished",
                `${remaining} more`,
                fallbackOpen ? () => openSubagentTab(fallbackOpen) : undefined,
              )
            : null}
          {working ? (
            <p className="acp-subagent-row__waiting">Waiting for subagent</p>
          ) : null}
        </div>
        {messages.map((message) => (
          <details key={message.id} className="acp-subagent-message">
            <summary className="acp-subagent-message__summary">
              <span className="acp-subagent-message__label">
                Message from {message.sender}
              </span>
              <ChevronRight
                size={14}
                className="acp-subagent-message__chevron"
                aria-hidden="true"
              />
            </summary>
            <div className="acp-subagent-message__body">
              <LazyModuleBoundary
                label="Markdown renderer"
                load={loadMarkdown}
                fallback={<p>{message.text}</p>}
                render={(ChatMarkdown) => (
                  <ChatMarkdown
                    text={message.text}
                    fileReferenceOwner={owner}
                  />
                )}
              />
            </div>
          </details>
        ))}
      </div>
    );
  }

  return (
    <article
      className="acp-collaboration"
      role="group"
      aria-label={`Harness collaboration: ${item.payload.label}`}
      aria-describedby={descriptionId}
    >
      <span className="sr-only" id={descriptionId}>
        Read-only activity owned and scheduled by the harness
      </span>
      <header>
        <span className="acp-collaboration__identity">
          <span className="acp-collaboration__kind">Collaboration</span>
          <strong
            className="acp-collaboration__label"
            title={item.payload.label}
          >
            {item.payload.label}
          </strong>
        </span>
        <span
          className="acp-collaboration__status"
          role="status"
          aria-label={status}
          aria-live="off"
          data-lifecycle={item.lifecycle}
        >
          {status}
        </span>
      </header>
      <p>{item.payload.summary}</p>
      {participants.length > 0 ? (
        <p className="acp-collaboration__receivers">
          Participants: {participants.join(", ")}
        </p>
      ) : null}
    </article>
  );
}

export const CollaborationItem = memo(
  CollaborationItemContent,
  (left, right) => {
    const leftItems = left.items ?? [left.item];
    const rightItems = right.items ?? [right.item];
    return (
      left.item.id === right.item.id &&
      left.item.revision === right.item.revision &&
      leftItems.length === rightItems.length &&
      leftItems.every(
        (item, index) =>
          item.id === rightItems[index].id &&
          item.revision === rightItems[index].revision &&
          item.payload.summary === rightItems[index].payload.summary &&
          item.payload.receiverLabels.join("\0") ===
            rightItems[index].payload.receiverLabels.join("\0"),
      )
    );
  },
);

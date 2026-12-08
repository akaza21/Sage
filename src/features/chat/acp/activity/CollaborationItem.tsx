import { memo, useId } from "react";
import { openSubagentTab } from "../../state/agentArtifactOwnerCurrent";
import { attributedSubagentKey } from "../../../../shared/state/subagentPaneStore";
import { ChevronRight } from "../../../../ui/leanIcons";
import { renderMarkdown } from "../turns/lazyMarkdown";
import {
  collaborationRows,
  subagentMessages,
  subagentSummary,
  type CollaborationProjectionItem,
  type SubagentEntry,
  type SubagentRowState,
} from "./subagentActivity";

const INLINE_SUBAGENT_LIMIT = 8;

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
  finished: "Done",
  "failed to start": "Failed to start",
  failed: "Failed",
  stopped: "Stopped",
  "outcome unknown": "Outcome unknown",
};

function itemOwner(source: CollaborationProjectionItem) {
  return {
    projectId: source.projectId,
    chatId: source.chatId,
    sessionId: source.sessionId,
  };
}

function targetFor(agent?: SubagentRowEntry) {
  return agent?.source
    ? {
        owner: itemOwner(agent.source),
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
    const owner = item.projectId ? itemOwner(item) : undefined;

    const preview =
      allAgents.length === 1 &&
      items.length === 1 &&
      item.payload.operation === "spawnAgent" &&
      item.payload.summary !== "Waiting for children"
        ? item.payload.summary.trim()
        : "";

    const renderEntry = (
      verb: string,
      state: typeof rootState,
      text: string,
      onOpen?: () => void,
      key?: string,
    ) => (
      <div key={key}>
        <span
          className={`acp-subagent-row__verb${
            state === "finished" || state === "started working"
              ? ` acp-subagent-row__${state === "finished" ? "check" : "spinner"}`
              : ""
          }`}
          data-state={state}
        >
          {verb}
        </span>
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
          <span>{text}</span>
        )}
        {preview ? <p>{preview}</p> : null}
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
          {working ? <p>Waiting for subagent</p> : null}
        </div>
        {messages.map((message) => (
          <details key={message.id} className="acp-subagent-message">
            <summary className="acp-subagent-message__summary">
              <span>Message from {message.sender}</span>
              <ChevronRight
                size={14}
                className="acp-subagent-message__chevron"
                aria-hidden="true"
              />
            </summary>
            <div className="acp-subagent-message__body">
              {renderMarkdown(message.text, false, owner)}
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

export const CollaborationItem = memo(CollaborationItemContent, (l, r) => {
  const a = l.items ?? [l.item];
  const b = r.items ?? [r.item];
  return (
    l.item.id === r.item.id &&
    l.item.revision === r.item.revision &&
    a.length === b.length &&
    a.every((x, i) => {
      const y = b[i]!;
      return (
        x.id === y.id &&
        x.revision === y.revision &&
        x.payload.operation === y.payload.operation &&
        x.payload.label === y.payload.label &&
        x.payload.summary === y.payload.summary &&
        x.payload.receiverLabels.join("\0") ===
          y.payload.receiverLabels.join("\0") &&
        (x.payload.agentStates ?? [])
          .map(([k, v]) => `${k}:${v}`)
          .join("\0") ===
          (y.payload.agentStates ?? []).map(([k, v]) => `${k}:${v}`).join("\0")
      );
    })
  );
});

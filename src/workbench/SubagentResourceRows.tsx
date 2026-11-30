import { useEffect, useLayoutEffect, useRef, useState } from "react";

import { openSubagentTab } from "../app/openSubagentTab";
import type { AcpChatPage } from "../domain/acpProjection";
import { Check, Circle, CircleX, LoaderCircle } from "../ui/leanIcons";
import { focusPopoverDialog } from "../ui/menuPopoverDialogFocus";
import { liveAgent, type RecentAgent } from "./agentArtifactTabPresentation";

export type SubagentTime = { startedAt: number; updatedAt: number };

const statusText = {
  starting: "Starting",
  working: "Working",
  done: "Done",
  stopped: "Stopped",
  failed: "Failed",
  unknown: "Outcome unavailable",
} as const;

export function useNow(live: boolean): number {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), live ? 1_000 : 60_000);
    return () => clearInterval(timer);
  }, [live]);
  return now;
}

export function choiceName(page: AcpChatPage, category: string, value: string) {
  for (const option of page.sessionConfig?.configOptions ?? [])
    if (option.type === "select" && (option.category ?? option.id) === category)
      for (const choice of option.options.flatMap((entry) =>
        "options" in entry ? entry.options : [entry],
      ))
        if (choice.value === value) return choice.name;
  return value;
}

/** Bind observations to the latest preceding spawn or native start, not a later reused key. */
export function invocationOf(
  page: AcpChatPage,
  itemId: string,
  agentKey: string,
) {
  let spawn: string | null = null;
  for (const turn of page.turns)
    for (const item of turn.items) {
      if (item.kind === "collaboration") {
        if (
          item.payload.operation === "spawnAgent" &&
          item.payload.agentKeys?.includes(agentKey)
        ) {
          spawn = item.id;
        } else if (
          !spawn &&
          item.payload.agentKey === agentKey &&
          (item.payload.agentKeys?.length ?? 0) === 0 &&
          (item.payload.operation === "started" ||
            item.payload.operation === "completed" ||
            item.payload.operation === "interrupted")
        ) {
          spawn = item.id;
        }
      }
      if (item.id === itemId) return spawn && `${spawn}:${agentKey}`;
    }
  return null;
}

export function subagentTimes(
  page: AcpChatPage,
  agents: readonly RecentAgent[],
): Map<string, SubagentTime> {
  const times = new Map<string, SubagentTime>();
  const byItem = new Map(
    agents.map((agent) => [
      agent.agentKey ? agent.id.slice(0, -agent.agentKey.length - 1) : agent.id,
      agent,
    ]),
  );
  const latest = new Map<string, SubagentTime>();
  for (const turn of page.turns.slice(-128))
    for (const item of turn.items) {
      const agent = byItem.get(item.id);
      if (agent) {
        if (
          item.kind === "collaboration" &&
          agent.agentKey &&
          item.payload.untimedAgents?.includes(agent.agentKey)
        ) {
          latest.delete(agent.agentKey);
          continue;
        }
        const time = { startedAt: item.createdAt, updatedAt: item.updatedAt };
        times.set(agent.id, time);
        if (agent.agentKey) latest.set(agent.agentKey, time);
      } else if (item.kind === "collaboration")
        for (const key of [
          item.payload.agentKey,
          ...(item.payload.agentKeys ?? []),
        ]) {
          const time = key ? latest.get(key) : undefined;
          if (time) time.updatedAt = Math.max(time.updatedAt, item.updatedAt);
        }
    }
  return times;
}

export function subagentAge(updatedAt: number, now: number, active: boolean) {
  const seconds = Math.max(0, Math.floor((now - updatedAt) / 1_000));
  const minutes = Math.floor(seconds / 60);
  const hours = Math.floor(minutes / 60);
  return seconds < 60
    ? active
      ? `${seconds}s`
      : "just now"
    : hours >= 24
      ? `${Math.floor(hours / 24)}d`
      : hours
        ? `${hours}h`
        : `${minutes}m`;
}

function SubagentStatusIcon({ status }: { status: RecentAgent["status"] }) {
  if (status === "starting" || status === "working") {
    return (
      <LoaderCircle
        size={13}
        className="agent-subagent-row__icon agent-subagent-row__spinner"
        aria-hidden="true"
      />
    );
  }
  if (status === "done") {
    return (
      <Check
        size={13}
        className="agent-subagent-row__icon agent-subagent-row__check"
        aria-hidden="true"
      />
    );
  }
  if (status === "stopped" || status === "failed") {
    return (
      <CircleX
        size={13}
        className="agent-subagent-row__icon agent-subagent-row__error"
        aria-hidden="true"
      />
    );
  }
  return (
    <Circle size={13} className="agent-subagent-row__icon" aria-hidden="true" />
  );
}

export function SubagentResourceRows({
  agents,
  page,
  onSelect,
}: {
  agents: readonly RecentAgent[];
  page?: AcpChatPage | null;
  onSelect: () => void;
}) {
  const hasLive = agents.some((a) => liveAgent(a.status));
  const now = useNow(hasLive);
  const times = page ? subagentTimes(page, agents) : null;
  const listRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const dialog = listRef.current?.closest<HTMLElement>('[role="dialog"]');
    if (dialog && dialog === document.activeElement) {
      focusPopoverDialog(dialog);
    }
  }, []);
  return (
    <div ref={listRef} className="agent-task-header__agent-list">
      {agents.map((agent, index) => {
        const target = agent.target;
        const Row = target ? "button" : "p";
        const time = times?.get(agent.id);
        const age = time
          ? `${Math.max(0, Math.floor(((liveAgent(agent.status) ? now : time.updatedAt) - time.startedAt) / 1_000))}s`
          : null;
        const displayLabel =
          agent.label === "Subagent" && agents.length > 1
            ? `Subagent ${index + 1}`
            : agent.label;
        return (
          <Row
            className="agent-overview__row agent-task-header__agent agent-task-header__resource-row"
            key={agent.id}
            title={displayLabel}
            {...(target
              ? {
                  type: "button" as const,
                  "aria-label": `Open subagent ${agent.label === "Subagent" ? `Subagent ${index + 1}, ${agent.status}` : agent.label}`,
                  onClick: () => {
                    openSubagentTab({ ...target, label: displayLabel });
                    onSelect();
                  },
                }
              : {})}
          >
            <span className="agent-subagent-row__main">
              <SubagentStatusIcon status={agent.status} />
              <span className="agent-subagent-row__label">{displayLabel}</span>
            </span>
            <span className="agent-subagent-row__status">
              <span>{statusText[agent.status]}</span>
              {age && liveAgent(agent.status) ? ` · ${age}` : null}
            </span>
          </Row>
        );
      })}
    </div>
  );
}

import { type AcpItem } from "../../../domain/acp";

export type CollaborationProjectionItem = Extract<
  AcpItem,
  { kind: "collaboration" }
>;

export const MAX_SUBAGENT_GROUP_ITEMS = 300;
const MAX_SUBAGENT_MESSAGES = 8;

export type SubagentRowState =
  | "started working"
  | "finished"
  | "failed to start"
  | "failed"
  | "stopped"
  | "outcome unknown";

export type SubagentEntry = { key: string; label: string };

export type SubagentActivityRow = {
  state: SubagentRowState;
  entries: SubagentEntry[];
};

export type SubagentMessageEntry = {
  id: string;
  sender: string;
  text: string;
};

// `index` names a label's own target, `more` the rest.
export type SubagentSegment = { text: string; index?: number; more?: true };

export function subagentSegments(
  labels: readonly string[],
  state: string,
): SubagentSegment[] {
  const parts: SubagentSegment[] = labels
    .flatMap((text, index) => (text ? [{ text, index }] : []))
    .slice(0, labels.length > 3 ? 2 : 3);
  const remaining = labels.length - parts.length;
  if (!parts.length)
    parts.push(
      labels.length === 1
        ? { text: "Subagent", index: 0 }
        : { text: `${labels.length} subagents` },
    );
  else if (remaining) parts.push({ text: `${remaining} more`, more: true });
  return [
    ...parts.flatMap((part, index) =>
      index
        ? [{ text: index < parts.length - 1 ? ", " : " and " }, part]
        : [part],
    ),
    { text: ` ${state}` },
  ];
}

export function subagentSummary(
  labels: readonly string[],
  state: string,
): string {
  return subagentSegments(labels, state)
    .map((segment) => segment.text)
    .join("");
}

export function collaborationRows(
  item: CollaborationProjectionItem,
): SubagentActivityRow[] {
  const {
    operation,
    agentKey,
    agentKeys = [],
    agentStates = [],
    receiverLabels,
    label,
  } = item.payload;
  const rows = new Map<SubagentRowState, SubagentEntry[]>();
  const seen = new Set<string>();
  const append = (key: string, state: SubagentRowState, name: string) => {
    if (seen.has(key)) return;
    seen.add(key);
    const entries = rows.get(state) ?? [];
    entries.push({ key, label: name.trim() === "Subagent" ? "" : name.trim() });
    rows.set(state, entries);
  };
  for (const [key, state] of agentStates.slice(0, 32)) {
    const index = agentKeys.indexOf(key);
    if (index < 0) continue;
    const name =
      receiverLabels.length === agentKeys.length ? receiverLabels[index] : "";
    if (state === "completed") append(key, "finished", name);
    else if (state === "errored" || state === "notFound")
      append(
        key,
        operation === "spawnAgent" ? "failed to start" : "failed",
        name,
      );
    else if (state === "shutdown" || state === "interrupted")
      append(key, "stopped", name);
    else if (state === "unknown") append(key, "outcome unknown", name);
    else if (
      (state === "running" || state === "pendingInit") &&
      operation === "spawnAgent"
    )
      append(key, "started working", name);
  }
  if (
    agentKey &&
    rows.size === 0 &&
    (operation === "started" ||
      operation === "interrupted" ||
      operation === "completed")
  )
    append(
      agentKey,
      operation === "started"
        ? "started working"
        : operation === "completed"
          ? "finished"
          : "stopped",
      label,
    );
  return [...rows].map(([state, entries]) => ({ state, entries }));
}

export function subagentMessages(
  items: readonly CollaborationProjectionItem[],
  knownNames: ReadonlyMap<string, string>,
): SubagentMessageEntry[] {
  const out: SubagentMessageEntry[] = [];
  const seen = new Set<string>();
  for (const member of items) {
    if (out.length >= MAX_SUBAGENT_MESSAGES) break;
    const text = member.payload.summary.trim();
    if (!text || member.payload.operation === "spawnAgent") continue;
    if (member.payload.operation === "wait" && text === "Waiting for children")
      continue;
    if (
      member.payload.operation === "wait" &&
      (member.payload.agentStates ?? []).some(
        ([, state]) => state === "running" || state === "pendingInit",
      )
    )
      continue;
    const keyName = member.payload.agentKey
      ? knownNames.get(member.payload.agentKey)
      : undefined;
    const labels = member.payload.receiverLabels
      .map((entry) => entry.trim())
      .filter((entry) => entry.length > 0 && entry !== "Subagent");
    const fallback =
      member.payload.operation === "completed" &&
      member.payload.label.trim() &&
      member.payload.label.trim() !== "Subagent"
        ? member.payload.label.trim()
        : "";
    const sender = keyName || labels.join(", ") || fallback || "Subagent";
    const dedupeKey = `${sender}\0${text}`;
    if (seen.has(dedupeKey)) continue;
    seen.add(dedupeKey);
    out.push({ id: member.id, sender, text });
  }
  return out;
}

function entryCount(item: CollaborationProjectionItem): number {
  return collaborationRows(item).flatMap((row) => row.entries).length;
}

const runOwner = (item: AcpItem) =>
  [
    item.projectId,
    item.chatId,
    item.sessionId,
    item.turnId,
    item.runtimeEpoch,
    item.origin,
    item.activityId,
  ].join("\0");

export function collaborationRun(
  items: readonly AcpItem[],
  start: number,
): CollaborationProjectionItem[] | null {
  const item = items[start];
  if (item?.kind !== "collaboration") return null;
  let count = entryCount(item);
  if (!count) return null;
  const members = [item];
  while (members.length < MAX_SUBAGENT_GROUP_ITEMS) {
    const candidate = items[start + members.length];
    if (
      candidate?.kind !== "collaboration" ||
      runOwner(candidate) !== runOwner(item)
    )
      break;
    const candidateCount = entryCount(candidate);
    if (!candidateCount || count + candidateCount > MAX_SUBAGENT_GROUP_ITEMS)
      break;
    count += candidateCount;
    members.push(candidate);
  }
  return members;
}

export function subagentToolSummary(
  items: readonly Extract<AcpItem, { kind: "toolCall" }>[],
): string {
  const wording = {
    pending: "started working",
    waitingForApproval: "waiting for approval",
    inProgress: "started working",
    completed: "finished",
    failed: "failed",
    declined: "declined",
    cancelled: "stopped",
  } as const;
  const groups = new Map<string, string[]>();
  for (const item of items.slice(0, MAX_SUBAGENT_GROUP_ITEMS)) {
    const state = wording[item.toolState];
    const labels = groups.get(state) ?? [];
    const label = item.payload.presentation.label.trim();
    labels.push(
      ["Nested activity", "Task", "Agent", "Subagent activity"].includes(label)
        ? ""
        : label,
    );
    groups.set(state, labels);
  }
  return [...groups]
    .map(([state, labels]) => subagentSummary(labels, state))
    .join(" · ");
}

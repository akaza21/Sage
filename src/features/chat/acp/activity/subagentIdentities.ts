import { type AcpItem } from "../../../../domain/acp";
import { collaborationRows } from "./subagentActivity";

function identity(item: AcpItem, key: string) {
  return [
    item.projectId,
    item.chatId,
    item.sessionId,
    item.turnId,
    item.runtimeEpoch,
    key,
  ].join("\0");
}

export function subagentIdentities(items: readonly AcpItem[]) {
  const identities = new Map<string, string>();
  for (const item of items.slice(0, 1_000)) {
    if (item.kind === "collaboration") {
      for (const row of collaborationRows(item)) {
        for (const entry of row.entries) {
          const key = identity(item, entry.key);
          if (identities.size >= 300 && !identities.has(key)) continue;
          identities.set(key, entry.label || identities.get(key) || "");
        }
      }
    } else if (
      item.kind === "toolCall" &&
      item.payload.presentation.kind === "subagent" &&
      identities.size < 300
    ) {
      identities.set(
        identity(item, item.payload.presentation.activityId ?? item.id),
        item.payload.presentation.label,
      );
    }
  }
  return identities;
}

export function withSubagentNames(
  items: readonly AcpItem[],
): readonly AcpItem[] {
  const identities = subagentIdentities(items);
  const native = new Map<string, "started" | "completed" | "interrupted">();
  for (const item of items) {
    if (item.kind !== "collaboration") continue;
    const { agentKey, agentKeys, operation } = item.payload;
    if (!agentKey || agentKeys?.length) continue;
    const key = identity(item, agentKey);
    if (operation === "started") native.set(key, operation);
    else if (
      native.has(key) &&
      (operation === "completed" || operation === "interrupted")
    )
      native.set(key, operation);
  }
  const out: AcpItem[] = [];
  for (const item of items) {
    if (item.kind !== "collaboration") {
      out.push(item);
      continue;
    }
    const { agentKey, agentKeys, operation, label, summary, receiverLabels } =
      item.payload;
    if (agentKey && !agentKeys?.length) {
      const key = identity(item, agentKey);
      const end = native.get(key);
      if (end && end !== "started") {
        if (operation === "started") {
          const name = identities.get(key);
          out.push({
            ...item,
            payload: {
              ...item.payload,
              operation: end,
              label: label === "Subagent" && name ? name : label,
            },
          });
          continue;
        }
        if (
          (operation === "completed" || operation === "interrupted") &&
          !summary.trim()
        )
          continue;
      }
    }
    if (!agentKeys?.length) {
      out.push(item);
      continue;
    }
    const next = agentKeys.map(
      (key, index) =>
        (receiverLabels.length === agentKeys.length
          ? receiverLabels[index]?.trim()
          : "") ||
        identities.get(identity(item, key)) ||
        "",
    );
    out.push(
      next.some((value, index) => value !== receiverLabels[index])
        ? { ...item, payload: { ...item.payload, receiverLabels: next } }
        : item,
    );
  }
  return out;
}

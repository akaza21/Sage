import { create } from "zustand";
import { agentPaneStores } from "../shared/state/featureAdapters";

import type { AgentArtifactOwner } from "../domain/agentArtifact";
import type { AcpChatPage, AcpItem } from "../domain/acp";
import {
  sameAgentArtifactOwner,
  validAgentArtifactOwner,
} from "../domain/agentArtifact";

export type SubagentPaneTarget = {
  owner: AgentArtifactOwner;
  itemId: string;
  agentKey: string;
};

export type SubagentPaneTab = SubagentPaneTarget & {
  key: string;
  label: string;
};

export type SubagentPaneShowInput = SubagentPaneTarget & {
  label?: string;
};

const MAX_SUBAGENT_TABS_PER_OWNER = 8;
const MAX_SUBAGENT_TABS = 32;

function subagentTabKey(
  target: Pick<SubagentPaneTarget, "itemId" | "agentKey">,
): string {
  return `${target.itemId}\u0000${target.agentKey}`;
}

export function sameSubagentTarget(
  a: SubagentPaneTarget | null | undefined,
  b: SubagentPaneTarget | null | undefined,
): boolean {
  return Boolean(
    a &&
    b &&
    sameAgentArtifactOwner(a.owner, b.owner) &&
    a.itemId === b.itemId &&
    a.agentKey === b.agentKey,
  );
}

function cleanTabLabel(label: string | undefined): string {
  const trimmed = label?.trim() ?? "";
  return trimmed && trimmed !== "Subagent" ? trimmed : "";
}

function subagentLabelForTarget(
  page: AcpChatPage | null,
  target: SubagentPaneShowInput,
): string {
  const fallback = cleanTabLabel(target.label) || "Subagent";
  if (!page) return fallback;
  let item: Extract<AcpItem, { kind: "collaboration" }> | undefined;
  outer: for (const turn of page.turns) {
    for (const candidate of turn.items) {
      if (
        candidate.id === target.itemId &&
        candidate.kind === "collaboration"
      ) {
        item = candidate;
        break outer;
      }
    }
  }
  if (!item) return fallback;
  const keys =
    item.payload.agentKeys ??
    (item.payload.agentKey ? [item.payload.agentKey] : []);
  const index = keys.indexOf(target.agentKey);
  if (index >= 0) {
    const direct = cleanTabLabel(item.payload.receiverLabels[index]);
    if (direct) return direct;
  }
  if (item.payload.receiverLabels.length === 1) {
    const single = cleanTabLabel(item.payload.receiverLabels[0]);
    if (single) return single;
  }
  if (item.payload.operation === "started") {
    const started = cleanTabLabel(item.payload.label);
    if (started) return started;
  }
  return fallback;
}

export function attributedSubagentKey(
  item: Extract<AcpItem, { kind: "collaboration" }>,
  candidates: readonly (string | null | undefined)[],
): string | null {
  // One declared key (or the event's own key alone), never two conflicting.
  const { agentKey, agentKeys = [], agentStates } = item.payload;
  const key = candidates.length === 1 ? candidates[0] : null;
  const state = agentStates?.find(([id]) => id === key)?.[1];
  return key &&
    agentKeys.length < 2 &&
    key === (agentKeys[0] ?? agentKey) &&
    (!agentKey || agentKey === key) &&
    state !== "errored" &&
    state !== "notFound"
    ? key
    : null;
}

export function validFocusedSubagentPage(
  page: AcpChatPage | null,
  scope: {
    projectId: string;
    chatId: string;
    projectGeneration: string;
  } | null,
  projectId: string | null,
  chatId: string | null,
  generation: number,
  transitioning: boolean,
): boolean {
  return Boolean(
    !transitioning &&
    projectId &&
    chatId &&
    page &&
    scope &&
    page.projectId === projectId &&
    page.chatId === chatId &&
    scope.projectId === page.projectId &&
    scope.chatId === page.chatId &&
    scope.projectGeneration === String(generation),
  );
}

export function ownerFromFocusedPage(
  page: AcpChatPage | null,
  valid: boolean,
): AgentArtifactOwner | null {
  return valid && page?.currentSessionId
    ? {
        projectId: page.projectId,
        chatId: page.chatId,
        sessionId: page.currentSessionId,
      }
    : null;
}

export type ResolvedSubagentTab = SubagentPaneTab;

interface SubagentPaneStore {
  tabs: SubagentPaneTab[];
  open: SubagentPaneTarget | null;
  selected: boolean;
  openSeq: number;
  show: (target: SubagentPaneShowInput) => void;
  closeTab: (target: SubagentPaneTarget) => void;
  select: (selected: boolean) => void;
  clear: () => void;
}

export function subagentPaneForPage(
  target: SubagentPaneTarget | null,
  page: AcpChatPage | null,
): SubagentPaneTarget | null {
  if (
    !target ||
    !page ||
    target.owner.projectId !== page.projectId ||
    target.owner.chatId !== page.chatId
  )
    return null;
  const found = page.turns.some(
    (turn) =>
      turn.sessionId === target.owner.sessionId &&
      turn.items.some(
        (item) =>
          item.id === target.itemId &&
          item.kind === "collaboration" &&
          sameAgentArtifactOwner(target.owner, item) &&
          attributedSubagentKey(item, [target.agentKey]) === target.agentKey,
      ),
  );
  if (found) return target;
  // A grouped event names several children; route a key to its own spawn.
  const keyed = latestSubagentForPage(page, target.agentKey);
  return keyed?.owner.sessionId === target.owner.sessionId ? keyed : null;
}

export function subagentTabsForPage(
  tabs: readonly SubagentPaneTab[],
  page: AcpChatPage | null,
): ResolvedSubagentTab[] {
  if (!page) return [];
  const seen = new Set<string>();
  const resolved: ResolvedSubagentTab[] = [];
  for (const tab of tabs) {
    const valid = subagentPaneForPage(tab, page);
    if (!valid) continue;
    const key = subagentTabKey(valid);
    if (seen.has(key)) continue;
    seen.add(key);
    resolved.push({
      ...valid,
      key,
      label: subagentLabelForTarget(page, { ...valid, label: tab.label }),
    });
  }
  return resolved;
}

export function latestSubagentForPage(
  page: AcpChatPage | null,
  only?: string,
): SubagentPaneTarget | null {
  if (!page) return null;
  let remaining = 256;
  for (const turn of page.turns.slice(-128).reverse()) {
    for (const item of turn.items.slice(-remaining).reverse()) {
      remaining -= 1;
      if (item.kind !== "collaboration") continue;
      const keys = item.payload.agentKeys ?? [];
      const agentKey = attributedSubagentKey(item, [
        keys.length === 1 ? keys[0] : item.payload.agentKey,
      ]);
      if (!agentKey || (only && agentKey !== only)) continue;
      return {
        owner: {
          projectId: page.projectId,
          chatId: page.chatId,
          sessionId: turn.sessionId,
        },
        itemId: item.id,
        agentKey,
      };
    }
    if (remaining <= 0) break;
  }
  return null;
}

function toTarget(entry: SubagentPaneTarget): SubagentPaneTarget {
  return {
    owner: { ...entry.owner },
    itemId: entry.itemId,
    agentKey: entry.agentKey,
  };
}

export const useSubagentPaneStore = create<SubagentPaneStore>((set) => ({
  tabs: [],
  open: null,
  selected: false,
  openSeq: 0,
  show: (input) => {
    if (
      !validAgentArtifactOwner(input.owner) ||
      !input.itemId ||
      !input.agentKey
    )
      return;
    set((state) => {
      const target = toTarget(input);
      const key = subagentTabKey(target);
      const label = cleanTabLabel(input.label) || "Subagent";
      const existing = state.tabs.findIndex((entry) =>
        sameSubagentTarget(entry, target),
      );
      let nextTabs: SubagentPaneTab[];
      if (existing >= 0) {
        const current = state.tabs[existing];
        const nextLabel = cleanTabLabel(input.label) || current.label;
        nextTabs = state.tabs.map((entry, idx) =>
          idx === existing ? { ...entry, label: nextLabel } : entry,
        );
      } else {
        let ownerCount = 0;
        let firstOwnerIdx = -1;
        state.tabs.forEach((entry, idx) => {
          if (sameAgentArtifactOwner(entry.owner, target.owner)) {
            if (firstOwnerIdx < 0) firstOwnerIdx = idx;
            ownerCount++;
          }
        });
        let pruned =
          ownerCount >= MAX_SUBAGENT_TABS_PER_OWNER
            ? state.tabs.filter((_, idx) => idx !== firstOwnerIdx)
            : state.tabs;
        if (pruned.length >= MAX_SUBAGENT_TABS) {
          pruned = pruned.slice(pruned.length - MAX_SUBAGENT_TABS + 1);
        }
        nextTabs = [...pruned, { ...target, key, label }];
      }
      return {
        tabs: nextTabs,
        open: target,
        selected: true,
        openSeq: state.openSeq + 1,
      };
    });
  },
  closeTab: (target) => {
    set((state) => {
      const nextTabs = state.tabs.filter(
        (entry) => !sameSubagentTarget(entry, target),
      );
      if (!sameSubagentTarget(state.open, target)) {
        return { tabs: nextTabs };
      }
      let remainingOwnerTab: SubagentPaneTab | undefined;
      for (let i = nextTabs.length - 1; i >= 0; i -= 1) {
        if (sameAgentArtifactOwner(nextTabs[i].owner, target.owner)) {
          remainingOwnerTab = nextTabs[i];
          break;
        }
      }
      return {
        tabs: nextTabs,
        open: remainingOwnerTab ? toTarget(remainingOwnerTab) : null,
        selected: remainingOwnerTab ? state.selected : false,
      };
    });
  },
  select: (selected) => set({ selected }),
  clear: () => set({ tabs: [], open: null, selected: false, openSeq: 0 }),
}));

agentPaneStores.subagent = useSubagentPaneStore;

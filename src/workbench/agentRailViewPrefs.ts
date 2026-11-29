import { useEffect, useSyncExternalStore } from "react";

import { createSettingWriter } from "../app/settingWriteQueue";
import { invokeNative, isTauriRuntime } from "../ports/nativeInvoke";
import {
  AGENT_RAIL_ORDERINGS,
  AGENT_RAIL_ORGANIZE_MODES,
  type AgentRailChatFilter,
  type AgentRailOrdering,
  type AgentRailOrganizeMode,
  type AgentRailProjectSort,
} from "./agentRailStatusView";

export interface AgentRailViewPrefs {
  organize: AgentRailOrganizeMode;
  ordering: AgentRailOrdering;
  projectSort: AgentRailProjectSort;
  chatFilter: AgentRailChatFilter;
}

const DEFAULT_PREFS: AgentRailViewPrefs = {
  organize: "project",
  ordering: "recency",
  projectSort: "custom",
  chatFilter: "all",
};

const listeners = new Set<() => void>();
const collapsed = new Set<string>();

let prefs: AgentRailViewPrefs = DEFAULT_PREFS;
// Rust stores the layout choice (settings_store/agent_rail_view.rs); this
// module holds only its rendered projection.
const writes =
  createSettingWriter<Pick<AgentRailViewPrefs, "organize" | "ordering">>(
    DEFAULT_PREFS,
  );
let restoring: Promise<void> | null = null;
let restored = false;

function oneOf<T extends string>(
  values: ReadonlyArray<T>,
  value: unknown,
): value is T {
  return values.some((candidate) => candidate === value);
}

function admitPrefs(input: unknown): AgentRailViewPrefs {
  const { organize, ordering } =
    typeof input === "object" && input !== null
      ? (input as Record<string, unknown>)
      : {};
  return {
    organize: oneOf(AGENT_RAIL_ORGANIZE_MODES, organize)
      ? organize
      : DEFAULT_PREFS.organize,
    ordering: oneOf(AGENT_RAIL_ORDERINGS, ordering)
      ? ordering
      : DEFAULT_PREFS.ordering,
    projectSort: prefs.projectSort,
    chatFilter: prefs.chatFilter,
  };
}

type AgentRailViewField = "organize" | "ordering";
const editedWhileLoading = new Set<AgentRailViewField>();

export function restoreAgentRailViewPrefs(): Promise<void> {
  if (restored || !isTauriRuntime()) return Promise.resolve();
  restoring ??= invokeNative("agent_rail_view")
    .then((stored) => {
      restored = true;
      const next = admitPrefs(stored);
      writes.persisted(next);
      const merged = {
        organize: editedWhileLoading.has("organize")
          ? prefs.organize
          : next.organize,
        ordering: editedWhileLoading.has("ordering")
          ? prefs.ordering
          : next.ordering,
      };
      const reconcile = editedWhileLoading.size > 0;
      editedWhileLoading.clear();
      prefs = { ...prefs, ...merged };
      emit();
      if (reconcile) persist(merged);
    })
    .catch(() => {
      // A choice already made must not be lost on restart, so store it with the
      // defaults for the rest; with no pending choice, the next read tries
      // again.
      if (editedWhileLoading.size === 0) return;
      editedWhileLoading.clear();
      persist({ organize: prefs.organize, ordering: prefs.ordering }, () => {
        restored = true;
      });
    })
    .finally(() => {
      restoring = null;
    });
  return restoring;
}

function persist(
  view: Pick<AgentRailViewPrefs, AgentRailViewField>,
  onSaved?: () => void,
) {
  writes.write(
    view,
    async (value) => {
      await invokeNative("agent_rail_set_view", { view: value });
      onSaved?.();
    },
    (persisted) => {
      prefs = { ...prefs, ...persisted };
      emit();
    },
  );
}

function update(next: AgentRailViewPrefs, field: AgentRailViewField) {
  prefs = next;
  emit();
  if (!isTauriRuntime()) return;
  // Until the stored layout arrives, hold the write: the load merges this
  // choice and stores the result.
  if (!restored) {
    editedWhileLoading.add(field);
    void restoreAgentRailViewPrefs();
    return;
  }
  persist({ organize: next.organize, ordering: next.ordering });
}

function emit() {
  for (const listener of listeners) listener();
}

export function subscribeAgentRailViewPrefs(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function agentRailViewPrefs(): AgentRailViewPrefs {
  return prefs;
}

export function resetAgentRailViewPrefs() {
  prefs = DEFAULT_PREFS;
  restored = false;
  editedWhileLoading.clear();
  writes.persisted(DEFAULT_PREFS);
  collapsed.clear();
  emit();
}

function setPref<K extends AgentRailViewField>(
  field: K,
  value: AgentRailViewPrefs[K],
) {
  if (prefs[field] === value) return;
  update({ ...prefs, [field]: value }, field);
}

export function setAgentRailOrganize(organize: AgentRailOrganizeMode) {
  setPref("organize", organize);
}

export function setAgentRailOrdering(ordering: AgentRailOrdering) {
  setPref("ordering", ordering);
}

export function setAgentRailProjectSort(projectSort: AgentRailProjectSort) {
  if (prefs.projectSort === projectSort) return;
  prefs = { ...prefs, projectSort };
  emit();
}

export function setAgentRailChatFilter(chatFilter: AgentRailChatFilter) {
  if (prefs.chatFilter === chatFilter) return;
  prefs = { ...prefs, chatFilter };
  emit();
}

export function agentRailSectionCollapsed(id: string): boolean {
  return collapsed.has(id);
}

function emitSections() {
  prefs = { ...prefs };
  emit();
}

export function toggleAgentRailSection(id: string) {
  if (!collapsed.delete(id)) collapsed.add(id);
  emitSections();
}

export function expandAgentRailSection(id: string) {
  if (collapsed.delete(id)) emitSections();
}

export function useAgentRailViewPrefs(): AgentRailViewPrefs {
  useEffect(() => void restoreAgentRailViewPrefs(), []);
  return useSyncExternalStore(
    subscribeAgentRailViewPrefs,
    agentRailViewPrefs,
    agentRailViewPrefs,
  );
}

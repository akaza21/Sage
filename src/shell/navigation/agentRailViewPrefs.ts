import { useEffect, useSyncExternalStore } from "react";
import { createSettingWriter } from "../../app/settingWriteQueue";
import { useWorkbenchStore } from "../../app/store";
import { draftShownFor } from "../../features/chat/state/newChatDraftSlice";
import { invokeNative, isTauriRuntime } from "../../ports/nativeInvoke";
import {
  railChatIdIn,
  useSideChatState,
} from "../../shared/state/sideChatState";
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
  archivedOnly: boolean;
  showSubtitle: boolean;
  showTimestamps: boolean;
  showStatusBadges: boolean;
  autoPin: boolean;
}

type PersistedView = Pick<
  AgentRailViewPrefs,
  | "organize"
  | "ordering"
  | "showSubtitle"
  | "showTimestamps"
  | "showStatusBadges"
  | "autoPin"
>;
export type AgentRailViewField = keyof PersistedView;

const PERSISTED_DEFAULTS: PersistedView = {
  organize: "project",
  ordering: "recency",
  showSubtitle: false,
  showTimestamps: true,
  showStatusBadges: true,
  autoPin: false,
};
const DEFAULT_PREFS: AgentRailViewPrefs = {
  ...PERSISTED_DEFAULTS,
  projectSort: "custom",
  chatFilter: "all",
  archivedOnly: false,
};
const PERSISTED_KEYS = Object.keys(PERSISTED_DEFAULTS) as AgentRailViewField[];
const persistedSlice = (s: AgentRailViewPrefs): PersistedView =>
  Object.fromEntries(PERSISTED_KEYS.map((k) => [k, s[k]])) as PersistedView;

const listeners = new Set<() => void>();
const collapsed = new Set<string>();
const edited = new Set<AgentRailViewField>();
const writes = createSettingWriter<PersistedView>(PERSISTED_DEFAULTS);
let prefs: AgentRailViewPrefs = DEFAULT_PREFS;
let restoring: Promise<void> | null = null;
let restored = false;

const emit = () => listeners.forEach((l) => l());
const subscribe = (l: () => void) => (
  listeners.add(l),
  () => void listeners.delete(l)
);

function admitPrefs(input: unknown): PersistedView {
  const r =
    input && typeof input === "object"
      ? (input as Record<string, unknown>)
      : {};
  const out = { ...PERSISTED_DEFAULTS };
  if (AGENT_RAIL_ORGANIZE_MODES.includes(r.organize as AgentRailOrganizeMode))
    out.organize = r.organize as AgentRailOrganizeMode;
  if (AGENT_RAIL_ORDERINGS.includes(r.ordering as AgentRailOrdering))
    out.ordering = r.ordering as AgentRailOrdering;
  for (const k of PERSISTED_KEYS)
    if (typeof PERSISTED_DEFAULTS[k] === "boolean" && typeof r[k] === "boolean")
      (out as Record<string, unknown>)[k] = r[k];
  return out;
}

function persist(view: PersistedView, onSaved?: () => void) {
  writes.write(
    view,
    async (value) => {
      await invokeNative("agent_rail_set_view", { view: value });
      onSaved?.();
    },
    (p) => {
      prefs = { ...prefs, ...p };
      emit();
    },
  );
}

export function restoreAgentRailViewPrefs(): Promise<void> {
  if (restored || !isTauriRuntime()) return Promise.resolve();
  return (restoring ??= invokeNative("agent_rail_view")
    .then((stored) => {
      restored = true;
      const next = admitPrefs(stored);
      writes.persisted(next);
      const merged = { ...next };
      for (const f of edited) (merged as Record<string, unknown>)[f] = prefs[f];
      const dirty = edited.size > 0;
      edited.clear();
      prefs = { ...prefs, ...merged };
      emit();
      if (dirty) persist(merged);
    })
    .catch(() => {
      if (!edited.size) return;
      edited.clear();
      persist(persistedSlice(prefs), () => {
        restored = true;
      });
    })
    .finally(() => {
      restoring = null;
    }));
}

export const agentRailViewPrefs = () => prefs;

export function resetAgentRailViewPrefs() {
  prefs = DEFAULT_PREFS;
  restored = false;
  edited.clear();
  writes.persisted(PERSISTED_DEFAULTS);
  collapsed.clear();
  emit();
}

function applyField<K extends keyof AgentRailViewPrefs>(
  field: K,
  value: AgentRailViewPrefs[K],
) {
  if (prefs[field] === value) return false;
  prefs = { ...prefs, [field]: value };
  emit();
  return true;
}

export function setAgentRailPref<K extends AgentRailViewField>(
  field: K,
  value: AgentRailViewPrefs[K],
) {
  if (!applyField(field, value) || !isTauriRuntime()) return;
  if (!restored) {
    edited.add(field);
    void restoreAgentRailViewPrefs();
    return;
  }
  persist(persistedSlice(prefs));
}

export const setAgentRailOrganize = (v: AgentRailOrganizeMode) =>
  setAgentRailPref("organize", v);
export const setAgentRailOrdering = (v: AgentRailOrdering) =>
  setAgentRailPref("ordering", v);
export const setAgentRailSessionPref = <
  K extends "projectSort" | "chatFilter" | "archivedOnly",
>(
  field: K,
  value: AgentRailViewPrefs[K],
) => void applyField(field, value);

export const agentRailSectionCollapsed = (id: string) => collapsed.has(id);
export const toggleAgentRailSection = (id: string) => {
  if (!collapsed.delete(id)) collapsed.add(id);
  prefs = { ...prefs };
  emit();
};
export const expandAgentRailSection = (id: string) => {
  if (!collapsed.delete(id)) return;
  prefs = { ...prefs };
  emit();
};

export function useAgentRailViewPrefs(): AgentRailViewPrefs {
  useEffect(() => void restoreAgentRailViewPrefs(), []);
  return useSyncExternalStore(
    subscribe,
    agentRailViewPrefs,
    agentRailViewPrefs,
  );
}

export function useRailChatId(activeId: string | null) {
  const id = useSideChatState((state) => railChatIdIn(state.sides, activeId));
  return useWorkbenchStore((state) => draftShownFor(state, id)) ? null : id;
}

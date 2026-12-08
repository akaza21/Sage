import { create } from "zustand";
import {
  DEFAULT_OVERVIEW_SECTION_PREFERENCES,
  getAgentOverviewOpen,
  getOverviewSectionPreferences,
  listChatGoals,
  listOverviewTerminals,
  normalizePrUrl,
  resolveChatPullRequests,
  setAgentOverviewOpen,
  setOverviewSectionPreferences,
  stopOverviewTerminal,
  type ChatGoalRecord,
  type ChatPullRequest,
  type OverviewBackgroundTerminal,
  type OverviewSectionPreferences,
} from "../../services/overviewPreferences";

export { listOverviewTerminals, normalizePrUrl, stopOverviewTerminal };
export type { OverviewBackgroundTerminal };

const MAX_CACHED_CHATS = 32;
const MAX_CACHED_PRS = 256;

function setBounded<T>(
  map: Record<string, T>,
  key: string,
  value: T,
  max = MAX_CACHED_CHATS,
): Record<string, T> {
  const next: Record<string, T> = {};
  const keys = Object.keys(map).filter((k) => k !== key);
  const start = Math.max(0, keys.length - (max - 1));
  for (let i = start; i < keys.length; i += 1) {
    const k = keys[i]!;
    next[k] = map[k]!;
  }
  next[key] = value;
  return next;
}

export function subscribePrLookup(
  onChange: (lookup: (url: string) => ChatPullRequest | undefined) => void,
): () => void {
  const make = (map: Record<string, ChatPullRequest>) => (url: string) => {
    const key = normalizePrUrl(url);
    const pr = key ? map[key] : undefined;
    return pr && pr.state !== "unknown" ? pr : undefined;
  };
  let prev = useOverviewStore.getState().prByUrl;
  onChange(make(prev));
  return useOverviewStore.subscribe((s) => {
    if (s.prByUrl === prev) return;
    prev = s.prByUrl;
    onChange(make(prev));
  });
}

let prefSeq = 0;
let prefsInFlight: Promise<void> | null = null;

interface OverviewStoreState {
  loadedPreferences: boolean;
  preferences: OverviewSectionPreferences;
  openByChat: Record<string, boolean>;
  goalsByChat: Record<string, readonly ChatGoalRecord[]>;
  prsByChat: Record<string, readonly ChatPullRequest[]>;
  prByUrl: Record<string, ChatPullRequest>;
  loadPreferences: () => Promise<void>;
  updatePreferences: (
    patch: Partial<OverviewSectionPreferences>,
  ) => Promise<void>;
  loadChatOverviewOpen: (chatId: string) => Promise<boolean | null>;
  setChatOverviewOpen: (chatId: string, open: boolean) => Promise<void>;
  refreshChatGoals: (chatId: string) => Promise<void>;
  refreshChatPullRequests: (
    chatId: string,
    urls: readonly string[],
  ) => Promise<void>;
}

export const useOverviewStore = create<OverviewStoreState>((set, get) => ({
  loadedPreferences: false,
  preferences: { ...DEFAULT_OVERVIEW_SECTION_PREFERENCES },
  openByChat: {},
  goalsByChat: {},
  prsByChat: {},
  prByUrl: {},

  async loadPreferences() {
    if (get().loadedPreferences) return;
    if (prefsInFlight) return prefsInFlight;
    const seq = prefSeq;
    prefsInFlight = (async () => {
      const preferences = await getOverviewSectionPreferences();
      if (!preferences) return;
      if (prefSeq === seq) set({ preferences, loadedPreferences: true });
      else set({ loadedPreferences: true });
    })().finally(() => {
      prefsInFlight = null;
    });
    return prefsInFlight;
  },

  async updatePreferences(patch) {
    const seq = ++prefSeq;
    const next = { ...get().preferences, ...patch };
    set({ preferences: next, loadedPreferences: true });
    try {
      const saved = await setOverviewSectionPreferences(next);
      if (prefSeq === seq) set({ preferences: saved });
    } catch {
      // Keep optimistic state if write fails.
    }
  },

  async loadChatOverviewOpen(chatId) {
    if (!chatId) return null;
    const cached = get().openByChat[chatId];
    if (cached !== undefined) return cached;
    const saved = await getAgentOverviewOpen(chatId);
    if (saved !== null) {
      set((state) =>
        state.openByChat[chatId] !== undefined
          ? state
          : { openByChat: setBounded(state.openByChat, chatId, saved) },
      );
    }
    return get().openByChat[chatId] ?? saved;
  },

  async setChatOverviewOpen(chatId, open) {
    if (!chatId) return;
    set((state) => ({
      openByChat: setBounded(state.openByChat, chatId, open),
    }));
    await setAgentOverviewOpen(chatId, open);
  },

  async refreshChatGoals(chatId) {
    if (!chatId) return;
    const goals = await listChatGoals(chatId);
    set((state) => ({
      goalsByChat: setBounded(state.goalsByChat, chatId, goals),
    }));
  },

  async refreshChatPullRequests(chatId, urls) {
    if (!chatId) return;
    const prs = await resolveChatPullRequests(chatId, urls);
    if (!prs.length) return;
    set((state) => {
      let nextByUrl = state.prByUrl;
      for (const pr of prs) {
        const key = normalizePrUrl(pr.url);
        if (key) nextByUrl = setBounded(nextByUrl, key, pr, MAX_CACHED_PRS);
      }
      return {
        prsByChat: setBounded(state.prsByChat, chatId, prs),
        prByUrl: nextByUrl,
      };
    });
  },
}));

export function subscribeOverviewPanel(
  _chatId: string,
  allowDock: boolean,
  onPrefs: (prefs: OverviewSectionPreferences) => void,
  onDocked: (docked: boolean) => void,
): () => void {
  const checkDock = () =>
    allowDock &&
    innerWidth >= 1100 &&
    !document.querySelector(".agent-artifact-pane");
  onPrefs(useOverviewStore.getState().preferences);
  onDocked(checkDock());
  const unsub = useOverviewStore.subscribe((s) => onPrefs(s.preferences));
  void useOverviewStore.getState().loadPreferences();
  const onResize = () => onDocked(checkDock());
  addEventListener("resize", onResize);
  const body = document.querySelector(".workbench--agent .workbench__body");
  const observer =
    body && typeof MutationObserver !== "undefined"
      ? new MutationObserver(onResize)
      : null;
  observer?.observe(body!, { childList: true });
  return () => {
    unsub();
    removeEventListener("resize", onResize);
    observer?.disconnect();
  };
}

export function attachOverviewHeader(
  chatId: string,
  draft: boolean,
  setOpen: (updater: boolean | ((prev: boolean) => boolean)) => void,
): () => void {
  if (!chatId) return () => undefined;
  let live = true;
  if (!draft) {
    void useOverviewStore
      .getState()
      .loadChatOverviewOpen(chatId)
      .then((saved) => {
        if (live && saved === true) setOpen(true);
      })
      .catch(() => undefined);
  }
  const onKeyDown = (event: KeyboardEvent) => {
    if (
      event.repeat ||
      event.isComposing ||
      event.getModifierState("AltGraph") ||
      !(event.ctrlKey || event.metaKey) ||
      !event.altKey ||
      event.key.toLowerCase() !== "o"
    )
      return;
    event.preventDefault();
    const cur = useOverviewStore.getState().openByChat[chatId] ?? false;
    const next = !cur;
    setOpen(next);
    void useOverviewStore.getState().setChatOverviewOpen(chatId, next);
  };
  const onOpen = (event: Event) => {
    const id = (event as CustomEvent<unknown>).detail;
    if (typeof id === "string" && id === chatId) setOpen(true);
  };
  addEventListener("keydown", onKeyDown);
  addEventListener("sage:open-overview", onOpen);
  return () => {
    live = false;
    removeEventListener("keydown", onKeyDown);
    removeEventListener("sage:open-overview", onOpen);
  };
}

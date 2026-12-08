import { create } from "zustand";
import {
  DEFAULT_OVERVIEW_SECTION_PREFERENCES,
  getAgentOverviewOpen,
  getOverviewSectionPreferences,
  listChatGoals,
  listOverviewTerminals,
  resolveChatPullRequests,
  setAgentOverviewOpen,
  setOverviewSectionPreferences,
  stopOverviewTerminal,
  type ChatGoalRecord,
  type ChatPullRequest,
  type OverviewBackgroundTerminal,
  type OverviewSectionPreferences,
} from "../../services/overviewPreferences";

export { listOverviewTerminals, stopOverviewTerminal };
export type { OverviewBackgroundTerminal };

const MAX_CACHED_CHATS = 32;

function trimRecord<T>(map: Record<string, T>): Record<string, T> {
  const keys = Object.keys(map);
  if (keys.length <= MAX_CACHED_CHATS) return map;
  const next: Record<string, T> = {};
  for (const key of keys.slice(keys.length - MAX_CACHED_CHATS)) {
    next[key] = map[key]!;
  }
  return next;
}

export function normalizePrUrl(raw: string): string | null {
  const match =
    /^https?:\/\/github\.com\/([^/\s]+\/[^/\s]+)\/pull\/(\d+)/i.exec(
      raw.trim(),
    );
  return match ? `https://github.com/${match[1]}/pull/${match[2]}` : null;
}

export function subscribePrLookup(
  onChange: (lookup: (url: string) => ChatPullRequest | undefined) => void,
): () => void {
  const make = (map: Record<string, ChatPullRequest>) => (url: string) => {
    const key = normalizePrUrl(url);
    const pr = key ? map[key] : undefined;
    return pr && pr.state !== "unknown" ? pr : undefined;
  };
  onChange(make(useOverviewStore.getState().prByUrl));
  return useOverviewStore.subscribe((s) => onChange(make(s.prByUrl)));
}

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
  preferences: DEFAULT_OVERVIEW_SECTION_PREFERENCES,
  openByChat: {},
  goalsByChat: {},
  prsByChat: {},
  prByUrl: {},

  async loadPreferences() {
    if (get().loadedPreferences) return;
    set({ loadedPreferences: true });
    const preferences = await getOverviewSectionPreferences();
    set({ preferences });
  },

  async updatePreferences(patch) {
    const next = { ...get().preferences, ...patch };
    set({ preferences: next, loadedPreferences: true });
    try {
      const saved = await setOverviewSectionPreferences(next);
      set({ preferences: saved });
    } catch {
      // Keep optimistic state when running outside Tauri.
    }
  },

  async loadChatOverviewOpen(chatId) {
    if (!chatId) return null;
    const cached = get().openByChat[chatId];
    if (cached !== undefined) return cached;
    const saved = await getAgentOverviewOpen(chatId);
    if (saved !== null) {
      set((state) => ({
        openByChat: trimRecord({ ...state.openByChat, [chatId]: saved }),
      }));
    }
    return saved;
  },

  async setChatOverviewOpen(chatId, open) {
    if (!chatId) return;
    set((state) => ({
      openByChat: trimRecord({ ...state.openByChat, [chatId]: open }),
    }));
    await setAgentOverviewOpen(chatId, open);
  },

  async refreshChatGoals(chatId) {
    if (!chatId) return;
    const goals = await listChatGoals(chatId);
    set((state) => ({
      goalsByChat: trimRecord({ ...state.goalsByChat, [chatId]: goals }),
    }));
  },

  async refreshChatPullRequests(chatId, urls) {
    if (!chatId) return;
    const prs = await resolveChatPullRequests(chatId, urls);
    if (!prs.length) return;
    set((state) => {
      const nextByUrl = { ...state.prByUrl };
      for (const pr of prs) {
        const key = normalizePrUrl(pr.url);
        if (key) nextByUrl[key] = pr;
      }
      return {
        prsByChat: trimRecord({ ...state.prsByChat, [chatId]: prs }),
        prByUrl: trimRecord(nextByUrl),
      };
    });
  },
}));

export function subscribeOverviewPanel(
  chatId: string,
  allowDock: boolean,
  onPrefs: (prefs: OverviewSectionPreferences) => void,
  onDocked: (docked: boolean) => void,
): () => void {
  const checkDock = () =>
    allowDock &&
    innerWidth >= 1100 &&
    !document.querySelector(".agent-right-pane");
  if (chatId)
    void useOverviewStore.getState().setChatOverviewOpen(chatId, true);
  onPrefs(useOverviewStore.getState().preferences);
  onDocked(checkDock());
  const unsub = useOverviewStore.subscribe((s) => onPrefs(s.preferences));
  void useOverviewStore.getState().loadPreferences();
  const onResize = () => onDocked(checkDock());
  addEventListener("resize", onResize);
  return () => {
    unsub();
    removeEventListener("resize", onResize);
  };
}

export function attachOverviewHeader(
  chatId: string,
  draft: boolean,
  setOpen: (updater: boolean | ((prev: boolean) => boolean)) => void,
): () => void {
  let live = true;
  if (chatId && !draft) {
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
      (event.ctrlKey || event.metaKey) &&
      event.altKey &&
      event.key.toLowerCase() === "o"
    ) {
      event.preventDefault();
      setOpen((prev) => {
        const next = !prev;
        if (chatId) {
          void useOverviewStore.getState().setChatOverviewOpen(chatId, next);
        }
        return next;
      });
    }
  };
  const onOpen = (event: Event) => {
    const id = (event as CustomEvent<string>).detail;
    if (!id || id === chatId) setOpen(true);
  };
  addEventListener("keydown", onKeyDown);
  addEventListener("sage:open-overview", onOpen);
  return () => {
    live = false;
    removeEventListener("keydown", onKeyDown);
    removeEventListener("sage:open-overview", onOpen);
  };
}

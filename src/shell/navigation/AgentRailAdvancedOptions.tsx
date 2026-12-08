import { dispatchPinChat } from "../state/railLazySelectors";
import {
  readProjectList,
  readUnscopedChats,
  readWorkbenchTabs,
  useArchivedChats,
  useChatUiById,
  useOpenProject,
  useProjectTransitioning,
  useWorkbenchTabs,
} from "../../app/workbenchReads";
import { useEffect, useRef, type ReactNode } from "react";
import { markChatRead, useChatReadMarks } from "../../features/chat";
import { LazyModuleBoundary } from "../../ui/LazyModuleBoundary";
import { Check, Info } from "../../ui/leanIcons";
import type { MenuSubmenu as MenuSubmenuType } from "../../ui/MenuSubmenu";
import type { SubmenuGrace } from "../../ui/submenuGrace";
import type { AgentRailChatItem, AgentRailProjectGroup } from "./agentChatRail";
import { sessionRailLive } from "../../features/chat";
import { lazyParts } from "../../ui/lazyPartsFactory";
import type * as RecentChatsChunk from "./AgentRecentChats";
import type { AgentRailSection as AgentRailSectionType } from "./AgentRailSection";
import {
  compareAgentRailViewChats,
  matchesAgentRailFilter,
  type AgentRailChatFilter,
  type AgentRailProjectSort,
} from "./agentRailStatusView";
import {
  setAgentRailPref,
  setAgentRailSessionPref,
  useAgentRailViewPrefs,
} from "./agentRailViewPrefs";

const loadArchivedChatList = () => import("./ArchivedChatList");
const RecentChatsPart = lazyParts<typeof RecentChatsChunk>(
  () => import("./AgentRecentChats"),
);

const ITEM_CLASS = "menu-item agent-rail-options__item";
const SUBMENU_CLASS = "agent-rail-options__menu agent-rail-options__submenu";

const PROJECT_SORT_CHOICES: ReadonlyArray<
  readonly [AgentRailProjectSort, string]
> = [
  ["custom", "Custom Order"],
  ["name", "Name"],
  ["recent", "Last Updated"],
];

const FILTER_CHOICES: ReadonlyArray<readonly [AgentRailChatFilter, string]> = [
  ["all", "All"],
  ["unread", "Unread"],
  ["active", "Active"],
];

function allRailChats() {
  const projects = readProjectList();
  const unscopedChats = readUnscopedChats();
  const tabs = readWorkbenchTabs();
  return [
    ...tabs.filter((t) => t.kind === "chat"),
    ...[...projects, ...unscopedChats].flatMap((g) => g.railChats ?? []),
  ];
}

function markAllChatsRead() {
  const now = Date.now();
  for (const chat of allRailChats()) {
    markChatRead(chat.id, Math.max(now, chat.updatedAt ?? 0));
  }
}

export function AgentRailAdvancedOptions({
  MenuSubmenu,
  submenu,
  setSubmenu,
  grace,
  onCloseAndRestoreFocus,
}: {
  MenuSubmenu: typeof MenuSubmenuType;
  submenu: string | null;
  setSubmenu: (next: string | null) => void;
  grace: SubmenuGrace;
  onCloseAndRestoreFocus: () => void;
}) {
  const prefs = useAgentRailViewPrefs();
  const readMarks = useChatReadMarks();
  const hasUnread = allRailChats().some((chat) =>
    matchesAgentRailFilter(chat, "unread", readMarks),
  );
  const sub = (id: string) => ({
    className: ITEM_CLASS,
    menuClassName: SUBMENU_CLASS,
    open: submenu === id,
    onOpenChange: (open: boolean) => setSubmenu(open ? id : null),
    grace,
  });
  const pick =
    <T extends string>(setter: (value: T) => void) =>
    (value: T) => {
      setter(value);
      onCloseAndRestoreFocus();
    };
  return (
    <>
      <hr className="agent-rail-options__sep" />
      <MenuSubmenu
        label="Filters"
        detail={
          prefs.chatFilter === "all"
            ? undefined
            : (FILTER_CHOICES.find(([v]) => v === prefs.chatFilter)?.[1] ??
              prefs.chatFilter)
        }
        {...sub("filter")}
      >
        {FILTER_CHOICES.map(([value, label]) => (
          <button
            key={value}
            className={ITEM_CLASS}
            type="button"
            role="menuitemradio"
            tabIndex={-1}
            aria-checked={prefs.chatFilter === value}
            onClick={() =>
              pick((v: AgentRailChatFilter) =>
                setAgentRailSessionPref("chatFilter", v),
              )(value)
            }
          >
            <span>{label}</span>
            {prefs.chatFilter === value ? (
              <Check
                className="agent-rail-options__trailing"
                size={14}
                aria-hidden="true"
              />
            ) : null}
          </button>
        ))}
      </MenuSubmenu>
      <MenuSubmenu label="Subtitle" {...sub("subtitle")}>
        <AdvSwitchRow
          label="Project + Worktree"
          checked={prefs.showSubtitle}
          onToggle={() => setAgentRailPref("showSubtitle", !prefs.showSubtitle)}
        />
      </MenuSubmenu>
      <MenuSubmenu label="Decorations" {...sub("decorations")}>
        <AdvSwitchRow
          label="Timestamps"
          checked={prefs.showTimestamps}
          onToggle={() =>
            setAgentRailPref("showTimestamps", !prefs.showTimestamps)
          }
        />
        <AdvSwitchRow
          label="Status Badges"
          checked={prefs.showStatusBadges}
          onToggle={() =>
            setAgentRailPref("showStatusBadges", !prefs.showStatusBadges)
          }
        />
      </MenuSubmenu>
      <MenuSubmenu
        label="Sort Projects"
        detail={
          PROJECT_SORT_CHOICES.find(([v]) => v === prefs.projectSort)?.[1] ??
          prefs.projectSort
        }
        {...sub("projectSort")}
      >
        {PROJECT_SORT_CHOICES.map(([value, label]) => (
          <button
            key={value}
            className={ITEM_CLASS}
            type="button"
            role="menuitemradio"
            tabIndex={-1}
            aria-checked={prefs.projectSort === value}
            onClick={() =>
              pick((v: AgentRailProjectSort) =>
                setAgentRailSessionPref("projectSort", v),
              )(value)
            }
          >
            <span>{label}</span>
            {prefs.projectSort === value ? (
              <Check
                className="agent-rail-options__trailing"
                size={14}
                aria-hidden="true"
              />
            ) : null}
          </button>
        ))}
      </MenuSubmenu>
      <AdvSwitchRow
        label="Auto Pin"
        hint="Automatically pin chats when you send a message"
        checked={prefs.autoPin}
        onToggle={() => setAgentRailPref("autoPin", !prefs.autoPin)}
      />
      <button
        className={ITEM_CLASS}
        type="button"
        role="menuitem"
        tabIndex={-1}
        disabled={!hasUnread}
        onClick={() => {
          markAllChatsRead();
          onCloseAndRestoreFocus();
        }}
      >
        <span>Mark All as Read</span>
      </button>
    </>
  );
}

function AdvSwitchRow({
  label,
  hint,
  checked,
  onToggle,
}: {
  label: string;
  hint?: string;
  checked: boolean;
  onToggle: () => void;
}) {
  return (
    <button
      className={ITEM_CLASS}
      type="button"
      role="menuitemcheckbox"
      tabIndex={-1}
      aria-checked={checked}
      title={hint}
      onClick={onToggle}
    >
      <span>{label}</span>
      {hint ? (
        <Info
          className="agent-rail-options__info"
          size={13}
          aria-hidden="true"
        />
      ) : null}
      <span className="agent-rail-options__switch" aria-hidden="true" />
    </button>
  );
}

export function AgentRailSpecialView({
  mode,
  Section,
  groups,
  items,
  archived,
  currentProjectId,
  currentBranch,
  showSubtitle,
  onSearchMore,
  actions,
}: {
  mode: "recent" | "archived" | "status";
  Section: typeof AgentRailSectionType;
  groups: AgentRailProjectGroup[];
  items: ReadonlyArray<AgentRailChatItem>;
  archived: AgentRailProjectGroup[];
  currentProjectId: string | null;
  currentBranch?: string | null;
  showSubtitle: boolean;
  onSearchMore?: () => void;
  actions: ReactNode;
}) {
  const activeArchived = useArchivedChats();
  if (mode === "recent") {
    const byRecency = [...items].sort((l, r) =>
      compareAgentRailViewChats(l.chat, r.chat, "recency"),
    );
    return (
      <Section id="recent-all" label="Recent chats" collapsible={false}>
        <RecentChatsPart
          part="AgentRecentChats"
          items={byRecency}
          currentProjectId={currentProjectId}
          onSearchMore={onSearchMore}
        />
      </Section>
    );
  }
  if (mode === "archived") {
    const archivedFor = (g: AgentRailProjectGroup) =>
      g.id === currentProjectId ? activeArchived : g.archived;
    const list = groups.filter((g) => archivedFor(g).length > 0);
    return (
      <Section
        id="archived-only"
        label="Archived"
        collapsible={false}
        actions={actions}
      >
        {list.length > 0 ? (
          <div className="agent-rail-flat-list">
            {list.map((g) => (
              <LazyModuleBoundary
                key={g.id}
                load={loadArchivedChatList}
                label="Archived chats"
                fallback={null}
                render={(List) => (
                  <List
                    projectId={g.id}
                    chats={archivedFor(g)}
                    defaultOpen
                    label={g.name}
                  />
                )}
              />
            ))}
          </div>
        ) : (
          <p className="project-empty-copy">No archived chats.</p>
        )}
      </Section>
    );
  }
  const running = items.filter((item) => sessionRailLive(item.chat.status));
  const idle = items.filter((item) => !sessionRailLive(item.chat.status));
  const listProps = { currentProjectId, currentBranch, showSubtitle };
  return (
    <>
      {running.length > 0 ? (
        <Section id="status:running" label="Running" actions={actions}>
          <RecentChatsPart
            part="AgentRecentChats"
            items={running}
            {...listProps}
          />
        </Section>
      ) : null}
      <Section
        id="status:idle"
        label="Idle"
        actions={running.length === 0 ? actions : undefined}
      >
        {idle.length > 0 ? (
          <RecentChatsPart
            part="AgentRecentChats"
            items={idle}
            groups={archived}
            onSearchMore={onSearchMore}
            {...listProps}
          />
        ) : (
          <p className="project-empty-copy">No idle chats.</p>
        )}
      </Section>
    </>
  );
}

export function AgentRailAutoPinWatcher() {
  const project = useOpenProject();
  const projectTransitioning = useProjectTransitioning();
  const tabs = useWorkbenchTabs();
  const chatUiById = useChatUiById();
  const seen = useRef(new Set<string>());
  useEffect(() => {
    if (!project || projectTransitioning) return;
    const candidate = tabs.find(
      (t) =>
        t.kind === "chat" &&
        !t.pinned &&
        !seen.current.has(t.id) &&
        (t.status === "working" || chatUiById[t.id]?.sending),
    );
    if (!candidate) return;
    seen.current.add(candidate.id);
    if (seen.current.size > 128) {
      const first = seen.current.values().next().value;
      if (first) seen.current.delete(first);
    }
    void dispatchPinChat(candidate.id, project.id);
  }, [project, projectTransitioning, tabs, chatUiById]);
  return null;
}

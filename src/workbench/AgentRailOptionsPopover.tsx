import { useState, type ComponentType, type RefObject } from "react";

import { useWorkbenchStore } from "../app/store";
import { markChatRead } from "../features/chat/acp/chatReadMarks";
import { useAgentSettingsState } from "../features/settings/agentSettingsState";
import { Check, FolderOpen } from "../ui/leanIcons";
import { lucideIcon } from "../ui/leanIconCore";

const List = /* @__PURE__ */ lucideIcon("list", [
  "M3 5h.01",
  "M3 12h.01",
  "M3 19h.01",
  "M8 5h13",
  "M8 12h13",
  "M8 19h13",
]);
import { MenuPopover } from "../ui/MenuPopover";
import { MenuSubmenu } from "../ui/MenuSubmenu";
import { useSubmenuGrace } from "../ui/submenuGrace";
import type {
  AgentRailChatFilter,
  AgentRailOrdering,
  AgentRailOrganizeMode,
  AgentRailProjectSort,
} from "./agentRailStatusView";
import {
  setAgentRailChatFilter,
  setAgentRailOrdering,
  setAgentRailOrganize,
  setAgentRailProjectSort,
  useAgentRailViewPrefs,
} from "./agentRailViewPrefs";

type IconComponent = ComponentType<{ size?: number; "aria-hidden"?: "true" }>;

interface Choice<T extends string> {
  value: T;
  label: string;
  icon?: IconComponent;
}

const ORGANIZE_CHOICES: ReadonlyArray<Choice<AgentRailOrganizeMode>> = [
  { value: "project", label: "Project", icon: FolderOpen },
  { value: "list", label: "None", icon: List },
];

const ORDERING_CHOICES: ReadonlyArray<Choice<AgentRailOrdering>> = [
  { value: "recency", label: "Last Updated" },
  { value: "manual", label: "Manual Order" },
];

const PROJECT_SORT_CHOICES: ReadonlyArray<Choice<AgentRailProjectSort>> = [
  { value: "custom", label: "Custom Order" },
  { value: "name", label: "Name" },
  { value: "recent", label: "Last Updated" },
];

const FILTER_CHOICES: ReadonlyArray<Choice<AgentRailChatFilter>> = [
  { value: "all", label: "All" },
  { value: "unread", label: "Unread" },
  { value: "active", label: "Active" },
];

type Submenu = "organize" | "ordering" | "projectSort" | "filter";

function choiceLabel<T extends string>(
  choices: ReadonlyArray<Choice<T>>,
  value: T,
) {
  return choices.find((item) => item.value === value)?.label ?? value;
}

function markAllChatsRead() {
  const { projects, unscopedChats } = useWorkbenchStore.getState();
  const now = Date.now();
  for (const group of [...projects, ...unscopedChats]) {
    for (const chat of group.railChats ?? []) {
      markChatRead(chat.id, Math.max(now, chat.updatedAt ?? 0));
    }
  }
}

export function AgentRailOptionsPopover({
  menuId,
  openingFocus,
  triggerRef,
  onDismiss,
  onCloseAndRestoreFocus,
}: {
  menuId: string;
  openingFocus: "first" | "last";
  triggerRef: RefObject<HTMLButtonElement | null>;
  onDismiss: () => void;
  onCloseAndRestoreFocus: () => void;
}) {
  const prefs = useAgentRailViewPrefs();
  const [submenu, setSubmenu] = useState<Submenu | null>(null);
  const grace = useSubmenuGrace();
  return (
    <MenuPopover
      id={menuId}
      open
      ariaLabel="Sidebar options"
      className="agent-rail-options__menu"
      initialFocus={openingFocus}
      placement="below-start"
      triggerRef={triggerRef}
      onDismiss={onDismiss}
    >
      <MenuSubmenu
        label="Group By"
        detail={choiceLabel(ORGANIZE_CHOICES, prefs.organize)}
        className={ITEM_CLASS}
        menuClassName={SUBMENU_CLASS}
        open={submenu === "organize"}
        onOpenChange={(open) => setSubmenu(open ? "organize" : null)}
        grace={grace}
      >
        <Choices
          choices={ORGANIZE_CHOICES}
          selected={prefs.organize}
          onSelect={(value) => {
            setAgentRailOrganize(value);
            onCloseAndRestoreFocus();
          }}
        />
      </MenuSubmenu>
      <MenuSubmenu
        label="Sort Conversations"
        detail={choiceLabel(ORDERING_CHOICES, prefs.ordering)}
        className={ITEM_CLASS}
        menuClassName={SUBMENU_CLASS}
        open={submenu === "ordering"}
        onOpenChange={(open) => setSubmenu(open ? "ordering" : null)}
        grace={grace}
      >
        <Choices
          choices={ORDERING_CHOICES}
          selected={prefs.ordering}
          onSelect={(value) => {
            setAgentRailOrdering(value);
            onCloseAndRestoreFocus();
          }}
        />
      </MenuSubmenu>
      <MenuSubmenu
        label="Sort Projects"
        detail={choiceLabel(PROJECT_SORT_CHOICES, prefs.projectSort)}
        className={ITEM_CLASS}
        menuClassName={SUBMENU_CLASS}
        open={submenu === "projectSort"}
        onOpenChange={(open) => setSubmenu(open ? "projectSort" : null)}
        grace={grace}
      >
        <Choices
          choices={PROJECT_SORT_CHOICES}
          selected={prefs.projectSort}
          onSelect={(value) => {
            setAgentRailProjectSort(value);
            onCloseAndRestoreFocus();
          }}
        />
      </MenuSubmenu>
      <hr className="agent-rail-options__sep" />
      <MenuSubmenu
        label="Filter"
        detail={
          prefs.chatFilter === "all"
            ? undefined
            : choiceLabel(FILTER_CHOICES, prefs.chatFilter)
        }
        className={ITEM_CLASS}
        menuClassName={SUBMENU_CLASS}
        open={submenu === "filter"}
        onOpenChange={(open) => setSubmenu(open ? "filter" : null)}
        grace={grace}
      >
        <Choices
          choices={FILTER_CHOICES}
          selected={prefs.chatFilter}
          onSelect={(value) => {
            setAgentRailChatFilter(value);
            onCloseAndRestoreFocus();
          }}
        />
      </MenuSubmenu>
      <button
        className={ITEM_CLASS}
        type="button"
        role="menuitem"
        tabIndex={-1}
        onClick={() => {
          onDismiss();
          useAgentSettingsState.getState().open("Archived chats");
        }}
      >
        <span>Archived Only</span>
      </button>
      <hr className="agent-rail-options__sep" />
      <button
        className={ITEM_CLASS}
        type="button"
        role="menuitem"
        tabIndex={-1}
        onClick={() => {
          markAllChatsRead();
          onCloseAndRestoreFocus();
        }}
      >
        <span>Mark All as Read</span>
      </button>
    </MenuPopover>
  );
}

const ITEM_CLASS = "menu-item agent-rail-options__item";
const SUBMENU_CLASS = "agent-rail-options__menu agent-rail-options__submenu";

function Choices<T extends string>({
  choices,
  selected,
  onSelect,
}: {
  choices: ReadonlyArray<Choice<T>>;
  selected: T;
  onSelect: (value: T) => void;
}) {
  return choices.map(({ value, label, icon: ChoiceIcon }) => (
    <button
      key={value}
      className={ITEM_CLASS}
      type="button"
      role="menuitemradio"
      tabIndex={-1}
      aria-checked={selected === value}
      onClick={() => onSelect(value)}
    >
      {ChoiceIcon ? <ChoiceIcon size={14} aria-hidden="true" /> : null}
      <span>{label}</span>
      {selected === value ? (
        <Check
          className="agent-rail-options__trailing"
          size={14}
          aria-hidden="true"
        />
      ) : null}
    </button>
  ));
}

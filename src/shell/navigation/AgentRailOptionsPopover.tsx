import { useState, type RefObject } from "react";

import { lazyParts } from "../../ui/lazyPartsFactory";
import { Check, ChevronDown } from "../../ui/leanIcons";
import { MenuPopover } from "../../ui/MenuPopover";
import { MenuSubmenu } from "../../ui/MenuSubmenu";
import { useSubmenuGrace } from "../../ui/submenuGrace";
import type * as AdvancedChunk from "./AgentRailAdvancedOptions";
import {
  setAgentRailOrdering,
  setAgentRailOrganize,
  setAgentRailSessionPref,
  useAgentRailViewPrefs,
} from "./agentRailViewPrefs";

const AdvancedPart = lazyParts<typeof AdvancedChunk>(
  () => import("./AgentRailAdvancedOptions"),
);

const ITEM = "menu-item agent-rail-options__item";
const SUBMENU = "agent-rail-options__menu agent-rail-options__submenu";

const ORGANIZE = [
  ["project", "Project"],
  ["status", "Status"],
  ["list", "None"],
] as const;

const ORDERING = [
  ["recency", "Last Updated"],
  ["manual", "Manual Order"],
] as const;

export function AgentRailOptionsPopover({
  menuId,
  openingFocus,
  triggerRef,
  onDismiss,
}: {
  menuId: string;
  openingFocus: "first" | "last";
  triggerRef: RefObject<HTMLButtonElement | null>;
  onDismiss: () => void;
}) {
  const onCloseAndRestoreFocus = () => {
    onDismiss();
    queueMicrotask(() => triggerRef.current?.focus());
    requestAnimationFrame(() => {
      if (triggerRef.current?.isConnected) return;
      document
        .querySelector<HTMLElement>(
          ".project-sidebar .agent-rail-options__trigger",
        )
        ?.focus();
    });
  };
  const prefs = useAgentRailViewPrefs();
  const [submenu, setSubmenu] = useState<string | null>(null);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const grace = useSubmenuGrace();
  const menus = [
    ["organize", "Group By", ORGANIZE, prefs.organize, setAgentRailOrganize],
    ["ordering", "Sort By", ORDERING, prefs.ordering, setAgentRailOrdering],
  ] as const;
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
      {menus.map(([id, label, choices, selected, set]) => (
        <MenuSubmenu
          key={id}
          label={label}
          detail={choices.find(([v]) => v === selected)?.[1] ?? selected}
          className={ITEM}
          menuClassName={SUBMENU}
          open={submenu === id}
          onOpenChange={(open) => setSubmenu(open ? id : null)}
          grace={grace}
        >
          {choices.map(([value, text]) => (
            <button
              key={value}
              className={ITEM}
              type="button"
              role="menuitemradio"
              tabIndex={-1}
              aria-checked={selected === value}
              onClick={() => {
                (set as (v: string) => void)(value);
                onCloseAndRestoreFocus();
              }}
            >
              <span>{text}</span>
              {selected === value ? (
                <Check
                  className="agent-rail-options__trailing"
                  size={14}
                  aria-hidden="true"
                />
              ) : null}
            </button>
          ))}
        </MenuSubmenu>
      ))}
      <button
        className={ITEM}
        type="button"
        role="menuitemcheckbox"
        tabIndex={-1}
        aria-checked={prefs.archivedOnly}
        onClick={() =>
          setAgentRailSessionPref("archivedOnly", !prefs.archivedOnly)
        }
      >
        <span>Archived Only</span>
        <span className="agent-rail-options__switch" aria-hidden="true" />
      </button>
      <hr className="agent-rail-options__sep" />
      <button
        className={ITEM}
        type="button"
        role="menuitem"
        tabIndex={-1}
        aria-expanded={advancedOpen}
        onClick={() => {
          setAdvancedOpen((v) => !v);
          setSubmenu(null);
        }}
      >
        <span>Advanced</span>
        <ChevronDown
          className="agent-rail-options__trailing agent-rail-options__chevron"
          size={14}
          aria-hidden="true"
        />
      </button>
      {advancedOpen ? (
        <AdvancedPart
          part="AgentRailAdvancedOptions"
          MenuSubmenu={MenuSubmenu}
          submenu={submenu}
          setSubmenu={setSubmenu}
          grace={grace}
          onCloseAndRestoreFocus={onCloseAndRestoreFocus}
        />
      ) : null}
    </MenuPopover>
  );
}

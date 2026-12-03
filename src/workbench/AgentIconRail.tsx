import { useContext, useRef, useState } from "react";
import type { RailProviderQuotas } from "../features/chat/AgentRailFooter";
import {
  CommandPanelPart,
  HarnessNoticePart,
  SpacesPart,
} from "../features/chat/lazyParts";
import { useAgentSettingsState } from "../features/settings/agentSettingsState";
import {
  Archive,
  FolderOpen,
  History,
  Home,
  Laptop,
  Settings,
} from "../ui/leanIcons";
import { PickerLogo } from "../ui/PickerLogo";
import { useAgentPanelView } from "./agentPanelView";
import { AgentHomeNavigationContext } from "./agentRailNavigation";
import { expandAgentRailSection } from "./agentRailViewPrefs";

const RAIL_ITEMS = [
  ["home", "Home", Home],
  ["recent", "Recent chats", History],
  ["projects", "Projects", FolderOpen],
  ["archived", "Archived chats", Archive],
] as const;

const RAIL_PROVIDERS = [
  ["claude", "Claude Code"],
  ["codex", "Codex"],
  ["antigravity", "Antigravity"],
] as const;

/**
 * The 48 px Agent icon rail: list views on top; per-provider quota rings,
 * local host badge and Settings at the bottom.
 */
export function AgentIconRail({
  inert = false,
  onShow,
}: {
  inert?: boolean;
  onShow?: () => void;
}) {
  const navigateHome = useContext(AgentHomeNavigationContext);
  const view = useAgentPanelView((state) => state.view);
  const openSettings = useAgentSettingsState((state) => state.open);
  const [popover, setPopover] = useState<
    "claude" | "codex" | "antigravity" | "host" | null
  >(null);
  const [quotas, setQuotas] = useState<RailProviderQuotas>({});
  const [hostName, setHostName] = useState("This machine");
  const triggerRef = useRef<HTMLButtonElement>(null);

  const hostLabel = `${hostName} · Running locally`;
  const togglePopover = (
    target: typeof popover,
    element: HTMLButtonElement | null,
  ) => {
    triggerRef.current = element;
    setPopover((prev) => (prev === target ? null : target));
  };

  return (
    <nav
      className="project-sidebar__icon-rail"
      aria-label="Sidebar sections"
      data-spaces-drop-zone=""
    >
      {RAIL_ITEMS.map(([target, label, Icon]) => (
        <button
          key={target}
          type="button"
          aria-label={label}
          aria-pressed={
            target === "archived" ? undefined : !inert && view === target
          }
          data-tooltip=""
          onClick={() => {
            if (target === "archived") {
              openSettings("Archived chats");
              return;
            }
            if (target === "projects") expandAgentRailSection(target);
            useAgentPanelView.setState({ view: target });
            onShow?.();
            if (target === "home") navigateHome();
          }}
        >
          <Icon size={18} aria-hidden="true" />
        </button>
      ))}
      <span className="project-sidebar__rail-divider" aria-hidden="true" />
      {!inert ? <SpacesPart part="AgentRailSpacesDock" /> : null}
      <span className="project-sidebar__rail-gap" />
      {!inert ? (
        <HarnessNoticePart
          part="AgentRailTelemetry"
          onHost={setHostName}
          onQuotas={setQuotas}
        />
      ) : null}
      {RAIL_PROVIDERS.map(([key, name]) => {
        const pct = quotas[key];
        const tone =
          pct == null
            ? ""
            : pct >= 85
              ? "ur-bad"
              : pct >= 60
                ? "ur-warn"
                : "ur-ok";
        const label = `${name} usage & sign-in${pct != null ? ` · ${pct}% used` : ""}`;
        return (
          <button
            key={key}
            type="button"
            className={`rail-usage-button rail-usage-button--${key}`}
            aria-label={label}
            data-tooltip={label}
            aria-haspopup="dialog"
            aria-expanded={!inert && popover === key}
            onClick={(event) => togglePopover(key, event.currentTarget)}
          >
            <svg
              className={`rail-usage-ring ${tone}`}
              viewBox="0 0 26 26"
              aria-hidden="true"
            >
              <circle
                className="rail-usage-ring__track"
                cx={13}
                cy={13}
                r={10.5}
              />
              <circle
                className="ur-fill rail-usage-ring__arc"
                cx={13}
                cy={13}
                r={10.5}
                strokeDashoffset={66 * (1 - (pct ?? 0) / 100)}
              />
            </svg>
            <span className="rail-usage-brand" aria-hidden="true">
              <PickerLogo icon={key} />
            </span>
          </button>
        );
      })}
      <button
        type="button"
        aria-label={hostLabel}
        data-tooltip={hostLabel}
        aria-haspopup="dialog"
        aria-expanded={!inert && popover === "host"}
        onClick={(event) => togglePopover("host", event.currentTarget)}
      >
        <Laptop size={18} aria-hidden="true" />
      </button>
      <button
        type="button"
        aria-label="Open settings"
        data-tooltip="Settings"
        onClick={() => openSettings()}
      >
        <Settings size={18} aria-hidden="true" />
      </button>
      {!inert && popover ? (
        <CommandPanelPart
          part={
            popover === "host" ? "LocalHostPopover" : "ProviderUsagePopover"
          }
          providerId={
            popover === "claude"
              ? "claude-code"
              : popover === "host"
                ? undefined
                : popover
          }
          hostName={hostName}
          triggerRef={triggerRef}
          onClose={() => setPopover(null)}
        />
      ) : null}
    </nav>
  );
}

import { useContext, useRef, useState } from "react";
import { useWorkbenchStore } from "../app/store";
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
import { useAgentPanelView } from "./agentPanelView";
import { AgentHomeNavigationContext } from "./agentRailNavigation";
import { expandAgentRailSection } from "./agentRailViewPrefs";

const RAIL_ITEMS = [
  ["home", "Home", Home],
  ["recent", "Recent chats", History],
  ["projects", "Projects", FolderOpen],
  ["archived", "Archived chats", Archive],
] as const;

/**
 * The 48 px Agent icon rail: list views on top; one consolidated
 * Harnesses & Host summary ring and Settings at the bottom.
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
  const harnesses = useWorkbenchStore((state) => state.harnesses);
  const [statusOpen, setStatusOpen] = useState(false);
  const [quotas, setQuotas] = useState<RailProviderQuotas>({});
  const [hostName, setHostName] = useState("This machine");
  const triggerRef = useRef<HTMLButtonElement>(null);

  const values = Object.values(quotas).filter(
    (v): v is number => typeof v === "number",
  );
  const peakPct = values.length > 0 ? Math.max(...values) : null;
  const tone =
    peakPct == null
      ? ""
      : peakPct >= 85
        ? "ur-bad"
        : peakPct >= 60
          ? "ur-warn"
          : "ur-ok";
  const needsAttention = harnesses.some(
    (h) =>
      h.transport === "acp" &&
      h.installState === "available" &&
      h.characterisation !== "characterised",
  );
  const statusLabel = `Harnesses & Host · ${hostName}${peakPct != null ? ` · ${peakPct}% peak quota` : ""}`;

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
          aria-pressed={!inert && view === target}
          data-tooltip=""
          onClick={() => {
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
      <button
        ref={triggerRef}
        type="button"
        className="rail-usage-button rail-usage-button--summary"
        aria-label={statusLabel}
        data-tooltip={statusLabel}
        aria-haspopup="dialog"
        aria-expanded={!inert && statusOpen}
        onClick={() => setStatusOpen((open) => !open)}
      >
        <svg
          className={`rail-usage-ring rail-usage-ring--summary ${tone}`}
          viewBox="0 0 28 28"
          aria-hidden="true"
        >
          <circle className="rail-usage-ring__track" cx={14} cy={14} r={11.5} />
          <circle
            className="ur-fill rail-usage-ring__arc"
            cx={14}
            cy={14}
            r={11.5}
            strokeDashoffset={72.3 * (1 - (peakPct ?? 0) / 100)}
          />
        </svg>
        <span className="rail-usage-brand" aria-hidden="true">
          <Laptop size={12} />
        </span>
        {needsAttention ? (
          <span className="rail-usage-attention" aria-hidden="true" />
        ) : null}
      </button>
      <button
        type="button"
        aria-label="Open settings"
        data-tooltip="Settings"
        onClick={() => openSettings()}
      >
        <Settings size={18} aria-hidden="true" />
      </button>
      {!inert && statusOpen ? (
        <CommandPanelPart
          part="RailStatusPopover"
          hostName={hostName}
          triggerRef={triggerRef}
          onClose={() => setStatusOpen(false)}
        />
      ) : null}
    </nav>
  );
}

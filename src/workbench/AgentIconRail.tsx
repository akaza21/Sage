import { useContext, useRef, useState } from "react";
import { useWorkbenchStore } from "../app/store";
import { harnessHasSignInCheck } from "../domain/harness";
import {
  CommandPanelPart,
  ComposerOptionsPart,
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
  ["Archived chats", "Archived chats", Archive],
] as const;

/**
 * The 48 px Agent icon rail: list views on top; provider usage ring, local
 * host badge and Settings at the bottom.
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
  const signInChecks = useWorkbenchStore((state) =>
    state.harnesses.some(harnessHasSignInCheck),
  );
  const [popover, setPopover] = useState<"usage" | "host" | null>(null);
  const [quotaPct, setQuotaPct] = useState<number | null>(null);
  const [hostName, setHostName] = useState("This machine");
  const usageRef = useRef<HTMLButtonElement>(null);
  const hostRef = useRef<HTMLButtonElement>(null);

  const ringTone =
    quotaPct === null
      ? ""
      : quotaPct >= 85
        ? "ur-bad"
        : quotaPct >= 60
          ? "ur-warn"
          : "ur-ok";
  const usageLabel = `Provider usage & sign-in${quotaPct !== null ? ` · ${quotaPct}% used` : ""}`;
  const hostLabel = `${hostName} · Running locally`;

  return (
    <nav className="project-sidebar__icon-rail" aria-label="Sidebar sections">
      {RAIL_ITEMS.map(([target, label, Icon]) => (
        <button
          key={target}
          type="button"
          aria-label={label}
          aria-pressed={
            target === "Archived chats" ? undefined : !inert && view === target
          }
          data-tooltip=""
          onClick={() => {
            if (target === "Archived chats") {
              openSettings(target);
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
      <span className="project-sidebar__rail-gap" />
      {!inert ? (
        <ComposerOptionsPart
          part="AgentRailTelemetry"
          onHost={setHostName}
          onQuota={setQuotaPct}
          fallback={null}
        />
      ) : null}
      <button
        ref={usageRef}
        type="button"
        className="rail-usage-button"
        aria-label={usageLabel}
        data-tooltip={usageLabel}
        aria-haspopup="dialog"
        aria-expanded={!inert && popover === "usage"}
        onClick={() => setPopover((p) => (p === "usage" ? null : "usage"))}
      >
        <svg
          className={`rail-usage-ring ${ringTone}`}
          viewBox="0 0 24 24"
          aria-hidden="true"
        >
          <circle className="rail-usage-ring__track" cx={12} cy={12} r={8.5} />
          <circle
            className="ur-fill rail-usage-ring__arc"
            cx={12}
            cy={12}
            r={8.5}
            strokeDashoffset={53.4 * (1 - (quotaPct ?? 0) / 100)}
          />
        </svg>
        {signInChecks ? (
          <span className="rail-usage-dot" aria-hidden="true" />
        ) : null}
      </button>
      <button
        ref={hostRef}
        type="button"
        aria-label={hostLabel}
        data-tooltip={hostLabel}
        aria-haspopup="dialog"
        aria-expanded={!inert && popover === "host"}
        onClick={() => setPopover((p) => (p === "host" ? null : "host"))}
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
            popover === "usage" ? "ProviderUsagePopover" : "LocalHostPopover"
          }
          hostName={hostName}
          triggerRef={popover === "usage" ? usageRef : hostRef}
          onClose={() => setPopover(null)}
        />
      ) : null}
    </nav>
  );
}

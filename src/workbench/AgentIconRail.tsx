import { useContext, useRef, useState } from "react";
import type { RailProviderQuotas } from "../features/chat/AgentRailFooter";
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
import { PickerLogo } from "../ui/PickerLogo";
import { useAgentPanelView } from "./agentPanelView";
import { AgentHomeNavigationContext } from "./agentRailNavigation";
import { expandAgentRailSection } from "./agentRailViewPrefs";

const RAIL_ITEMS = [
  ["home", "Home", Home],
  ["recent", "Recent chats", History],
  ["projects", "Projects", FolderOpen],
  ["Archived chats", "Archived chats", Archive],
] as const;

const RAIL_PROVIDERS = [
  ["claude", "Claude Code"],
  ["codex", "Codex"],
] as const;

const ringTone = (pct: number | null) =>
  pct === null ? "" : pct >= 85 ? "ur-bad" : pct >= 60 ? "ur-warn" : "ur-ok";

/**
 * The 48 px Agent icon rail: list views on top; per-provider Claude Code and
 * Codex quota rings, local host badge and Settings at the bottom.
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
  const [popover, setPopover] = useState<"claude" | "codex" | "host" | null>(
    null,
  );
  const [quotas, setQuotas] = useState<RailProviderQuotas>({
    claude: null,
    codex: null,
  });
  const [hostName, setHostName] = useState("This machine");
  const claudeRef = useRef<HTMLButtonElement>(null);
  const codexRef = useRef<HTMLButtonElement>(null);
  const hostRef = useRef<HTMLButtonElement>(null);
  const providerRefs = { claude: claudeRef, codex: codexRef } as const;

  const hostLabel = `${hostName} · Running locally`;
  const usageOpen = popover === "claude" || popover === "codex";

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
          onQuotas={setQuotas}
          fallback={null}
        />
      ) : null}
      {RAIL_PROVIDERS.map(([key, name]) => {
        const pct = quotas[key];
        const label = `${name} usage & sign-in${pct !== null ? ` · ${pct}% used` : ""}`;
        return (
          <button
            key={key}
            ref={providerRefs[key]}
            type="button"
            className={`rail-usage-button rail-usage-button--${key}`}
            aria-label={label}
            data-tooltip={label}
            aria-haspopup="dialog"
            aria-expanded={!inert && popover === key}
            onClick={() => setPopover((p) => (p === key ? null : key))}
          >
            <svg
              className={`rail-usage-ring ${ringTone(pct)}`}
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
          part={usageOpen ? "ProviderUsagePopover" : "LocalHostPopover"}
          providerId={
            popover === "claude"
              ? "claude-code"
              : popover === "codex"
                ? "codex"
                : undefined
          }
          hostName={hostName}
          triggerRef={popover === "host" ? hostRef : providerRefs[popover]}
          onClose={() => setPopover(null)}
        />
      ) : null}
    </nav>
  );
}

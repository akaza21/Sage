import { useContext } from "react";
import { useWorkbenchStore } from "../app/store";
import { harnessHasSignInCheck } from "../domain/harness";
import { ComposerOptionsPart } from "../features/chat/lazyParts";
import { useAgentSettingsState } from "../features/settings/agentSettingsState";
import {
  Archive,
  Bot,
  Box,
  FolderOpen,
  Globe,
  History,
  Home,
  Settings,
} from "../ui/leanIcons";
import { useAgentPanelView, type AgentPanelView } from "./agentPanelView";
import { AgentHomeNavigationContext } from "./agentRailNavigation";
import { expandAgentRailSection } from "./agentRailViewPrefs";

// Home, Recent chats, Projects and Harnesses switch the panel's list;
// Archived chats opens its Settings page, the view Sage already has for it.
const RAIL_ITEMS = [
  ["home", "Home", Home],
  ["recent", "Recent chats", History],
  ["projects", "Projects", FolderOpen],
  ["Archived chats", "Archived chats", Archive],
  ["harnesses", "Harnesses", Box],
] as const;

/**
 * The 48 px Agent icon rail: the panel's lists on top; the harness sign-in
 * state, Remote and Settings at the bottom. `onShow` lets the collapsed rail
 * bring the panel back first.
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
  const openPanel = (target: AgentPanelView) => {
    if (target === "projects") expandAgentRailSection(target);
    useAgentPanelView.setState({ view: target });
    onShow?.();
    if (target === "home") navigateHome();
  };
  const showHarnesses = () => openPanel("harnesses");
  const harnessIcon = <Bot size={18} aria-hidden="true" />;
  return (
    <nav className="project-sidebar__icon-rail" aria-label="Sidebar sections">
      {RAIL_ITEMS.map(([target, label, Icon]) => (
        <button
          key={target}
          type="button"
          aria-label={label}
          aria-pressed={
            target === "Archived chats" ? undefined : view === target
          }
          data-tooltip=""
          onClick={() =>
            target === "Archived chats"
              ? openSettings(target)
              : openPanel(target)
          }
        >
          <Icon size={18} aria-hidden="true" />
        </button>
      ))}
      <span className="project-sidebar__rail-gap" />
      {signInChecks && !inert ? (
        <ComposerOptionsPart
          part="HarnessAccountMenu"
          avatar={harnessIcon}
          onShowHarnesses={showHarnesses}
          fallback={<span className="account-avatar" aria-hidden="true" />}
        />
      ) : (
        <button
          type="button"
          aria-label="Harnesses: sign-in status"
          data-tooltip="Harnesses"
          onClick={showHarnesses}
        >
          {harnessIcon}
        </button>
      )}
      <button
        type="button"
        aria-label="Remote: not set up yet"
        data-tooltip=""
        disabled
      >
        <Globe size={18} aria-hidden="true" />
      </button>
      <button
        type="button"
        aria-label="Open settings"
        data-tooltip="Settings"
        onClick={() => openSettings()}
      >
        <Settings size={18} aria-hidden="true" />
      </button>
    </nav>
  );
}

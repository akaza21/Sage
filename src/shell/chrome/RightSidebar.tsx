import {
  FileSearch,
  Files,
  GitBranch,
  ListTree,
  Settings,
} from "../../ui/leanIcons";
import { useEffect, useLayoutEffect, useRef, type KeyboardEvent } from "react";

import { requestSettingsPage } from "../../app/workbenchSelectors";
import type { SidebarView, WorkbenchState } from "../../app/store";
import { useWorkbenchStore } from "../../app/store";
import { formatKeymapChords, keymapBinding } from "../../domain/keymapRegistry";
import { usesMetaModifier } from "../../ui/shortcutLabel";
import { renderRegisteredTool } from "../surfaceRegistry";
import { registerWorkbenchSurfaces } from "../registeredSurfaces";

registerWorkbenchSurfaces();

const views: Array<{
  id: SidebarView;
  label: string;
  icon: typeof Files;
}> = [
  { id: "explorer", label: "Explorer", icon: Files },
  { id: "search", label: "Search", icon: FileSearch },
  { id: "sourceControl", label: "Source Control", icon: GitBranch },
  { id: "outline", label: "Outline", icon: ListTree },
];

const sidebarPanelId = "project-tools-panel";

/** Source Control pending-change count across the workspace roots and
 * repositories discovered one level down. */
function pendingChanges({ repositories, repositorySummaries }: WorkbenchState) {
  let count = 0;
  for (const root of repositories.roots) count += root.changes.length;
  for (const summary of repositorySummaries) count += summary.changeCount;
  return count;
}

function SidebarContent({ view }: { view: SidebarView }) {
  return renderRegisteredTool(view);
}

/** Editor's activity bar and side bar, the rail leading. */
export function RightSidebar({ compact }: { compact: boolean }) {
  const sidebarOpen = useWorkbenchStore((state) => state.sidebarOpen);
  const sidebarView = useWorkbenchStore((state) => state.sidebarView);
  const setSidebarView = useWorkbenchStore((state) => state.setSidebarView);
  const toggleSidebar = useWorkbenchStore((state) => state.toggleSidebar);
  const openSettings = useWorkbenchStore((state) => state.openSettings);
  const changesBadge = useWorkbenchStore(pendingChanges);
  const panelRef = useRef<HTMLElement>(null);
  const railButtonRefs = useRef(new Map<SidebarView, HTMLButtonElement>());
  const restoreRailFocus = useRef<SidebarView | null>(null);
  const activeLabel =
    views.find((view) => view.id === sidebarView)?.label ?? "Project";

  useLayoutEffect(() => {
    const panel = panelRef.current;
    if (
      compact &&
      sidebarOpen &&
      panel &&
      !panel.contains(document.activeElement)
    ) {
      panel.focus();
    }
  }, [compact, sidebarOpen, sidebarView]);

  useEffect(() => {
    const view = restoreRailFocus.current;
    if (sidebarOpen || !view) return;
    restoreRailFocus.current = null;
    railButtonRefs.current.get(view)?.focus();
  }, [sidebarOpen]);

  function selectView(id: SidebarView) {
    if (sidebarOpen && sidebarView === id) {
      // Clicking the already-active view item collapses the docked side bar.
      if (compact) panelRef.current?.focus();
      else toggleSidebar();
      return;
    }
    setSidebarView(id);
  }

  function handleDrawerKeyDown(event: KeyboardEvent<HTMLElement>) {
    if (!compact || !sidebarOpen || event.key !== "Escape") return;
    event.preventDefault();
    restoreRailFocus.current = sidebarView;
    toggleSidebar();
  }

  const settingsChord = formatKeymapChords(
    keymapBinding("openSettings"),
    usesMetaModifier(),
  )[0];

  function handleRailKeyDown(event: KeyboardEvent<HTMLElement>) {
    const k = event.key;
    if (k !== "ArrowDown" && k !== "ArrowUp" && k !== "Home" && k !== "End")
      return;
    const buttons = [
      ...event.currentTarget.querySelectorAll<HTMLButtonElement>("button"),
    ];
    const i = buttons.indexOf(event.target as HTMLButtonElement);
    if (i < 0) return;
    event.preventDefault();
    const n = buttons.length;
    buttons[
      k === "Home"
        ? 0
        : k === "End"
          ? n - 1
          : (i + (k === "ArrowDown" ? 1 : -1) + n) % n
    ]?.focus();
  }

  const panel = sidebarOpen ? (
    <section
      ref={panelRef}
      id={sidebarPanelId}
      className="sidebar"
      role={compact ? "dialog" : undefined}
      aria-label={`${activeLabel} project tools`}
      tabIndex={compact ? -1 : undefined}
    >
      <SidebarContent view={sidebarView} />
    </section>
  ) : null;
  const rail = (
    <div
      className="activity-rail"
      role="toolbar"
      aria-label="Activity"
      aria-orientation="vertical"
      onKeyDown={handleRailKeyDown}
    >
      {views.map(({ id, label, icon: Icon }) => {
        const active = sidebarOpen && sidebarView === id;
        const accessible =
          id === "sourceControl" && changesBadge > 0
            ? `${label} (${changesBadge} pending)`
            : label;
        return (
          <button
            className={`activity-rail__button ${
              active ? "activity-rail__button--active" : ""
            }`}
            key={id}
            ref={(element) => {
              if (element) railButtonRefs.current.set(id, element);
              else railButtonRefs.current.delete(id);
            }}
            type="button"
            aria-label={accessible}
            aria-controls={compact ? sidebarPanelId : undefined}
            aria-expanded={compact ? active : undefined}
            aria-pressed={compact ? undefined : active}
            data-tooltip={label}
            onClick={() => selectView(id)}
          >
            <Icon size={18} aria-hidden="true" />
            {id === "sourceControl" && changesBadge ? (
              <span className="activity-rail__badge" aria-hidden="true">
                {changesBadge}
              </span>
            ) : null}
          </button>
        );
      })}
      <button
        className="activity-rail__button activity-rail__button--end"
        type="button"
        aria-label="Settings"
        data-tooltip={
          settingsChord ? `Settings (${settingsChord})` : "Settings"
        }
        onClick={() => {
          requestSettingsPage(undefined, { focusSearch: true });
          void openSettings();
        }}
      >
        <Settings size={18} aria-hidden="true" />
      </button>
    </div>
  );

  return (
    <aside
      className={`right-region right-region--leading${
        sidebarOpen ? "" : " right-region--collapsed"
      }`}
      aria-label="Project tools"
      onKeyDown={handleDrawerKeyDown}
    >
      {rail}
      {panel}
    </aside>
  );
}

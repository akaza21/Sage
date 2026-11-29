import { lazy, Suspense, type ReactNode } from "react";
import { PanelLeftClose, PanelLeftOpen } from "../ui/leanIcons";

import { useWorkbenchStore } from "../app/store";
import { editorLanguageStatusLabel } from "../features/files/editorLanguage";
import { WorkbenchNotices } from "./WorkbenchNotices";

const SourceBranchStatus = lazy(() => import("./StatusBarDetails"));
const EditorStatusItems = lazy(() => import("./EditorStatusItems"));

/** The Editor status bar. Agent mode has none. */
export function StatusBar({
  inert = false,
  terminalControls,
}: {
  inert?: boolean;
  terminalControls?: ReactNode;
}) {
  const sidebarOpen = useWorkbenchStore((state) => state.sidebarOpen);
  const toggleSidebar = useWorkbenchStore((state) => state.toggleSidebar);
  const languageLabel = editorLanguageStatusLabel(
    useWorkbenchStore((state) => {
      const tab = state.tabs.find((item) => item.id === state.activeTabId);
      return tab?.kind === "file"
        ? (tab.resource?.relativePath ?? tab.title)
        : null;
    }),
  );
  const sidebarLabel = `${sidebarOpen ? "Hide" : "Show"} left sidebar`;

  return (
    <footer
      className="status-bar"
      inert={inert}
      aria-hidden={inert || undefined}
    >
      <div className="status-bar__group">
        <Suspense fallback={null}>
          <SourceBranchStatus />
        </Suspense>
        <WorkbenchNotices />
      </div>
      <div className="status-bar__group">
        {terminalControls}
        <Suspense fallback={null}>
          <EditorStatusItems />
        </Suspense>
        {languageLabel ? (
          <span title="Editor language">{languageLabel}</span>
        ) : null}
        <button
          className="status-bar__button"
          type="button"
          aria-label={sidebarLabel}
          onClick={toggleSidebar}
        >
          {sidebarOpen ? (
            <PanelLeftClose size={14} aria-hidden="true" />
          ) : (
            <PanelLeftOpen size={14} aria-hidden="true" />
          )}
        </button>
      </div>
    </footer>
  );
}

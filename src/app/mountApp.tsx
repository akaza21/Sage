import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { App } from "./App";
import "./perfDiagnosticsStore";
import "../styles/global.css";
import "../styles/shared-controls.css";
import "../styles/searchable-picker-bounded-popover.css";
import "../styles/editor-activity-bar.css";
import "../styles/explorer-surface.css";
import "../styles/workspace-search.css";
import "../styles/workbench-chrome.css";
import "../styles/diff-surface.css";
import "../styles/preview-surface.css";
import "../styles/file-editor-surface.css";
import "../styles/resource-document-language.css";
import "../styles/source-control-changes.css";
import "../styles/repository-sidebar-controls.css";
import "../styles/shared-dialogs.css";
import "../styles/status-surfaces.css";
import "../styles/project-navigation-surface.css";
import "../styles/chat-navigation-surface.css";
import "../styles/chat-surface.css";
import "../styles/changed-files-summary.css";
import "../styles/agent-chat-panes.css";
import "../styles/composer-surface.css";
import "../styles/chat-container-controls.css";
import "../styles/composer-model-picker.css";
import "../styles/composer-image.css";
import "../styles/outline-surface.css";
import "../styles/agent-rail-surface.css";
import "../shell/agent/agent-shell.css";
import "../styles/editor-visual-reference.css";
import "../styles/editor-interactions.css";
import "../styles/settings-surface.css";
import "../styles/editor-highlight-language.css";

export function mountApp(root: HTMLElement) {
  window.addEventListener("keydown", (event) => {
    if (
      (event.ctrlKey || event.metaKey) &&
      event.shiftKey &&
      event.altKey &&
      event.key.toLowerCase() === "d"
    ) {
      event.preventDefault();
      void import("./perfDiagnostics").then((m) =>
        m.togglePerfDiagnosticsOverlay(),
      );
    }
  });
  try {
    if (localStorage.getItem("sage:perf-overlay") === "1") {
      void import("./perfDiagnostics").then((m) =>
        m.togglePerfDiagnosticsOverlay(true),
      );
    }
  } catch {
    /* ignore storage errors */
  }
  createRoot(root).render(
    <StrictMode>
      <App />
    </StrictMode>,
  );
}

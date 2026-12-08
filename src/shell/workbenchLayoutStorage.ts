import { readBootstrapWorkbenchLayout } from "../app/workbenchReads";
import { createSettingWriter } from "../shared/state/settingWriteQueue";
import { isTauriRuntime } from "../ports/desktopRuntime";
import { setWorkbenchLayoutNative } from "../ports/workbenchNativePort";
import {
  AGENT_SIDEBAR_PANEL_WIDTH,
  EDITOR_TOOL_RAIL_WIDTH,
  clampWorkbenchSidebarWidth,
} from "./workbenchSidebarResize";
import {
  DEFAULT_WORKBENCH_WINDOW_MODE,
  isWorkbenchWindowMode,
  type WorkbenchWindowMode,
} from "../shared/state/workbenchWindowMode";

/** Where builds before the native store kept the layout, and where the
 *  browser-only simulator, which has no native store, still keeps it. */
export const WORKBENCH_LAYOUT_STORAGE_KEY = "sage.workbench.layout.v1";

export type WorkbenchLayout = {
  editorToolRailWidth: number;
  windowMode: WorkbenchWindowMode;
  /** The Agent chat and project panel, without the icon rail; absent until
   *  the person drags it. */
  agentSidebarWidth?: number;
  /** The Agent right pane is open, and whether it fills the window. */
  agentPaneOpen?: boolean;
  agentPaneMaximized?: boolean;
};

function defaultWorkbenchLayout(): WorkbenchLayout {
  return {
    editorToolRailWidth: EDITOR_TOOL_RAIL_WIDTH.defaultWidth,
    windowMode: DEFAULT_WORKBENCH_WINDOW_MODE,
  };
}

// Rust stores the layout (settings_store/workbench_layout.rs) and the
// bootstrap reply carries it, so the first paint reads it without waiting.
// This is only its rendered copy.
let nativeLayout: WorkbenchLayout | null = null;
const writes = createSettingWriter<WorkbenchLayout | null>(null);

export function readWorkbenchLayout(): WorkbenchLayout {
  if (!isTauriRuntime()) return readWebViewLayout() ?? defaultWorkbenchLayout();
  nativeLayout ??= restoreNativeLayout();
  return nativeLayout;
}

export function writeWorkbenchLayout(layout: Partial<WorkbenchLayout>) {
  const next = normalizeWorkbenchLayout({
    ...readWorkbenchLayout(),
    ...layout,
  });
  if (!isTauriRuntime()) {
    try {
      localStorage.setItem(WORKBENCH_LAYOUT_STORAGE_KEY, JSON.stringify(next));
    } catch {
      // Private or quota-limited WebViews retain a renderer-local layout.
    }
    return;
  }
  if (nativeLayout && sameLayout(next, nativeLayout)) return;
  nativeLayout = next;
  persist(next);
}

/** Forgets the rendered copy, so the next read takes the stored one again. */
export function resetWorkbenchLayoutCache() {
  nativeLayout = null;
  writes.persisted(null);
}

/** Resolves once every queued layout write has reached the native store. */
export function workbenchLayoutWritesIdle(): Promise<void> {
  return writes.idle();
}

function restoreNativeLayout(): WorkbenchLayout {
  const stored = readBootstrapWorkbenchLayout();
  if (isLayoutRecord(stored)) {
    const layout = normalizeWorkbenchLayout(stored);
    writes.persisted(layout);
    forgetWebViewLayout();
    return layout;
  }
  // A layout an earlier build kept in WebView storage moves to the native
  // store once, and leaves WebView storage when it is stored there.
  const carried = readWebViewLayout();
  if (!carried) return defaultWorkbenchLayout();
  persist(carried, forgetWebViewLayout);
  return carried;
}

function persist(layout: WorkbenchLayout, onStored?: () => void) {
  writes.write(
    layout,
    async (value) => {
      await setWorkbenchLayoutNative(value);
      onStored?.();
    },
    // The rendered layout stays; the next change stores it again.
    () => undefined,
  );
}

function readWebViewLayout(): WorkbenchLayout | null {
  try {
    const stored = localStorage.getItem(WORKBENCH_LAYOUT_STORAGE_KEY);
    if (stored === null) return null;
    const parsed: unknown = JSON.parse(stored);
    return isLayoutRecord(parsed) ? normalizeWorkbenchLayout(parsed) : null;
  } catch {
    return null;
  }
}

function forgetWebViewLayout() {
  try {
    localStorage.removeItem(WORKBENCH_LAYOUT_STORAGE_KEY);
  } catch {
    // Storage that cannot be read holds nothing to carry over.
  }
}

function sameLayout(left: WorkbenchLayout, right: WorkbenchLayout) {
  return (
    left.editorToolRailWidth === right.editorToolRailWidth &&
    left.windowMode === right.windowMode &&
    left.agentSidebarWidth === right.agentSidebarWidth &&
    left.agentPaneOpen === right.agentPaneOpen &&
    left.agentPaneMaximized === right.agentPaneMaximized
  );
}

function normalizeWorkbenchLayout(layout: WorkbenchLayout): WorkbenchLayout {
  const normalized: WorkbenchLayout = {
    editorToolRailWidth: clampWorkbenchSidebarWidth(
      EDITOR_TOOL_RAIL_WIDTH,
      layout.editorToolRailWidth,
    ),
    windowMode: isWorkbenchWindowMode(layout.windowMode)
      ? layout.windowMode
      : DEFAULT_WORKBENCH_WINDOW_MODE,
  };
  if (layout.agentPaneOpen === true) {
    normalized.agentPaneOpen = true;
    // Only an open pane can fill the window.
    if (layout.agentPaneMaximized === true)
      normalized.agentPaneMaximized = true;
  }
  // An untouched panel keeps no record.
  if (typeof layout.agentSidebarWidth === "number")
    normalized.agentSidebarWidth = clampWorkbenchSidebarWidth(
      AGENT_SIDEBAR_PANEL_WIDTH,
      layout.agentSidebarWidth,
    );
  return normalized;
}

function isLayoutRecord(value: unknown): value is WorkbenchLayout {
  if (typeof value !== "object" || value === null) return false;
  const layout = value as Record<string, unknown>;
  return (
    typeof layout.editorToolRailWidth === "number" &&
    (typeof layout.windowMode === "undefined" ||
      typeof layout.windowMode === "string")
  );
}

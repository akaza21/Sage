import { useCallback, useEffect, useState } from "react";
import { useEditorCaretStore } from "../app/editorCaretStore";
import {
  canGoBack,
  canGoForward,
  goBack,
  goForward,
} from "../app/editorHistory";
import { useWorkbenchStore } from "../app/store";
import { useTerminalDockStore } from "../app/terminalDockStore";
import {
  formatKeymapChords,
  keymapBinding,
  matchesPlatformChord,
  type KeymapBinding,
} from "../domain/keymapRegistry";
import { openQuickOpen } from "../features/quickOpen/quickOpenState";
import { shortcutLabel } from "../ui/shortcutLabel";
import type { WorkbenchWindowMode } from "./workbenchWindowMode";
import {
  ArrowLeft,
  ArrowRight,
  PanelLeftClose,
  PanelLeftOpen,
  Search,
} from "../ui/leanIcons";

const TOGGLE_PANEL_BINDING: KeymapBinding = {
  id: "toggleBottomPanel",
  label: "Toggle Bottom Panel",
  scope: "Editor",
  key: "j",
  ctrlOrMeta: "required",
  shift: "forbidden",
  alt: "forbidden",
};

function PanelBottomIcon() {
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <rect width="18" height="18" x="3" y="3" rx="2" />
      <path d="M3 15h18" />
    </svg>
  );
}

/** Centered VS Code-style Command Center button for Editor mode. */
export function EditorCommandCenter({ apple }: { apple: boolean }) {
  const project = useWorkbenchStore((state) => state.project);
  const label = !project
    ? "Search files"
    : project.isInternal || /^[\da-f]{8}-[\da-f]{4}-/i.test(project.name)
      ? "Local Scratch"
      : project.name || "Search files";
  return (
    <button
      className="title-bar__search"
      type="button"
      title={`Search files (${shortcutLabel("p", apple)})`}
      aria-label="Search files"
      onClick={openQuickOpen}
    >
      <span className="title-bar__search-main">
        <Search size={14} aria-hidden="true" />
        <span className="title-bar__search-label">{label}</span>
      </span>
      <kbd className="title-bar__chord">{shortcutLabel("p", apple)}</kbd>
    </button>
  );
}

/** Back and forward history buttons for Editor navigation in the title bar. */
export function EditorTitleHistory({
  apple,
  disabled,
}: {
  apple: boolean;
  disabled: boolean;
}) {
  const [availability, setAvailability] = useState(() => ({
    back: canGoBack(),
    forward: canGoForward(),
  }));

  const syncAvailability = useCallback(() => {
    const nextBack = canGoBack();
    const nextForward = canGoForward();
    setAvailability((prev) =>
      prev.back === nextBack && prev.forward === nextForward
        ? prev
        : { back: nextBack, forward: nextForward },
    );
  }, []);

  useEffect(() => {
    const unsubWorkbench = useWorkbenchStore.subscribe(syncAvailability);
    const unsubCaret = useEditorCaretStore.subscribe(syncAvailability);
    return () => {
      unsubWorkbench();
      unsubCaret();
    };
  }, [syncAvailability]);

  const navigate = useCallback(
    async (direction: "back" | "forward") => {
      await (direction === "back" ? goBack() : goForward());
      syncAvailability();
    },
    [syncAvailability],
  );
  const backLabel = `Back (${formatKeymapChords(keymapBinding("navigateBack"), apple)[0]})`;
  const forwardLabel = `Forward (${formatKeymapChords(keymapBinding("navigateForward"), apple)[0]})`;

  return (
    <div
      className="title-bar__history"
      role="group"
      aria-label="Editor navigation"
    >
      <button
        className="pill-button"
        type="button"
        aria-label="Back"
        data-tooltip={backLabel}
        disabled={!availability.back || disabled}
        onClick={() => void navigate("back")}
      >
        <ArrowLeft size={16} aria-hidden="true" />
      </button>
      <button
        className="pill-button"
        type="button"
        aria-label="Forward"
        data-tooltip={forwardLabel}
        disabled={!availability.forward || disabled}
        onClick={() => void navigate("forward")}
      >
        <ArrowRight size={16} aria-hidden="true" />
      </button>
    </div>
  );
}

/** Right-side Editor layout toggles for Left Sidebar and Bottom Panel. */
export function EditorTitleLayoutControls({
  apple,
  inert,
  disabled,
  onModeChange,
}: {
  apple: boolean;
  inert: boolean;
  disabled: boolean;
  onModeChange: (mode: WorkbenchWindowMode) => void;
}) {
  const sidebarOpen = useWorkbenchStore((state) => state.sidebarOpen);
  const toggleSidebar = useWorkbenchStore((state) => state.toggleSidebar);
  const panelVisible = useTerminalDockStore((state) => state.visible);
  const panelReady = useTerminalDockStore((state) => state.ready);
  const SidebarIcon = sidebarOpen ? PanelLeftClose : PanelLeftOpen;
  const sidebarChord = formatKeymapChords(
    keymapBinding("toggleSidebar"),
    apple,
  )[0];
  const sidebarTooltip = `Toggle Left Sidebar (${sidebarChord})`;
  const panelTooltip = `Toggle Bottom Panel (${shortcutLabel("j", apple)})`;

  useEffect(() => {
    const onSwitchMode = (event: Event) => {
      if (!(event instanceof CustomEvent)) return;
      if (event.detail === "agent" || event.detail === "editor") {
        onModeChange(event.detail);
      }
    };
    window.addEventListener("sage:switch-window-mode", onSwitchMode);
    return () =>
      window.removeEventListener("sage:switch-window-mode", onSwitchMode);
  }, [onModeChange]);

  const togglePanel = useCallback(() => {
    const store = useTerminalDockStore.getState();
    if (!store.ready) return;
    store.setVisible(!store.visible);
  }, []);

  useEffect(() => {
    if (inert) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (
        event.defaultPrevented ||
        event.isComposing ||
        event.repeat ||
        document.querySelector("dialog[open]")
      ) {
        return;
      }
      if (matchesPlatformChord(TOGGLE_PANEL_BINDING, event, apple)) {
        event.preventDefault();
        togglePanel();
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [inert, apple, togglePanel]);

  return (
    <div className="title-bar__layout-controls">
      <button
        className="pill-button"
        type="button"
        aria-label="Toggle Left Sidebar"
        aria-pressed={sidebarOpen}
        data-tooltip={sidebarTooltip}
        onClick={toggleSidebar}
      >
        <SidebarIcon size={14} aria-hidden="true" />
      </button>
      <button
        className="pill-button"
        type="button"
        aria-label="Toggle Bottom Panel"
        aria-pressed={panelVisible}
        data-tooltip={panelTooltip}
        disabled={!panelReady || disabled}
        onClick={togglePanel}
      >
        <PanelBottomIcon />
      </button>
    </div>
  );
}

type TitleBarEditorSlotProps =
  | {
      slot: "history";
      apple: boolean;
      disabled: boolean;
    }
  | { slot: "center"; apple: boolean }
  | {
      slot: "layout";
      apple: boolean;
      inert: boolean;
      disabled: boolean;
      onModeChange: (mode: WorkbenchWindowMode) => void;
    };

/** Lazy Editor-only title bar slot dispatcher. */
export default function TitleBarEditorSlot(props: TitleBarEditorSlotProps) {
  switch (props.slot) {
    case "history":
      return (
        <EditorTitleHistory apple={props.apple} disabled={props.disabled} />
      );
    case "center":
      return <EditorCommandCenter apple={props.apple} />;
    case "layout":
      return (
        <EditorTitleLayoutControls
          apple={props.apple}
          inert={props.inert}
          disabled={props.disabled}
          onModeChange={props.onModeChange}
        />
      );
  }
}

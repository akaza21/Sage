import { useEffect, useRef, type RefObject } from "react";
import { isTauriRuntime } from "../../ports/nativeInvoke";
import { isEditableTextTarget } from "../../ui/editableTextTarget";
import {
  browserShortcutFor,
  type BrowserShortcut,
} from "./browserShortcutRegistry";
import { subscribeBrowserTab } from "./browserTabEvents";

export type { BrowserShortcut } from "./browserShortcutRegistry";

export function dispatchBrowserChromeShortcut(
  root: HTMLElement,
  event: KeyboardEvent,
  loading: boolean,
  dispatch: (action: BrowserShortcut) => void,
): void {
  if (!(event.target instanceof Node) || !root.contains(event.target)) return;
  if (event.key === "Escape" && isEditableTextTarget(event.target)) return;
  const action = browserShortcutFor(event, loading);
  if (!action) return;
  event.preventDefault();
  event.stopPropagation();
  dispatch(action);
}

interface BrowserShortcutActions {
  address: HTMLInputElement | null;
  find: () => HTMLInputElement | null;
  control: (
    action: "back" | "forward" | "reload" | "stop" | "annotateOn",
  ) => void;
  findOpen: () => void;
  zoom: (delta: number) => void;
  zoomPercent: number;
  newTab: () => void;
  closeTab: () => void;
  history: () => void;
}

export function performBrowserShortcut(
  action: BrowserShortcut,
  actions: BrowserShortcutActions,
): void {
  switch (action) {
    case "focusAddress":
      actions.address?.focus();
      actions.address?.select();
      break;
    case "reload":
    case "back":
    case "forward":
    case "stop":
      actions.control(action);
      break;
    case "find":
      actions.findOpen();
      requestAnimationFrame(() => actions.find()?.focus());
      break;
    case "zoomIn":
      actions.zoom(25);
      break;
    case "zoomOut":
      actions.zoom(-25);
      break;
    case "zoomReset":
      actions.zoom(100 - actions.zoomPercent);
      break;
    case "newTab":
      actions.newTab();
      break;
    case "closeTab":
      actions.closeTab();
      break;
    case "history":
      actions.history();
      break;
    case "annotate":
      actions.control("annotateOn");
      break;
  }
}

export function useBrowserShortcuts(
  root: RefObject<HTMLElement | null>,
  tabId: string,
  loading: boolean,
  onAction: (action: BrowserShortcut) => void,
): void {
  const latest = useRef({ loading, onAction });
  useEffect(() => {
    latest.current = { loading, onAction };
  }, [loading, onAction]);

  useEffect(() => {
    const element = root.current;
    if (!element) return;
    const onKeyDown = (event: KeyboardEvent) => {
      dispatchBrowserChromeShortcut(
        element,
        event,
        latest.current.loading,
        latest.current.onAction,
      );
    };
    element.addEventListener("keydown", onKeyDown);
    return () => element.removeEventListener("keydown", onKeyDown);
  }, [root]);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    return subscribeBrowserTab("browser:shortcut", tabId, (payload) =>
      latest.current.onAction(payload.action),
    );
  }, [tabId]);
}

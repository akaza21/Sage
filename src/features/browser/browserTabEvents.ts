import { useCallback, useState } from "react";
import type {
  BrowserAnnotateChange,
  BrowserNavigation,
  BrowserPermissionSnapshot,
} from "../../ports/nativeBrowserPort";
import type { BrowserDownload } from "../../ports/nativeBrowserDownloadsPort";
import type { BrowserShortcut } from "./browserShortcutRegistry";
import { loadNativeListen } from "../../ports/nativeEvents";

export const browserErrorMessage = (cause: unknown): string =>
  String(cause).slice(0, 512);

/** Tab-scoped error state so switching tabs never leaks a stale banner. */
export function useTabError(tabId: string) {
  const [state, setState] = useState<[string, string] | null>(null);
  return [
    state?.[0] === tabId ? state[1] : null,
    useCallback(
      (message: string | null) => setState(message ? [tabId, message] : null),
      [tabId],
    ),
  ] as const;
}

interface BrowserTabEvents {
  "browser:navigation": BrowserNavigation;
  "browser:agent-control": { tabId: string };
  "browser:permissions": BrowserPermissionSnapshot;
  "browser:downloads": { tabId: string; downloads: BrowserDownload[] };
  "browser:annotate": BrowserAnnotateChange;
  "browser:shortcut": { tabId: string; action: BrowserShortcut };
}

/** Owns a tab listener, including registration that finishes after disposal. */
export function subscribeBrowserTab<Event extends keyof BrowserTabEvents>(
  name: Event,
  tabId: string,
  accept: (payload: BrowserTabEvents[Event], initial: boolean) => void,
  read?: () => Promise<BrowserTabEvents[Event] | void>,
  onError?: (message: string) => void,
): () => void {
  let active = true;
  let remove: (() => void) | undefined;
  void (async () => {
    const listen = await loadNativeListen();
    if (!active) return;
    const stop = await listen<BrowserTabEvents[Event]>(name, ({ payload }) => {
      if (active && payload.tabId === tabId) accept(payload, false);
    });
    if (!active) return stop();
    remove = stop;
    const initial = await read?.();
    if (active && initial) accept(initial, true);
  })().catch((cause) => {
    if (active) onError?.(browserErrorMessage(cause));
  });
  return () => {
    active = false;
    remove?.();
  };
}

/** Subscribes and drops a stale initial read if an event arrived first. */
export function subscribeLatestBrowserTab<Event extends keyof BrowserTabEvents>(
  name: Event,
  tabId: string,
  accept: (payload: BrowserTabEvents[Event]) => void,
  read: () => Promise<BrowserTabEvents[Event]>,
  onError?: (message: string) => void,
): () => void {
  let events = 0;
  let readEpoch = 0;
  return subscribeBrowserTab(
    name,
    tabId,
    (payload, initial) => {
      if (initial && readEpoch !== events) return;
      if (!initial) events += 1;
      accept(payload);
    },
    () => {
      readEpoch = events;
      return read();
    },
    onError,
  );
}

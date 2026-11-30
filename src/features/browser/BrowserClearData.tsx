import { useState } from "react";

import { listenNative } from "../../ports/desktopRuntime";
import { useWorkbenchStore } from "../../app/store";
import { ConfirmDialog } from "../../ui/ConfirmDialog";
import { useClearProgress } from "./browserClearProgress";
import { reconcileNativeClosedBrowserTabs } from "../../app/tabClosing";
import {
  browserClearData,
  type BrowserClearDataCompletion,
} from "../../ports/nativeBrowserPort";

function syncClearState(
  error: string | null,
  success: string | null,
  busy?: boolean,
) {
  useClearProgress.setState(
    busy === undefined ? { error, success } : { busy, error, success },
  );
  useWorkbenchStore.setState({ error, browserClearNotice: success });
}

export function BrowserClearData({
  menuItem = false,
  buttonClassName,
  describedBy,
}: {
  menuItem?: boolean;
  buttonClassName?: string;
  describedBy?: string;
}) {
  const { busy, error, success } = useClearProgress();
  const [confirming, setConfirming] = useState(false);

  async function clear() {
    if (useClearProgress.getState().busy) return;
    setConfirming(false);
    syncClearState(null, null, true);
    let unlisten: (() => void) | undefined;
    let pending = false;
    let completion: BrowserClearDataCompletion | null = null;
    const finish = (outcome: BrowserClearDataCompletion) => {
      unlisten?.();
      unlisten = undefined;
      syncClearState(
        outcome.error,
        outcome.cleared ? "Browsing data cleared." : null,
        false,
      );
    };
    try {
      unlisten = await listenNative<BrowserClearDataCompletion>(
        "browser:clear-data-complete",
        (event) => {
          completion = event.payload;
          if (pending) finish(event.payload);
        },
      );
      const result = await browserClearData();
      reconcileNativeClosedBrowserTabs(
        useWorkbenchStore.setState,
        useWorkbenchStore.getState,
        result.closedTabIds,
      );
      if (result.pending) {
        pending = true;
        syncClearState(result.error, null);
        if (completion) finish(completion);
        return;
      }
      unlisten();
      unlisten = undefined;
      if (!result.cleared) {
        syncClearState(
          result.error ?? "Browser data could not be cleared.",
          null,
        );
      } else {
        syncClearState(null, "Browsing data cleared.");
      }
    } catch (cause) {
      unlisten?.();
      syncClearState(String(cause).slice(0, 512), null);
    } finally {
      if (!pending) useClearProgress.setState({ busy: false });
    }
  }

  return (
    <div
      className={
        menuItem
          ? "browser-clear-data browser-clear-data--menu"
          : "browser-clear-data"
      }
    >
      <button
        className={buttonClassName}
        type="button"
        role={menuItem ? "menuitem" : undefined}
        disabled={busy}
        aria-describedby={describedBy}
        onClick={() => setConfirming(true)}
      >
        {busy ? "Clearing browser data…" : "Clear browsing data"}
      </button>
      {error ? <span role="alert">{error}</span> : null}
      {success ? <span role="status">{success}</span> : null}
      {confirming ? (
        <ConfirmDialog
          title="Clear browsing data?"
          description="Clear browser history, cookies, and site storage? All browser tabs will close and agent access will be revoked. Sage and preview data stay intact."
          confirmLabel="Clear browsing data"
          onCancel={() => setConfirming(false)}
          onConfirm={() => void clear()}
        />
      ) : null}
    </div>
  );
}

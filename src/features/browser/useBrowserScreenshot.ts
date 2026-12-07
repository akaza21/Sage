import type { BrowserNavigation } from "../../ports/nativeBrowserPort";
import { useEffect, useRef, useState } from "react";

const COPIED = "Screenshot copied to clipboard";

/** Callers bump `epoch` on navigation, dropping a capture still in flight. */
export function useBrowserScreenshot(
  tabId: string,
  onError: (message: string | null) => void,
) {
  const epoch = useRef(0);
  const [status, setStatus] = useState<string | null>(null);
  useEffect(() => {
    if (status !== COPIED) return;
    const timeout = setTimeout(() => setStatus(null), 5_000);
    return () => clearTimeout(timeout);
  }, [status]);
  async function copy(revision: string | undefined) {
    if (!revision) return;
    const started = epoch.current;
    onError(null);
    setStatus("Capturing screenshot…");
    try {
      const { copyPageScreenshot } = await import("./browserClipboard");
      if (
        await copyPageScreenshot(
          tabId,
          revision,
          () => started === epoch.current,
        )
      )
        setStatus(COPIED);
    } catch (cause) {
      if (started !== epoch.current) return;
      setStatus(null);
      onError(`Screenshot could not be copied: ${String(cause).slice(0, 384)}`);
    }
  }
  return { status, setStatus, epoch, copy };
}

export function useBrowserDeviceTrigger(
  tabId: string,
  status: BrowserNavigation | null,
) {
  const [device, setDevice] = useState({
    tabId,
    open: false,
    restored: false,
  });
  // The toolbar stays loaded once shown, so closing it can reset the page.
  const [loaded, setLoaded] = useState(false);
  if (device.tabId !== tabId) {
    setDevice({ tabId, open: false, restored: false });
  } else if (status && !device.restored) {
    setDevice({
      tabId,
      open: device.open || Boolean(status.device || status.deviceUnconfirmed),
      restored: true,
    });
  }
  if (device.open && !loaded) setLoaded(true);
  return {
    open: device.tabId === tabId && device.open,
    restored: status?.deviceUnconfirmed
      ? ("unconfirmed" as const)
      : (status?.device ?? null),
    loaded,
    setOpen: (open: boolean) =>
      setDevice((current) =>
        current.tabId === tabId ? { ...current, open } : current,
      ),
  };
}

import { useEffect } from "react";

const OVERLAY_KEEP = ".project-sidebar,.title-bar,.menu-popover,dialog";

/**
 * While the auto-hidden panel floats over the chat, a press anywhere outside
 * it (except the title bar or a portaled menu/dialog) or an unhandled Escape
 * puts it away.
 */
export function useNavigationOverlayDismiss(
  open: boolean,
  dismiss: () => void,
) {
  useEffect(() => {
    if (!open) return;
    const away = (event: Event) => {
      if (
        event instanceof KeyboardEvent
          ? event.key === "Escape" && !event.defaultPrevented
          : !(event.target as Element).closest?.(OVERLAY_KEEP)
      )
        dismiss();
    };
    document.addEventListener("pointerdown", away, true);
    document.addEventListener("keydown", away);
    return () => {
      document.removeEventListener("pointerdown", away, true);
      document.removeEventListener("keydown", away);
    };
  }, [open, dismiss]);
}

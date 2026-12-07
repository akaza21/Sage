import { useCallback, useEffect, useLayoutEffect, useRef } from "react";

const label = (element: Element) =>
  element.getAttribute("aria-label") ?? element.textContent?.trim() ?? "";

/** The folded rail loads lazily; restore when its ref mounts, unless focus
 * moved meanwhile. */
export function useNavigationFocusCarry(collapsed: boolean) {
  const focused = useRef<Element | null>(null);
  const pending = useRef<string | null>(null);
  const rail = useRef<HTMLElement | null>(null);
  useEffect(() => {
    const enter = (event: FocusEvent) => {
      pending.current = null;
      const target = event.target as Element;
      focused.current = target.closest?.(".project-sidebar") ? target : null;
    };
    // Forget a deliberate blur, but keep a control the swap removed: some
    // engines fire focusout during removal, so judge once it has settled.
    const leave = (event: FocusEvent) => {
      const target = event.target as Element;
      queueMicrotask(() => {
        if (focused.current === target && target.isConnected)
          focused.current = null;
      });
    };
    document.addEventListener("focusin", enter);
    document.addEventListener("focusout", leave);
    return () => {
      document.removeEventListener("focusin", enter);
      document.removeEventListener("focusout", leave);
    };
  }, []);
  const restore = useCallback((node: HTMLElement) => {
    const name = pending.current;
    pending.current = null;
    if (name === null) return;
    if ((document.activeElement ?? document.body) !== document.body) return;
    const controls = [...node.querySelectorAll<HTMLElement>("button")];
    (
      controls.find((control) => label(control) === name) ?? controls[0]
    )?.focus();
  }, []);
  useLayoutEffect(() => {
    const previous = focused.current;
    pending.current = null;
    if (!previous || previous.isConnected) return;
    focused.current = null;
    pending.current = label(previous);
    if (rail.current) restore(rail.current);
  }, [collapsed, restore]);
  return useCallback(
    (node: HTMLElement | null) => {
      rail.current = node;
      if (node) restore(node);
    },
    [restore],
  );
}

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

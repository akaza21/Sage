import { useLayoutEffect, useRef } from "react";

const TEXT_ENTRY_SELECTOR =
  "input:not([type]), input[type=text], input[type=email], input[type=password], input[type=url], input[type=tel], input[type=number], input[type=date], input[type=time], input[type=datetime-local], input[type=month], input[type=week], textarea, [contenteditable=true]";

/** Escape belongs to a field being typed in, not to the Settings dialog or drawer. */
export function keepsSettingsEscape(target: Element | null): boolean {
  return Boolean(
    target?.closest(TEXT_ENTRY_SELECTOR) ||
    (target instanceof HTMLInputElement &&
      target.type === "search" &&
      target.value),
  );
}

const escapeStack: Array<() => void> = [];

/** Invokes the innermost nested Settings drawer Escape handler, if any. */
export function dismissNestedSettingsLayer(): boolean {
  const top = escapeStack[escapeStack.length - 1];
  if (!top) return false;
  top();
  return true;
}

/** Registers an expanded drawer or sub-panel so Escape collapses it before closing Settings. */
export function useSettingsEscapeLayer(
  active: boolean,
  onEscape: () => void,
): void {
  const onEscapeRef = useRef(onEscape);
  useLayoutEffect(() => {
    onEscapeRef.current = onEscape;
  });

  useLayoutEffect(() => {
    if (!active) return;
    const entry = () => onEscapeRef.current();
    escapeStack.push(entry);
    return () => {
      const index = escapeStack.lastIndexOf(entry);
      if (index >= 0) escapeStack.splice(index, 1);
    };
  }, [active]);
}

import { useEffect, useMemo, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { MenuPopover } from "../ui/MenuPopover";
import { pointerPopoverPosition } from "../ui/pointerPopoverPosition";

export interface TerminalClipboardTarget {
  hasSelection?: () => boolean;
  getSelection?: () => string;
  clearSelection?: () => void;
  paste: (data: string) => void;
  clear?: () => void;
  focus: () => void;
  attachCustomKeyEventHandler?: (
    handler: (event: KeyboardEvent) => boolean,
  ) => void;
}

export type TerminalExtrasMounter = (
  element: HTMLElement,
  terminal: TerminalClipboardTarget,
  sessionId: string,
  active: () => boolean,
  onKill?: () => void,
) => () => void;

type TerminalMenuRequest = {
  sessionId: string;
  point: { x: number; y: number };
  trigger: HTMLElement;
  term: TerminalClipboardTarget;
  okPaste: () => boolean;
  onKill?: () => void;
};

let activeMenu: TerminalMenuRequest | null = null;
let pushMenu: ((next: TerminalMenuRequest | null) => void) | null = null;
const setMenu = (next: TerminalMenuRequest | null) => {
  activeMenu = next;
  pushMenu?.(next);
};

export function copyTerminalSelection(term: TerminalClipboardTarget): boolean {
  const text = term.getSelection?.();
  if (!text) return false;
  void navigator.clipboard?.writeText(text).catch(() => {});
  term.clearSelection?.();
  return true;
}

export function pasteTerminalClipboard(
  term: TerminalClipboardTarget,
  active: () => boolean,
): void {
  if (!active()) return;
  void navigator.clipboard
    ?.readText()
    .then((text) => {
      if (text && active()) term.paste(text);
    })
    .catch(() => {});
}

export const mountTerminalExtras: TerminalExtrasMounter = (
  element,
  term,
  sessionId,
  active,
  onKill,
) => {
  const nonMac = !/Mac/.test(navigator.platform ?? "");
  term.attachCustomKeyEventHandler?.((e) => {
    if (e.type !== "keydown" || !nonMac || !e.ctrlKey || e.altKey || e.metaKey)
      return true;
    const k = e.key.toLowerCase();
    if (k === "v") {
      e.preventDefault();
      pasteTerminalClipboard(term, active);
      return false;
    }
    if (
      k === "c" &&
      (e.shiftKey || term.hasSelection?.()) &&
      copyTerminalSelection(term)
    ) {
      e.preventDefault();
      return false;
    }
    return true;
  });
  const handleMenu = (e: MouseEvent) => {
    e.preventDefault();
    setMenu({
      sessionId,
      point: { x: e.clientX, y: e.clientY },
      trigger: element,
      term,
      okPaste: active,
      onKill,
    });
  };
  element.addEventListener("contextmenu", handleMenu);
  return () => {
    element.removeEventListener("contextmenu", handleMenu);
    if (activeMenu?.sessionId === sessionId) setMenu(null);
  };
};

function TerminalContextMenuPopover({
  menu,
  onDismiss,
}: {
  menu: TerminalMenuRequest;
  onDismiss: () => void;
}) {
  const { term, trigger, onKill } = menu;
  const triggerRef = useMemo(() => ({ current: trigger }), [trigger]);
  const finish = (action?: () => void, refocus = true) => {
    action?.();
    if (refocus) term.focus();
    onDismiss();
  };
  return (
    <MenuPopover
      id={`terminal-context-menu-${menu.sessionId}`}
      open
      ariaLabel="Terminal actions"
      className="menu-popover--editor editor-menu popup-material"
      triggerRef={triggerRef}
      positionAt={(popover) => pointerPopoverPosition(menu.point, popover)}
      onDismiss={() => finish()}
    >
      {(
        [
          [
            "Copy",
            !term.hasSelection?.(),
            () => finish(() => void copyTerminalSelection(term)),
          ],
          [
            "Paste",
            !menu.okPaste(),
            () => finish(() => pasteTerminalClipboard(term, menu.okPaste)),
          ],
          ["Clear", false, () => finish(() => term.clear?.())],
          ...(onKill
            ? ([["Kill", false, () => finish(onKill, false)]] as const)
            : []),
        ] as const
      ).map(([label, disabled, onClick]) => (
        <button
          key={label}
          type="button"
          role="menuitem"
          className="menu-item"
          disabled={disabled}
          onClick={onClick}
        >
          {label}
        </button>
      ))}
    </MenuPopover>
  );
}

let hostRoot: Root | null = null;
const seen = new WeakSet<HTMLElement>();
let seq = 0;

function TerminalMenuHost() {
  const [menu, setState] = useState(activeMenu);
  useEffect(() => {
    pushMenu = setState;
    return () => {
      if (pushMenu === setState) pushMenu = null;
    };
  }, []);
  return menu ? (
    <TerminalContextMenuPopover menu={menu} onDismiss={() => setMenu(null)} />
  ) : null;
}

let installed = false;
function install(): void {
  if (installed || typeof document === "undefined") return;
  installed = true;
  const onTerm = (ev: Event) => {
    const el =
      ev.target instanceof Element
        ? ev.target.closest<HTMLElement>(".terminal-dock__screen")
        : null;
    if (!el) return;
    if (ev.type === "contextmenu") ev.preventDefault();
    bind(el, ev instanceof MouseEvent ? ev : undefined);
  };
  document.addEventListener("focusin", onTerm, true);
  document.addEventListener("contextmenu", onTerm, true);
}
install();

export function bind(el: HTMLElement, ev?: MouseEvent): void {
  if (!hostRoot) {
    const node = document.createElement("div");
    document.body.appendChild(node);
    hostRoot = createRoot(node);
    hostRoot.render(<TerminalMenuHost />);
  }
  if (!seen.has(el)) {
    const pair = (
      el as unknown as { __t?: [TerminalClipboardTarget, () => boolean] }
    ).__t;
    if (!pair) return;
    seen.add(el);
    mountTerminalExtras(el, pair[0], String(++seq), pair[1], () => {
      el.closest(".terminal-dock")
        ?.querySelector<HTMLButtonElement>(
          '.terminal-dock__tab:has([aria-selected="true"]) [aria-label="Close terminal tab"]',
        )
        ?.click();
    });
  }
  if (ev?.type === "contextmenu") {
    el.dispatchEvent(
      new MouseEvent("contextmenu", {
        bubbles: false,
        cancelable: true,
        clientX: ev.clientX,
        clientY: ev.clientY,
      }),
    );
  }
}

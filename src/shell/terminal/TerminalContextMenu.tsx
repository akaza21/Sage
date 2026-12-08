import { useEffect, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { isTauriRuntime } from "../../ports/desktopRuntime";
import { readTerminalClipboardText } from "../../ports/workbenchNativePort";
import { MenuPopover } from "../../ui/MenuPopover";
import { pointerPopoverPosition } from "../../ui/pointerPopoverPosition";

export interface TerminalClipboardTarget {
  options?: { theme?: Record<string, string | undefined> | object };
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

type MenuReq = {
  id: string;
  pt: { x: number; y: number };
  el: HTMLElement;
  term: TerminalClipboardTarget;
  ok: () => boolean;
  kill?: () => void;
};

let activeMenu: MenuReq | null = null;
let pushMenu: ((next: MenuReq | null) => void) | null = null;
const setMenu = (next: MenuReq | null) => {
  activeMenu = next;
  pushMenu?.(next);
};

function copySel(term: TerminalClipboardTarget): boolean {
  const text = term.getSelection?.();
  if (!text) return false;
  void navigator.clipboard?.writeText(text).catch(() => {});
  term.clearSelection?.();
  return true;
}

function pasteClip(term: TerminalClipboardTarget, active: () => boolean): void {
  if (!active()) return;
  void (async () => {
    const text =
      (isTauriRuntime()
        ? await readTerminalClipboardText().catch(() => "")
        : "") || (await navigator.clipboard?.readText?.().catch(() => ""));
    if (text && active()) term.paste(text);
  })();
}

let hostRoot: Root | null = null;

export const mountTerminalExtras: TerminalExtrasMounter = (
  el,
  term,
  id,
  ok,
  kill,
) => {
  if (!hostRoot && typeof document !== "undefined") {
    hostRoot = createRoot(
      document.body.appendChild(document.createElement("div")),
    );
    hostRoot.render(<TerminalMenuHost />);
  }
  const nonMac = !/Mac/.test(navigator.platform ?? "");
  term.attachCustomKeyEventHandler?.((e) => {
    if (e.type !== "keydown" || !nonMac || !e.ctrlKey || e.altKey || e.metaKey)
      return true;
    const k = e.key.toLowerCase();
    if (k === "v") {
      e.preventDefault();
      pasteClip(term, ok);
      return false;
    }
    if (k === "c" && (e.shiftKey || term.hasSelection?.()) && copySel(term)) {
      e.preventDefault();
      return false;
    }
    return true;
  });
  const onMenu = (e: MouseEvent) => {
    e.preventDefault();
    setMenu({ id, pt: { x: e.clientX, y: e.clientY }, el, term, ok, kill });
  };
  el.addEventListener("contextmenu", onMenu);
  return () => {
    el.removeEventListener("contextmenu", onMenu);
    if (activeMenu?.id === id) setMenu(null);
  };
};

function TerminalMenuHost() {
  const [m, setState] = useState(activeMenu);
  useEffect(() => {
    pushMenu = setState;
    return () => {
      if (pushMenu === setState) pushMenu = null;
    };
  }, []);
  if (!m) return null;
  const run = (fn?: () => void, refocus = true) => {
    fn?.();
    if (refocus) m.term.focus();
    setMenu(null);
  };
  const items: Array<readonly [string, boolean, () => void]> = [
    ["Copy", !m.term.hasSelection?.(), () => run(() => copySel(m.term))],
    ["Paste", !m.ok(), () => run(() => pasteClip(m.term, m.ok))],
    ["Clear", false, () => run(() => m.term.clear?.())],
  ];
  if (m.kill) items.push(["Kill", false, () => run(m.kill, false)]);
  return (
    <MenuPopover
      id={`terminal-context-menu-${m.id}`}
      open
      ariaLabel="Terminal actions"
      className="menu-popover--editor editor-menu popup-material"
      triggerRef={{ current: m.el }}
      positionAt={(p) => pointerPopoverPosition(m.pt, p)}
      onDismiss={() => run()}
    >
      {items.map(([label, disabled, onClick]) => (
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

const ANSI = "Black,Red,Green,Yellow,Blue,Magenta,Cyan,White".split(",");

export function syncTerminalTheme(term: TerminalClipboardTarget): void {
  if (!term.options) return;
  const s = getComputedStyle(document.documentElement);
  const g = (k: string) => s.getPropertyValue(`--${k}`).trim() || undefined;
  const fg = g("color-text-primary");
  const next: Record<string, string | undefined> = {
    background: g("color-canvas"),
    foreground: fg,
    cursor: fg,
    selectionBackground: g("color-selection"),
  };
  if (!matchMedia?.("(forced-colors: active)")?.matches) {
    for (const c of ANSI) {
      const l = c.toLowerCase();
      next[l] = g(`term-${l}`);
      next[`bright${c}`] = g(`term-bright-${l}`);
    }
  }
  term.options.theme = next;
}

if (typeof document !== "undefined") {
  type TermTuple = [TerminalClipboardTarget, () => boolean];
  const seen = new WeakSet<HTMLElement>();
  let seq = 0;
  const attach = (el: HTMLElement | null) => {
    const pair = el && (el as unknown as { __t?: TermTuple }).__t;
    if (!pair) return;
    syncTerminalTheme(pair[0]);
    if (seen.has(el)) return;
    seen.add(el);
    mountTerminalExtras(el, pair[0], String(++seq), pair[1], () =>
      el
        .closest(".terminal-dock")
        ?.querySelector<HTMLButtonElement>(
          '.terminal-dock__tab:has([aria-selected="true"]) [aria-label="Close terminal tab"]',
        )
        ?.click(),
    );
  };
  const scan = () =>
    document
      .querySelectorAll<HTMLElement>(".terminal-dock__screen")
      .forEach(attach);
  const onEvent = (ev: Event) =>
    ev.target instanceof Element &&
    attach(ev.target.closest<HTMLElement>(".terminal-dock__screen"));
  document.addEventListener("focusin", onEvent, true);
  document.addEventListener("contextmenu", onEvent, true);
  window.addEventListener("sage:theme-change", scan);
  scan();
}

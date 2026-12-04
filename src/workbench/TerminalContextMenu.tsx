import { useEffect, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { invokeNative, isTauriRuntime } from "../ports/nativeInvoke";
import { MenuPopover } from "../ui/MenuPopover";
import { pointerPopoverPosition } from "../ui/pointerPopoverPosition";

export interface TerminalClipboardTarget {
  options?: { theme?: Record<string, string | undefined> };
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
      (await navigator.clipboard?.readText?.().catch(() => "")) ||
      (isTauriRuntime()
        ? await invokeNative<string>("read_terminal_clipboard_text").catch(
            () => "",
          )
        : "");
    if (text && active()) term.paste(text);
  })();
}

export const mountTerminalExtras: TerminalExtrasMounter = (
  el,
  term,
  id,
  ok,
  kill,
) => {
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

let hostRoot: Root | null = null;
const seen = new WeakSet<HTMLElement>();
let seq = 0;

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
type TermPair = [TerminalClipboardTarget, () => boolean];

function syncTheme(term: TerminalClipboardTarget) {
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
  const syncAll = () => {
    for (const el of document.querySelectorAll<HTMLElement>(
      ".terminal-dock__screen",
    )) {
      const pair = (el as unknown as { __t?: TermPair }).__t;
      if (pair) syncTheme(pair[0]);
    }
  };
  const onTerm = (ev: Event) => {
    const el =
      ev.target instanceof Element
        ? ev.target.closest<HTMLElement>(".terminal-dock__screen")
        : null;
    const pair =
      el && !seen.has(el)
        ? (el as unknown as { __t?: TermPair }).__t
        : undefined;
    if (!el || !pair) return;
    seen.add(el);
    if (!hostRoot) {
      hostRoot = createRoot(
        document.body.appendChild(document.createElement("div")),
      );
      hostRoot.render(<TerminalMenuHost />);
    }
    syncTheme(pair[0]);
    mountTerminalExtras(el, pair[0], String(++seq), pair[1], () =>
      el
        .closest(".terminal-dock")
        ?.querySelector<HTMLButtonElement>(
          '.terminal-dock__tab:has([aria-selected="true"]) [aria-label="Close terminal tab"]',
        )
        ?.click(),
    );
  };
  document.addEventListener("focusin", onTerm, true);
  document.addEventListener("contextmenu", onTerm, true);
  window.addEventListener("sage:theme-change", syncAll);
  syncAll();
}

export const TOOLTIP_DELAY_MS = 150;
export const TOOLTIP_SKIP_DELAY_MS = 300;
// Allow the pointer to cross the gap from the control to the tooltip.
export const TOOLTIP_HIDE_GRACE_MS = 100;
const GAP = 6;
const EDGE = 8;

// A native title wins: it stays on controls whose title says more than the
// label (a disabled reason, for example).
const ANCHOR = ":is([data-tooltip],.icon-button[aria-label]):not([title])";
const RAIL =
  ".project-sidebar__icon-rail,.activity-rail,.editor-rail,[data-tooltip-placement=right]";
const OVERLAY = ".menu-popover:not([hidden]),dialog[open]";
const clamp = (v: number, lo: number, hi: number) =>
  Math.max(lo, Math.min(hi, v));
const attr = (el: Element, name: string) => el.getAttribute(name);

function anchorOf(target: EventTarget | null): HTMLElement | null {
  return target instanceof Element ? target.closest<HTMLElement>(ANCHOR) : null;
}

function suppressed(el: HTMLElement) {
  return (
    (attr(el, "aria-expanded") === "true" &&
      el.hasAttribute("aria-haspopup")) ||
    Array.from(document.querySelectorAll(OVERLAY)).some((o) => !o.contains(el))
  );
}

function focusVisible(element: Element) {
  try {
    return element.matches(":focus-visible");
  } catch {
    // Engines without :focus-visible treat every focus as visible.
    return true;
  }
}

function place(node: HTMLElement, r: DOMRect, anchor: HTMLElement) {
  // Measure at the origin: a fixed box left near the right edge by the last
  // tooltip would wrap into the space that remains there.
  node.style.left = node.style.top = "0px";
  const { width: w, height: h } = node.getBoundingClientRect();
  const bar = anchor.closest(".title-bar,dialog")
    ? 0
    : (document.querySelector(".title-bar")?.getBoundingClientRect().bottom ??
      0);
  const minY = bar > 0 && r.top >= bar - 1 ? Math.max(EDGE, bar + 2) : EDGE;
  const maxX = Math.max(EDGE, window.innerWidth - EDGE - w);
  const maxY = Math.max(minY, window.innerHeight - EDGE - h);
  let left: number;
  let top: number;
  if (anchor.closest(RAIL)) {
    const right = r.right + GAP;
    left =
      right + w <= window.innerWidth - EDGE
        ? right
        : r.left - GAP - w >= EDGE
          ? r.left - GAP - w
          : maxX;
    top = clamp(r.top + (r.height - h) / 2, minY, maxY);
  } else {
    const above = r.top - GAP - h;
    top = above >= minY ? above : clamp(r.bottom + GAP, minY, maxY);
    left = clamp(r.left + (r.width - w) / 2, EDGE, maxX);
  }
  node.style.left = `${Math.round(left)}px`;
  node.style.top = `${Math.round(top)}px`;
}

/** The node is aria-hidden because the control keeps its accessible name. */
export function installTooltipLayer(): () => void {
  const doc = document;
  const win = window;
  const node = doc.createElement("div");
  node.className = "tooltip";
  node.setAttribute("role", "tooltip");
  node.setAttribute("aria-hidden", "true");
  node.hidden = true;
  doc.body.append(node);

  let anchor: HTMLElement | null = null;
  let ax = 0;
  let ay = 0;
  let shown = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let warmUntil = 0;
  const resize = new ResizeObserver(() => {
    if (!anchor) return;
    const b = anchor.getBoundingClientRect();
    if (
      !anchor.getClientRects().length ||
      Math.abs(b.left - ax) > 1 ||
      Math.abs(b.top - ay) > 1
    ) {
      hide();
    }
  });

  function hide() {
    clearTimeout(timer);
    if (shown) warmUntil = performance.now() + TOOLTIP_SKIP_DELAY_MS;
    resize.disconnect();
    anchor = null;
    shown = false;
    node.hidden = true;
  }

  function show() {
    const text = anchor?.isConnected
      ? anchor.dataset.tooltip || attr(anchor, "aria-label")
      : "";
    if (
      !anchor ||
      !text ||
      !anchor.getClientRects().length ||
      suppressed(anchor)
    )
      return hide();
    // Inside a modal <dialog> only the dialog's own top layer is visible.
    const host = anchor.closest("dialog") ?? doc.body;
    if (node.parentElement !== host) host.append(node);
    node.textContent = text;
    // tooltip.css shows the shortcut after the label, in grey.
    node.dataset.keys =
      attr(anchor, "aria-keyshortcuts")
        ?.replace("Control", "Ctrl")
        .replace("Meta+", "\u2318") ?? "";
    node.hidden = false;
    shown = true;
    const box = anchor.getBoundingClientRect();
    ax = box.left;
    ay = box.top;
    place(node, box, anchor);
    resize.observe(anchor);
  }

  function open(next: HTMLElement, immediate: boolean) {
    if (suppressed(next)) return hide();
    if (next === anchor) {
      if (shown || immediate) clearTimeout(timer);
      if (immediate && !shown) show();
      return;
    }
    const warm = shown || performance.now() < warmUntil;
    hide();
    anchor = next;
    if (immediate || warm) show();
    else timer = setTimeout(show, TOOLTIP_DELAY_MS);
  }

  function leave() {
    clearTimeout(timer);
    if (shown) timer = setTimeout(hide, TOOLTIP_HIDE_GRACE_MS);
    else hide();
  }

  const controller = new AbortController();
  const { signal } = controller;
  const options = { capture: true, signal };
  const on = <K extends keyof DocumentEventMap>(
    type: K,
    listener: (event: DocumentEventMap[K]) => void,
  ) => doc.addEventListener(type, listener, options);
  on("pointerover", (event) => {
    if (event.pointerType === "touch") return;
    const t = event.target as Node;
    const next = anchorOf(t);
    if (next) open(next, false);
    else if (node.contains(t)) clearTimeout(timer);
    else if (anchor && !anchor.contains(t)) leave();
  });
  on("pointerout", (event) => {
    const to = event.relatedTarget as Node | null;
    const from = event.target as Node;
    if (
      anchor &&
      (anchor.contains(from) || node.contains(from)) &&
      !(to && (anchor.contains(to) || node.contains(to)))
    )
      leave();
  });
  doc.documentElement.addEventListener("pointerleave", hide, { signal });
  on("focusin", (event) => {
    const next = anchorOf(event.target);
    if (next && focusVisible(next)) open(next, true);
  });
  on("focusout", (event) => {
    if (anchor?.contains(event.target as Node)) hide();
  });
  // The key is never taken, so Escape still closes the menu or dialog around
  // the control.
  on("keydown", hide);
  on("pointerdown", hide);
  on("scroll", (event) => {
    // Only a scroll that moves the control; a transcript streaming
    // elsewhere must not hide the composer's tooltips.
    const scroller = event.target;
    if (
      anchor &&
      (scroller === doc ||
        (scroller instanceof Node && scroller.contains(anchor)))
    )
      hide();
  });
  win.addEventListener("blur", hide, { signal });
  win.addEventListener("resize", hide, { signal });

  return () => {
    hide();
    controller.abort();
    node.remove();
  };
}

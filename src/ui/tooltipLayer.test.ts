import { fireEvent } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  installTooltipLayer,
  TOOLTIP_DELAY_MS,
  TOOLTIP_HIDE_GRACE_MS,
  TOOLTIP_SKIP_DELAY_MS,
} from "./tooltipLayer";

let uninstall: () => void;
let resized: (() => void) | undefined;

function rect(left: number, top: number, width: number, height: number) {
  return DOMRect.fromRect({ x: left, y: top, width, height });
}

beforeEach(() => {
  vi.useFakeTimers();
  // jsdom has no layout: a connected, unhidden element has one box.
  vi.spyOn(Element.prototype, "getClientRects").mockImplementation(function (
    this: Element,
  ) {
    const boxed = this.isConnected && !this.closest("[hidden]");
    return (boxed ? [rect(0, 100, 24, 24)] : []) as unknown as DOMRectList;
  });
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(callback: () => void) {
        resized = callback;
      }
      observe() {}
      disconnect() {}
    },
  );
  document.body.innerHTML = `
    <div id="pane">
      <button data-tooltip="Attach files"><svg></svg></button>
      <button class="icon-button" aria-label="New terminal"></button>
      <button class="icon-button" aria-label="Options" title="No options"></button>
      <button>Plain</button>
      <button data-tooltip="" aria-label="New chat" aria-keyshortcuts="Control+N"></button>
      <button data-tooltip="Archive chat" title="Archive is unavailable"></button>
    </div>`;
  uninstall = installTooltipLayer();
});

afterEach(() => {
  uninstall();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  document.body.innerHTML = "";
});

const button = (name: string) =>
  [...document.querySelectorAll("button")].find(
    (element) =>
      (element.dataset.tooltip ||
        element.getAttribute("aria-label") ||
        element.textContent) === name,
  )!;
const tooltip = () => document.querySelector<HTMLElement>('[role="tooltip"]')!;
const visible = () => (tooltip().hidden ? null : tooltip().textContent);

function hoverShown(name: string) {
  fireEvent.pointerOver(button(name));
  vi.advanceTimersByTime(TOOLTIP_DELAY_MS);
}

describe("installTooltipLayer", () => {
  it("shows 150 ms into a hover, including over the control's icon", () => {
    fireEvent.pointerOver(button("Attach files"));
    vi.advanceTimersByTime(149);
    fireEvent.pointerOver(button("Attach files").querySelector("svg")!);
    expect(visible()).toBeNull();
    vi.advanceTimersByTime(1);
    expect(visible()).toBe("Attach files");
    expect(tooltip()).toHaveAttribute("aria-hidden", "true");
  });

  it("ignores touch", () => {
    fireEvent.pointerOver(button("Attach files"), { pointerType: "touch" });
    vi.advanceTimersByTime(TOOLTIP_DELAY_MS);
    expect(visible()).toBeNull();
  });

  it("shows the next control at once after one was shown, then cools down", () => {
    hoverShown("Attach files");
    fireEvent.pointerOver(button("New terminal"));
    expect(visible()).toBe("New terminal");
    fireEvent.pointerDown(button("New terminal"));
    expect(visible()).toBeNull();
    vi.advanceTimersByTime(TOOLTIP_SKIP_DELAY_MS);
    fireEvent.pointerOver(button("Attach files"));
    expect(visible()).toBeNull();
  });

  it("stays while the pointer moves onto it, and hides after leaving both", () => {
    hoverShown("Attach files");
    fireEvent.pointerOut(button("Attach files"), { relatedTarget: tooltip() });
    fireEvent.pointerOver(tooltip());
    vi.advanceTimersByTime(TOOLTIP_HIDE_GRACE_MS);
    expect(visible()).toBe("Attach files");
    fireEvent.pointerOut(tooltip(), { relatedTarget: button("Plain") });
    vi.advanceTimersByTime(TOOLTIP_HIDE_GRACE_MS);
    expect(visible()).toBeNull();
  });

  it("hides when the pointer leaves the window, and cancels a pending one", () => {
    hoverShown("Attach files");
    fireEvent.pointerOut(button("Attach files"), { relatedTarget: null });
    vi.advanceTimersByTime(TOOLTIP_HIDE_GRACE_MS);
    expect(visible()).toBeNull();
    vi.advanceTimersByTime(TOOLTIP_SKIP_DELAY_MS);

    fireEvent.pointerOver(button("Attach files"));
    fireEvent.pointerOut(button("Attach files"), { relatedTarget: null });
    vi.advanceTimersByTime(TOOLTIP_DELAY_MS);
    expect(visible()).toBeNull();
  });

  it("leaves a control with a native title to that title", () => {
    hoverShown("Options");
    expect(visible()).toBeNull();
    hoverShown("Archive chat");
    expect(visible()).toBeNull();
  });

  it("shows the accessible name for an empty data-tooltip, then its shortcut", () => {
    hoverShown("New chat");
    expect(visible()).toBe("New chat");
    expect(tooltip()).toHaveAttribute("data-keys", "Ctrl+N");
    fireEvent.pointerOver(button("Attach files"));
    expect(visible()).toBe("Attach files");
    expect(tooltip()).toHaveAttribute("data-keys", "");
  });

  it("reuses one tooltip node for every control", () => {
    hoverShown("Attach files");
    fireEvent.pointerOver(button("New terminal"));
    fireEvent.pointerOver(button("New chat"));
    expect(document.querySelectorAll('[role="tooltip"]')).toHaveLength(1);
  });

  it("shows at once on keyboard focus but not on pointer focus", () => {
    const attach = button("Attach files");
    const matches = vi.spyOn(attach, "matches");
    matches.mockReturnValue(false);
    fireEvent.focusIn(attach);
    expect(visible()).toBeNull();
    matches.mockReturnValue(true);
    fireEvent.focusIn(attach);
    expect(visible()).toBe("Attach files");
    fireEvent.focusOut(attach);
    expect(visible()).toBeNull();
  });

  it("keeps a hover tooltip when focus moves to something without one", () => {
    hoverShown("Attach files");
    fireEvent.focusIn(button("Plain"));
    expect(visible()).toBe("Attach files");
  });

  it("hides on any key, without taking Escape from the dialog around it", () => {
    hoverShown("Attach files");
    const pane = vi.fn();
    document.getElementById("pane")!.addEventListener("keydown", pane);
    fireEvent.keyDown(button("Attach files"), { key: "Escape" });
    expect(visible()).toBeNull();
    expect(pane).toHaveBeenCalledOnce();
    vi.advanceTimersByTime(TOOLTIP_SKIP_DELAY_MS);
    hoverShown("Attach files");
    fireEvent.keyDown(button("Attach files"), { key: "Enter" });
    expect(visible()).toBeNull();
  });

  it("hides when the control's own container scrolls, not for other scrolls", () => {
    const elsewhere = document.createElement("div");
    document.body.append(elsewhere);
    hoverShown("Attach files");
    fireEvent.scroll(elsewhere);
    expect(visible()).toBe("Attach files");
    fireEvent.scroll(document.getElementById("pane")!);
    expect(visible()).toBeNull();
  });

  it("hides when the shown control is hidden or removed", () => {
    hoverShown("Attach files");
    document.getElementById("pane")!.hidden = true;
    resized?.();
    expect(visible()).toBeNull();
  });

  it("does not show a control that was removed before the delay ended", () => {
    fireEvent.pointerOver(button("Attach files"));
    button("Attach files").remove();
    vi.advanceTimersByTime(TOOLTIP_DELAY_MS);
    expect(visible()).toBeNull();
  });

  it("renders inside a modal dialog so the dialog does not cover it", () => {
    const dialog = document.createElement("dialog");
    dialog.innerHTML = `<button data-tooltip="Close dialog"></button>`;
    document.body.append(dialog);
    hoverShown("Close dialog");
    expect(tooltip().parentElement).toBe(dialog);
    expect(visible()).toBe("Close dialog");
  });

  it("sits above the control, below it near the top edge, inside the window", () => {
    vi.spyOn(tooltip(), "getBoundingClientRect").mockReturnValue(
      rect(0, 0, 100, 20),
    );
    const attach = button("Attach files");
    const anchor = vi.spyOn(attach, "getBoundingClientRect");
    anchor.mockReturnValue(rect(200, 300, 24, 24));
    hoverShown("Attach files");
    expect(tooltip().style.left).toBe("162px");
    expect(tooltip().style.top).toBe("274px");

    fireEvent.pointerDown(attach);
    anchor.mockReturnValue(rect(2, 4, 24, 24));
    hoverShown("Attach files");
    expect(tooltip().style.left).toBe("8px");
    expect(tooltip().style.top).toBe("34px");
  });

  it("places tooltips to the right of vertical icon rails without covering sibling icons", () => {
    vi.spyOn(tooltip(), "getBoundingClientRect").mockReturnValue(
      rect(0, 0, 96, 20),
    );
    const rail = document.createElement("nav");
    rail.className = "project-sidebar__icon-rail";
    rail.innerHTML = `<button data-tooltip="Spaces"></button>`;
    document.body.append(rail);
    const spaces = rail.querySelector("button")!;
    vi.spyOn(spaces, "getBoundingClientRect").mockReturnValue(
      rect(7, 220, 34, 34),
    );

    hoverShown("Spaces");
    expect(tooltip().style.left).toBe("47px");
    expect(tooltip().style.top).toBe("227px");

    fireEvent.pointerDown(spaces);
    const explicit = document.createElement("button");
    explicit.dataset.tooltip = "Explorer";
    explicit.dataset.tooltipPlacement = "right";
    document.body.append(explicit);
    vi.spyOn(explicit, "getBoundingClientRect").mockReturnValue(
      rect(6, 752, 34, 34),
    );
    hoverShown("Explorer");
    expect(tooltip().style.left).toBe("46px");
    expect(Number.parseInt(tooltip().style.top, 10)).toBeLessThanOrEqual(
      window.innerHeight - 8 - 20,
    );
  });

  it("flips tooltips below controls near the title bar instead of overlapping it", () => {
    vi.spyOn(tooltip(), "getBoundingClientRect").mockReturnValue(
      rect(0, 0, 140, 20),
    );
    const bar = document.createElement("header");
    bar.className = "title-bar";
    vi.spyOn(bar, "getBoundingClientRect").mockReturnValue(
      rect(0, 0, 1024, 40),
    );
    document.body.append(bar);

    const restore = document.createElement("button");
    restore.dataset.tooltip = "Restore resource pane";
    document.body.append(restore);
    vi.spyOn(restore, "getBoundingClientRect").mockReturnValue(
      rect(880, 44, 28, 28),
    );

    hoverShown("Restore resource pane");
    expect(tooltip().style.top).toBe("78px");
  });

  it("hides immediately on window resize and anchor layout shifts", () => {
    const attach = button("Attach files");
    let anchorRect = rect(200, 300, 24, 24);
    vi.spyOn(attach, "getBoundingClientRect").mockImplementation(
      () => anchorRect,
    );
    hoverShown("Attach files");
    expect(visible()).toBe("Attach files");

    fireEvent(window, new Event("resize"));
    expect(visible()).toBeNull();

    vi.advanceTimersByTime(TOOLTIP_SKIP_DELAY_MS);
    hoverShown("Attach files");
    expect(visible()).toBe("Attach files");

    // Initial ResizeObserver tick with unchanged coordinates keeps tooltip open.
    resized?.();
    expect(visible()).toBe("Attach files");

    // Layout shift hides the tooltip so it cannot linger stranded.
    anchorRect = rect(400, 300, 24, 24);
    resized?.();
    expect(visible()).toBeNull();
  });

  it("suppresses tooltips on expanded popup triggers and while an external popover is open", () => {
    const trigger = document.createElement("button");
    trigger.dataset.tooltip = "Composer options";
    trigger.setAttribute("aria-haspopup", "menu");
    trigger.setAttribute("aria-expanded", "true");
    document.body.append(trigger);

    hoverShown("Composer options");
    expect(visible()).toBeNull();

    // Non-popup expanded disclosures (e.g. sidebar toggle) still show tooltips.
    const toggle = document.createElement("button");
    toggle.dataset.tooltip = "Hide sidebar";
    toggle.setAttribute("aria-expanded", "true");
    document.body.append(toggle);
    hoverShown("Hide sidebar");
    expect(visible()).toBe("Hide sidebar");

    // An open menu popover suppresses tooltips on controls outside the popover.
    fireEvent.pointerDown(toggle);
    const popover = document.createElement("div");
    popover.className = "menu-popover";
    popover.innerHTML = `<button data-tooltip="Inside popover"></button>`;
    document.body.append(popover);

    hoverShown("Attach files");
    expect(visible()).toBeNull();
    hoverShown("Inside popover");
    expect(visible()).toBe("Inside popover");
  });

  it("removes its node and listeners when uninstalled", () => {
    uninstall();
    expect(document.querySelector('[role="tooltip"]')).toBeNull();
    hoverShown("Attach files");
    expect(document.querySelector('[role="tooltip"]')).toBeNull();
    uninstall = installTooltipLayer();
  });
});

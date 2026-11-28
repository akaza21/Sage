import { afterEach, expect, it, vi } from "vitest";

import {
  inFixedContainingBlock,
  menuPopoverPosition,
} from "./menuPopoverPosition";

afterEach(() => {
  document.body.replaceChildren();
  vi.restoreAllMocks();
});

it("opens downward when an upward composer menu would cover the empty-chat heading", () => {
  document.body.innerHTML =
    '<section class="chat-surface"><section class="chat-home"><h3>What should we work on?</h3></section><div class="chat-dock-frame"><button>Choose project</button></div></section><div id="menu"></div>';
  const trigger = document.querySelector("button")!;
  const menu = document.getElementById("menu")!;
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
    function (this: HTMLElement) {
      if (this.classList.contains("chat-home"))
        return new DOMRect(200, 190, 500, 64);
      if (this.classList.contains("chat-dock-frame"))
        return new DOMRect(200, 275, 500, 140);
      if (this === menu) return new DOMRect(0, 0, 224, 210);
      return new DOMRect(350, 275, 100, 28);
    },
  );
  const result = menuPopoverPosition(
    trigger,
    menu,
    trigger,
    4,
    false,
    "above-start",
  );
  expect(result.top).toBe(307);
  // A menu below its anchor starts its open motion 4 px up, at the anchor.
  expect(result).toHaveProperty("--menu-shift", "-4px");
});

it.each([320, 480, 800])(
  "keeps the entire dock menu inside a %i px viewport when heading avoidance cannot fit",
  (height) => {
    vi.spyOn(window, "innerHeight", "get").mockReturnValue(height);
    document.body.innerHTML =
      '<section class="chat-surface"><section class="chat-home"></section><div class="chat-dock-frame"><button>Choose project</button></div></section><div id="menu"></div>';
    const trigger = document.querySelector("button")!;
    const menu = document.getElementById("menu")!;
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
      function (this: HTMLElement) {
        if (this.classList.contains("chat-home"))
          return new DOMRect(200, 190, 500, 64);
        if (this.classList.contains("chat-dock-frame"))
          return new DOMRect(200, 275, 500, 140);
        if (this === menu) return new DOMRect(0, 0, 224, 270);
        return new DOMRect(350, 275, 100, 28);
      },
    );
    const result = menuPopoverPosition(
      trigger,
      menu,
      trigger,
      4,
      false,
      "above-start",
    );
    expect(Number(result.top)).toBeGreaterThanOrEqual(8);
    expect(Number(result.top) + 270).toBeLessThanOrEqual(height - 8);
    expect(Number(result.left)).toBeGreaterThanOrEqual(8);
    expect(Number(result.left) + 224).toBeLessThanOrEqual(
      window.innerWidth - 8,
    );
  },
);

it("opens a composer popover above the changed-files summary instead of covering it", () => {
  document.body.innerHTML =
    '<section class="chat-surface"><div class="chat-dock-frame"><div class="chat-edit-summary-zone">2 files changed</div><form class="composer"><button>Effort</button></form></div></section><div class="composer__effort-menu"></div>';
  const trigger = document.querySelector("button")!;
  const menu = document.querySelector<HTMLElement>(".composer__effort-menu")!;
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
    function (this: HTMLElement) {
      if (this.classList.contains("chat-dock-frame"))
        return new DOMRect(0, 615, 600, 145);
      if (this.classList.contains("chat-edit-summary-zone"))
        return new DOMRect(0, 615, 600, 30);
      if (this === menu) return new DOMRect(0, 0, 232, 100);
      return new DOMRect(400, 720, 24, 28);
    },
  );
  const result = menuPopoverPosition(trigger, menu, trigger, 4, false);
  expect(result.top).toBe(511);
  expect(Number(result.top) + 100 + 4).toBe(615);
});

function mount(style: Partial<CSSStyleDeclaration>) {
  const dialog = document.createElement("div");
  Object.assign(dialog.style, style);
  dialog.getBoundingClientRect = () =>
    ({ left: 25, top: 61, right: 625, bottom: 461 }) as DOMRect;
  const popover = document.createElement("div");
  dialog.append(popover);
  document.body.append(dialog);
  return popover;
}

it("shifts a viewport position into a transformed dialog's box", () => {
  const popover = mount({ transform: "translateY(2px)" });
  expect(
    inFixedContainingBlock(
      { left: 56, top: 275, visibility: "visible" },
      popover,
    ),
  ).toEqual({ left: 31, top: 214, visibility: "visible" });
});

it("leaves a position alone when no ancestor contains fixed elements", () => {
  const popover = mount({});
  const position = { left: 56, top: 275 };
  expect(inFixedContainingBlock(position, popover)).toBe(position);
});

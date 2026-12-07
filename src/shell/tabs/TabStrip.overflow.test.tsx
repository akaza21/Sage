import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useWorkbenchStore } from "../../app/store";
import type { WorkbenchTab } from "../../domain/chat";
import { TabStrip } from "./TabStrip";
import { tab } from "../../test/__tests__/factories";

const initialState = useWorkbenchStore.getState();

afterEach(() => {
  useWorkbenchStore.setState(initialState, true);
  vi.unstubAllGlobals();
});

const fileTab = (index: number): WorkbenchTab =>
  tab({
    id: `file:${index}`,
    title: `file${index}.ts`,
    position: index,
    resource: { rootId: "root-a", relativePath: `src/deep/file${index}.ts` },
  });

function installTabs(count: number, activeIndex: number) {
  useWorkbenchStore.setState({
    tabs: Array.from({ length: count }, (_, index) => fileTab(index)),
    activeTabId: `file:${activeIndex}`,
    activateTab: vi.fn(async () => undefined),
  });
}

// jsdom has no layout: tabs are 120 px wide in a 360 px strip.
function layOut(strip: HTMLElement) {
  Object.defineProperty(strip, "clientWidth", {
    value: 360,
    configurable: true,
  });
  Object.defineProperty(strip, "scrollWidth", { value: 120 * 12 });
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
    function (this: HTMLElement) {
      if (this === strip) return DOMRect.fromRect({ x: 0, width: 360 });
      const index = [...strip.children].indexOf(this);
      return DOMRect.fromRect({
        x: index * 120 - strip.scrollLeft,
        width: 120,
      });
    },
  );
}

describe("TabStrip overflow", () => {
  it("names each tab's full path in its tooltip", () => {
    installTabs(2, 0);
    render(<TabStrip />);
    expect(screen.getByRole("tab", { name: "file1.ts" })).toHaveAttribute(
      "title",
      "src/deep/file1.ts",
    );
  });

  it("scrolls a newly active tab into view", () => {
    installTabs(12, 0);
    const { container, rerender } = render(<TabStrip />);
    const strip = container.querySelector<HTMLElement>(".tab-strip__scroll")!;
    layOut(strip);
    useWorkbenchStore.setState({ activeTabId: "file:11" });
    rerender(<TabStrip />);
    expect(strip.scrollLeft).toBe(120 * 12 - 360);
    useWorkbenchStore.setState({ activeTabId: "file:1" });
    rerender(<TabStrip />);
    expect(strip.scrollLeft).toBe(120);
  });

  it("keeps manual scrolling when a background tab resizes", () => {
    let notify: ResizeObserverCallback = () => undefined;
    vi.stubGlobal(
      "ResizeObserver",
      class {
        constructor(callback: ResizeObserverCallback) {
          notify = callback;
        }
        observe() {}
        unobserve() {}
        disconnect() {}
      },
    );
    installTabs(12, 0);
    const { container } = render(<TabStrip />);
    const strip = container.querySelector<HTMLElement>(".tab-strip__scroll")!;
    layOut(strip);
    fireEvent.wheel(strip, { deltaY: 600 });
    const resized = (target: Element) =>
      notify([{ target } as ResizeObserverEntry], {} as ResizeObserver);
    resized(strip.children[8]);
    expect(strip.scrollLeft).toBe(600);
    resized(strip.children[0]);
    expect(strip.scrollLeft).toBe(0);
  });

  it("scrolls the strip sideways with a vertical wheel", () => {
    installTabs(12, 0);
    const { container } = render(<TabStrip />);
    const strip = container.querySelector<HTMLElement>(".tab-strip__scroll")!;
    layOut(strip);
    fireEvent.wheel(strip, { deltaY: 100 });
    expect(strip.scrollLeft).toBe(100);
    fireEvent.wheel(strip, { deltaX: 40, deltaY: 10 });
    expect(strip.scrollLeft).toBe(100);
    // A trackpad pinch arrives as a wheel with Ctrl held.
    fireEvent.wheel(strip, { deltaY: 50, ctrlKey: true });
    expect(strip.scrollLeft).toBe(100);
  });

  it("marks the edges that hide tabs so the strip can fade them", () => {
    installTabs(12, 0);
    const { container } = render(<TabStrip />);
    const strip = container.querySelector<HTMLElement>(".tab-strip__scroll")!;
    layOut(strip);
    fireEvent.scroll(strip);
    expect(strip.dataset.overflow).toBe("end");
    strip.scrollLeft = 600;
    fireEvent.scroll(strip);
    expect(strip.dataset.overflow).toBe("start end");
    strip.scrollLeft = 120 * 12 - 360;
    fireEvent.scroll(strip);
    expect(strip.dataset.overflow).toBe("start");
  });

  it("clears the edge marks once a widened strip fits every tab", () => {
    let resized: ResizeObserverCallback | undefined;
    vi.stubGlobal(
      "ResizeObserver",
      class {
        constructor(callback: ResizeObserverCallback) {
          resized = callback;
        }
        observe() {}
        unobserve() {}
        disconnect() {}
      },
    );
    installTabs(12, 0);
    const { container } = render(<TabStrip />);
    const strip = container.querySelector<HTMLElement>(".tab-strip__scroll")!;
    layOut(strip);
    fireEvent.scroll(strip);
    expect(strip.dataset.overflow).toBe("end");
    Object.defineProperty(strip, "clientWidth", { value: 120 * 12 });
    resized!(
      [{ target: strip } as unknown as ResizeObserverEntry],
      {} as ResizeObserver,
    );
    expect(strip).not.toHaveAttribute("data-overflow");
  });

  it("activates the first matching tab on Enter, restores focus on Escape, keeps Tab inside dialog, and renders dirty/Diff indicators", async () => {
    const activateTab = vi.fn(async () => undefined);
    const tabs: WorkbenchTab[] = [
      tab({
        id: "file:dirty",
        title: "alpha.ts",
        dirty: true,
        position: 0,
        resource: { rootId: "root-a", relativePath: "src/alpha.ts" },
      }),
      tab({
        id: "diff:beta",
        kind: "diff",
        title: "beta.ts",
        position: 1,
        resource: { rootId: "root-a", relativePath: "src/beta.ts" },
      }),
    ];
    useWorkbenchStore.setState({
      tabs,
      activeTabId: "file:dirty",
      activateTab,
    });
    render(<TabStrip />);
    const trigger = screen.getByRole("button", { name: "All open tabs (2)" });
    fireEvent.click(trigger);

    const search = await screen.findByRole("combobox", { name: "Open tabs" });
    const popover = document.querySelector(".tab-overflow-picker")!;
    expect(popover.querySelector(".tab__dirty")).not.toBeNull();
    expect(popover.querySelector(".tab__kind-tag")).toHaveTextContent("Diff");

    // Tab stays inside the dialog popover rather than dismissing it.
    fireEvent.keyDown(search, { key: "Tab" });
    expect(
      screen.getByRole("combobox", { name: "Open tabs" }),
    ).toBeInTheDocument();

    // Escape closes the popover and restores focus to the trigger.
    fireEvent.keyDown(search, { key: "Escape" });
    expect(screen.queryByRole("combobox", { name: "Open tabs" })).toBeNull();
    expect(document.activeElement).toBe(trigger);

    // Re-open, filter to "beta", and press Enter without needing ArrowDown.
    fireEvent.click(trigger);
    const reopenedSearch = await screen.findByRole("combobox", {
      name: "Open tabs",
    });
    fireEvent.change(reopenedSearch, { target: { value: "beta" } });
    await vi.waitFor(() => {
      expect(screen.getAllByRole("option")).toHaveLength(1);
    });
    fireEvent.keyDown(reopenedSearch, { key: "Enter" });
    expect(activateTab).toHaveBeenCalledWith("diff:beta");
  });
});

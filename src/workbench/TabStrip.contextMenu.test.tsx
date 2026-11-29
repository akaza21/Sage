import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useWorkbenchStore } from "../app/store";
import { childResource } from "../domain/resourceIdentity";
import type { WorkbenchTab } from "../domain/workbench";
import { TabStrip } from "./TabStrip";

const initialState = useWorkbenchStore.getState();

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  useWorkbenchStore.setState(initialState, true);
});

function fileTab(
  relativePath: string,
  position: number,
  options: { dirty?: boolean; pinned?: boolean } = {},
): WorkbenchTab {
  const title = relativePath.split("/").at(-1) ?? relativePath;
  return {
    id: `file:root-a:${relativePath}`,
    kind: "file",
    title,
    resource: childResource("root-a", relativePath),
    position,
    pinned: options.pinned ?? false,
    dirty: options.dirty ?? false,
  };
}

function seedTabs(tabs: WorkbenchTab[], activeTabId = tabs[0]?.id ?? null) {
  useWorkbenchStore.setState({
    phase: "ready",
    projectTransitioning: false,
    project: {
      id: "project-a",
      name: "Workspace",
      roots: [
        {
          id: "root-a",
          name: "Workspace",
          ordinal: 0,
          availability: "available",
          message: null,
        },
      ],
    },
    tabs,
    activeTabId,
  });
}

describe("TabStrip context menu and dirty indicator", () => {
  it("renders the dirty indicator inside the close slot and supports Close, Close Others, and Copy Relative Path", async () => {
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });

    seedTabs([
      fileTab("src/alpha.ts", 0),
      fileTab("src/beta.ts", 1, { dirty: true }),
      fileTab("src/gamma.ts", 2),
    ]);

    render(
      <TabStrip kinds={["file", "diff", "settings"]} showNewChat={false} />,
    );

    const closeBeta = screen.getByRole("button", { name: "Close beta.ts" });
    expect(within(closeBeta).getByTitle("Unsaved changes")).toBeInTheDocument();

    fireEvent.contextMenu(screen.getByRole("tab", { name: "beta.ts" }));
    const menu = await screen.findByRole("menu", {
      name: "Tab actions for beta.ts",
    });

    fireEvent.click(
      within(menu).getByRole("menuitem", { name: "Copy Relative Path" }),
    );
    expect(writeText).toHaveBeenCalledWith("src/beta.ts");

    fireEvent.contextMenu(screen.getByRole("tab", { name: "beta.ts" }));
    const secondMenu = await screen.findByRole("menu", {
      name: "Tab actions for beta.ts",
    });
    fireEvent.click(
      within(secondMenu).getByRole("menuitem", { name: "Close Others" }),
    );
    expect(useWorkbenchStore.getState().tabs.map((tab) => tab.title)).toEqual([
      "beta.ts",
    ]);

    fireEvent.contextMenu(screen.getByRole("tab", { name: "beta.ts" }));
    const thirdMenu = await screen.findByRole("menu", {
      name: "Tab actions for beta.ts",
    });
    fireEvent.click(within(thirdMenu).getByRole("menuitem", { name: "Close" }));
    expect(useWorkbenchStore.getState().pendingCloseTabId).toBe(
      "file:root-a:src/beta.ts",
    );
  });

  it("closes only saved unpinned tabs", async () => {
    seedTabs([
      fileTab("src/pinned.ts", 0, { pinned: true }),
      fileTab("src/keep.ts", 1),
      fileTab("src/dirty.ts", 2, { dirty: true }),
      fileTab("src/right-clean.ts", 3),
    ]);

    render(
      <TabStrip kinds={["file", "diff", "settings"]} showNewChat={false} />,
    );

    fireEvent.contextMenu(screen.getByRole("tab", { name: "keep.ts" }));
    const menu = await screen.findByRole("menu", {
      name: "Tab actions for keep.ts",
    });
    fireEvent.click(
      within(menu).getByRole("menuitem", { name: "Close Saved" }),
    );

    expect(useWorkbenchStore.getState().tabs.map((tab) => tab.title)).toEqual([
      "pinned.ts",
      "dirty.ts",
    ]);
  });

  it("closes tabs to the right of the selected tab", async () => {
    seedTabs([
      fileTab("src/first.ts", 0),
      fileTab("src/second.ts", 1),
      fileTab("src/third.ts", 2),
    ]);

    render(
      <TabStrip kinds={["file", "diff", "settings"]} showNewChat={false} />,
    );

    fireEvent.contextMenu(screen.getByRole("tab", { name: "first.ts" }));
    const menu = await screen.findByRole("menu", {
      name: "Tab actions for first.ts",
    });
    fireEvent.click(
      within(menu).getByRole("menuitem", { name: "Close to the Right" }),
    );
    expect(useWorkbenchStore.getState().tabs.map((tab) => tab.title)).toEqual([
      "first.ts",
    ]);
  });
});

import { describe, expect, it } from "vitest";

import type { WorkbenchTab } from "../domain/chat";
import { closeTab, orderedTabs } from "./tabState";
import { chatTab, tab as makeTab } from "../test/__tests__/factories";

const tabs: WorkbenchTab[] = [
  chatTab("chat", { position: 1 }),
  makeTab({
    id: "diff",
    kind: "diff",
    title: "store.ts",
    pinned: true,
    resource: { rootId: "root-a", relativePath: "src/app/store.ts" },
  }),
  makeTab({ id: "file", title: "main.rs", position: 2 }),
];

describe("tab state", () => {
  it("orders tabs by their durable position", () => {
    expect(orderedTabs(tabs).map((tab) => tab.id)).toEqual([
      "diff",
      "chat",
      "file",
    ]);
  });

  it("activates the next tab when the current tab closes", () => {
    const closed = closeTab(tabs, "chat", "chat");
    expect(closed.activeTabId).toBe("file");
    expect(closed.tabs.map((tab) => [tab.id, tab.position])).toEqual([
      ["diff", 0],
      ["file", 1],
    ]);
  });

  it("keeps the active tab when another tab closes", () => {
    expect(closeTab(tabs, "chat", "file").activeTabId).toBe("chat");
  });

  it("does not silently close a dirty file", () => {
    const dirtyTabs = tabs.map((tab) =>
      tab.id === "file" ? { ...tab, dirty: true } : tab,
    );
    expect(closeTab(dirtyTabs, "file", "file")).toEqual({
      tabs: dirtyTabs,
      activeTabId: "file",
    });
  });
});

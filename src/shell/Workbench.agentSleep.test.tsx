import { useEffect } from "react";
import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { useWorkbenchStore } from "../app/store";
import { useAgentSettingsState } from "../shared/state/agentSettingsState";
import { settleLazyModules } from "../test/settleLazyModules";
import { Workbench } from "./Workbench";
import { writeWorkbenchLayout } from "./workbenchLayoutStorage";

const body = vi.hoisted(() => ({ renders: 0, liveTimers: 0 }));

vi.mock("./agent/AgentWorkbenchBodyView", () => ({
  default: function AgentWorkbenchBodyProbe() {
    body.renders += 1;
    useEffect(() => {
      body.liveTimers += 1;
      const timer = window.setInterval(() => undefined, 60_000);
      return () => {
        body.liveTimers -= 1;
        window.clearInterval(timer);
      };
    }, []);
    return <section aria-label="Agent body probe" />;
  },
}));
vi.mock("./ActiveEditorCanvas", () => ({ default: () => null }));
vi.mock("./tabs/DirtyTabDialog", () => ({ default: () => null }));
vi.mock("./chrome/RightSidebar", () => ({ RightSidebar: () => null }));
vi.mock("./chrome/StatusBar", () => ({
  StatusBar: () => null,
  WorkbenchNotices: () => null,
}));
vi.mock("./tabs/TabStrip", () => ({ default: () => null }));
vi.mock("./useCompactWorkbenchLayout", () => ({
  useCompactWorkbenchLayout: () => false,
}));

const initialState = useWorkbenchStore.getState();

beforeEach(() => {
  body.renders = 0;
  body.liveTimers = 0;
});

afterEach(() => {
  useAgentSettingsState.getState().close();
  useWorkbenchStore.setState(initialState, true);
});

async function selectMode(name: "Agent" | "Editor") {
  fireEvent.click(screen.getByRole("radio", { name }));
  await settleLazyModules();
}

it("keeps one Agent body asleep in Editor without re-rendering it", async () => {
  writeWorkbenchLayout({ windowMode: "agent" });
  render(<Workbench />);
  await settleLazyModules();
  const node = screen.getByLabelText("Agent body probe");
  expect(body.liveTimers).toBe(1);
  const rendersBeforeToggle = body.renders;

  await selectMode("Editor");
  expect(node.isConnected).toBe(true);
  expect(node).not.toBeVisible();
  expect(body.liveTimers).toBe(0);

  await selectMode("Agent");
  expect(screen.getAllByLabelText("Agent body probe")).toEqual([node]);
  expect(node).toBeVisible();
  expect(body.liveTimers).toBe(1);
  expect(body.renders).toBe(rendersBeforeToggle);
});

it("keeps the same Agent body asleep behind Settings and across Editor", async () => {
  writeWorkbenchLayout({ windowMode: "agent" });
  render(<Workbench />);
  await settleLazyModules();
  const node = screen.getByLabelText("Agent body probe");
  const rendersBeforeSettings = body.renders;

  fireEvent.keyDown(window, { key: ",", ctrlKey: true });
  await settleLazyModules();
  expect(screen.getByRole("dialog", { name: "Settings" })).toBeVisible();
  expect(node.isConnected).toBe(true);
  expect(node).not.toBeVisible();
  expect(body.liveTimers).toBe(0);

  await selectMode("Editor");
  expect(node.isConnected).toBe(true);
  expect(node).not.toBeVisible();
  expect(body.liveTimers).toBe(0);
  await selectMode("Agent");
  expect(screen.getByRole("dialog", { name: "Settings" })).toBeVisible();
  expect(node).not.toBeVisible();
  expect(body.liveTimers).toBe(0);

  fireEvent.click(screen.getByRole("button", { name: "Close settings" }));
  await settleLazyModules();
  expect(screen.getAllByLabelText("Agent body probe")).toEqual([node]);
  expect(node).toBeVisible();
  expect(body.liveTimers).toBe(1);
  expect(body.renders).toBe(rendersBeforeSettings);
});

import type { ComponentProps } from "react";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { resetBrowserDesktopForTests } from "../../tests/ui/simulator/browserDesktop";
import { clearAcpProjectionRegistry } from "../app/acpProjectionRegistry";
import { useWorkbenchStore } from "../app/store";
import { useAgentSettingsState } from "../features/settings/agentSettingsState";
import { settleLazyModules } from "../test/settleLazyModules";
import { stubMatchMedia } from "../test/viewport";
import type * as BodyModule from "./AgentWorkbenchBodyView";
import { Workbench } from "./Workbench";
import { writeWorkbenchLayout } from "./workbenchLayoutStorage";

// Performance guard: count renders of the real Agent body, so a re-render
// (or remount) of it while the window toggles is caught.
const commits = vi.hoisted(() => ({ count: 0 }));
vi.mock("./AgentWorkbenchBodyView", async (original) => {
  const module = await original<typeof BodyModule>();
  const Body = module.default;
  return {
    default: (props: ComponentProps<typeof Body>) => {
      commits.count += 1;
      return <Body {...props} />;
    },
  };
});

const initialState = useWorkbenchStore.getState();

beforeEach(async () => {
  localStorage.clear();
  resetBrowserDesktopForTests();
  stubMatchMedia();
  vi.stubGlobal("innerWidth", 1600);
  writeWorkbenchLayout({ windowMode: "agent" });
  await useWorkbenchStore.getState().initialize();
});

afterEach(() => {
  cleanup();
  useAgentSettingsState.getState().close();
  clearAcpProjectionRegistry();
  vi.unstubAllGlobals();
  useWorkbenchStore.setState(initialState, true);
  resetBrowserDesktopForTests();
  localStorage.clear();
});

async function selectMode(name: "Agent" | "Editor") {
  fireEvent.click(screen.getByRole("radio", { name }));
  await settleLazyModules();
}

async function renderAgentBody() {
  const { container } = render(<Workbench />);
  await settleLazyModules();
  const node = container.querySelector(".workbench__body");
  if (!(node instanceof HTMLElement)) throw new Error("No Agent body");
  expect(node).toBeVisible();
  commits.count = 0;
  return { container, node };
}

it("keeps one Agent body asleep in Editor without re-rendering it", async () => {
  const { node } = await renderAgentBody();

  await selectMode("Editor");
  expect(node.isConnected).toBe(true);
  expect(node).not.toBeVisible();

  await selectMode("Agent");
  // The node from before the toggle is the one shown again: no remount.
  expect(node.isConnected).toBe(true);
  expect(node).toBeVisible();
  expect(commits.count).toBe(0);
});

it("keeps the same Agent body asleep behind Settings and across Editor", async () => {
  const { node } = await renderAgentBody();

  fireEvent.keyDown(window, { key: ",", ctrlKey: true });
  await settleLazyModules();
  expect(screen.getByRole("dialog", { name: "Agent settings" })).toBeVisible();
  expect(node.isConnected).toBe(true);
  expect(node).not.toBeVisible();

  await selectMode("Editor");
  expect(node.isConnected).toBe(true);
  expect(node).not.toBeVisible();
  await selectMode("Agent");
  expect(screen.getByRole("dialog", { name: "Agent settings" })).toBeVisible();
  expect(node).not.toBeVisible();

  fireEvent.click(screen.getByRole("button", { name: "Close settings" }));
  await settleLazyModules();
  // The node from before the toggle is the one shown again: no remount.
  expect(node.isConnected).toBe(true);
  expect(node).toBeVisible();
  expect(commits.count).toBe(0);
});

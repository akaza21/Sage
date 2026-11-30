import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";
import { preloadAgentHeaderMenu } from "./agentTaskHeaderLazy";

// The header menu body loads when the window first idles.
beforeAll(() => preloadAgentHeaderMenu());
import { useWorkbenchStore } from "../app/store";
import { clearAcpProjectionRegistry } from "../app/acpProjectionRegistry";
import type { WorkbenchTab } from "../domain/workbench";
import { NewChatDraftSurface } from "../features/chat/NewChatDraftSurface";
import { AgentTaskHeader } from "./AgentTaskHeader";
import { AgentTaskResourcesPart } from "./agentTaskHeaderLazy";

const initialState = useWorkbenchStore.getState();
const tab: WorkbenchTab = {
  id: "chat:lazy",
  kind: "chat",
  title: "Lazy header",
  position: 0,
  pinned: false,
  dirty: false,
};

beforeEach(() => {
  useWorkbenchStore.setState({
    ...initialState,
    project: { id: "project-lazy", name: "Sage", roots: [] },
    tabs: [tab],
    activeTabId: tab.id,
  });
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  clearAcpProjectionRegistry();
  useWorkbenchStore.setState(initialState, true);
});

function mountHeader() {
  return render(<AgentTaskHeader tab={tab} chatCount={1} snapshot={null} />);
}

it("keeps the header painted during a cold open without a loading flash", async () => {
  const preload = vi.spyOn(AgentTaskResourcesPart, "preload");
  mountHeader();
  expect(preload).not.toHaveBeenCalled();
  expect(screen.queryByRole("dialog", { name: "Overview" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Overview" }));
  expect(screen.getByText("Lazy header")).toBeVisible();
  expect(screen.queryByText(/Loading/)).toBeNull();
  expect(await screen.findByRole("dialog", { name: "Overview" })).toBeVisible();
});

it("keeps lazy resources available beside the collapsed-navigation New Chat control", async () => {
  const before = useWorkbenchStore.getState().tabs;
  render(
    <AgentTaskHeader tab={tab} chatCount={1} snapshot={null} showNewChat />,
  );
  fireEvent.click(await screen.findByRole("button", { name: "New chat" }));
  expect(useWorkbenchStore.getState().tabs).toEqual(before);
  const draftView = render(<NewChatDraftSurface />);
  expect(
    await screen.findByRole("heading", { name: "What should we work on?" }),
  ).toBeVisible();
  draftView.unmount();
  expect(screen.queryByRole("button", { name: /Chat actions for/ })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Overview" }));
  expect(await screen.findByRole("dialog", { name: "Overview" })).toBeVisible();
  fireEvent.keyDown(screen.getByRole("dialog", { name: "Overview" }), {
    key: "Escape",
  });
  expect(screen.queryByRole("dialog", { name: "Overview" })).toBeNull();
});

it("prewarms after first paint without mounting the panel, then opens synchronously", async () => {
  vi.useFakeTimers();
  const preload = vi.spyOn(AgentTaskResourcesPart, "preload");
  mountHeader();
  act(() => vi.advanceTimersByTime(999));
  expect(preload).not.toHaveBeenCalled();
  await act(async () => {
    vi.advanceTimersByTime(1);
    await preload.mock.results[0]!.value;
  });
  expect(preload).toHaveBeenCalledOnce();
  expect(screen.queryByRole("dialog", { name: "Overview" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Overview" }));
  expect(screen.getByRole("dialog", { name: "Overview" })).toBeVisible();
});

it("cancels idle prewarming when the header unmounts", () => {
  vi.useFakeTimers();
  const preload = vi.spyOn(AgentTaskResourcesPart, "preload");
  const mounted = mountHeader();
  mounted.unmount();
  act(() => vi.advanceTimersByTime(1000));
  expect(preload).not.toHaveBeenCalled();
});

it("prewarms Overview on pointer intent and opens synchronously", async () => {
  const preload = vi.spyOn(AgentTaskResourcesPart, "preload");
  mountHeader();
  const trigger = screen.getByRole("button", { name: "Overview" });
  await act(async () => {
    fireEvent.pointerEnter(trigger);
    await preload.mock.results[0]!.value;
  });
  expect(preload).toHaveBeenCalledOnce();
  fireEvent.click(trigger);
  expect(screen.getByRole("dialog", { name: "Overview" })).toBeVisible();
});

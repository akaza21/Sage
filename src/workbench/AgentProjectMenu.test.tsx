import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { useWorkbenchStore } from "../app/store";
import { resetWorkbenchPortsForTests } from "../ports/workbenchRuntime";
import { AgentProjectMenu } from "./AgentProjectMenu";

const invoke = vi.hoisted(() =>
  vi.fn(async (_command: string, _args?: unknown) => {
    throw new Error("refused");
  }),
);
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

// Native runtime, so the cleanup goes to the mocked Tauri command.
Object.assign(window, { __TAURI_INTERNALS__: {} });
resetWorkbenchPortsForTests();
const initialState = useWorkbenchStore.getState();

afterEach(() => {
  cleanup();
  invoke.mockClear();
  useWorkbenchStore.setState(initialState, true);
});

it("removes a project natively only after the permanent removal is confirmed", async () => {
  useWorkbenchStore.setState({ nativeTransitionEpoch: 7 });
  render(
    <AgentProjectMenu
      projectId="project-old"
      name="Old"
      onCreateChat={() => {}}
      onOpenProject={() => {}}
    />,
  );
  fireEvent.click(
    screen.getByRole("button", { name: "Project actions for Old" }),
  );
  const remove = screen.getByRole("menuitem", { name: "Remove project…" });
  expect(remove).toBeEnabled();

  fireEvent.click(remove);
  expect(screen.getByRole("menu")).toHaveAccessibleDescription(
    /^Delete Old and its chats?/,
  );
  expect(screen.getByRole("menuitem", { name: "Cancel" })).toHaveFocus();
  fireEvent.click(screen.getByRole("menuitem", { name: "Cancel" }));
  expect(invoke).not.toHaveBeenCalled();

  fireEvent.click(
    screen.getByRole("button", { name: "Project actions for Old" }),
  );
  fireEvent.click(screen.getByRole("menuitem", { name: "Remove project…" }));
  fireEvent.click(screen.getByRole("menuitem", { name: "Remove project" }));
  await waitFor(() =>
    expect(invoke).toHaveBeenCalledWith("remove_project", {
      projectId: "project-old",
      expectedTransitionEpoch: 7,
    }),
  );
  await waitFor(() =>
    expect(useWorkbenchStore.getState()).toMatchObject({
      projectTransitioning: false,
      error: "refused",
    }),
  );
});

it("anchors to the start of the project actions trigger so it clears the 48px icon rail", () => {
  render(
    <AgentProjectMenu
      projectId="project-old"
      name="Old"
      onCreateChat={() => {}}
      onOpenProject={() => {}}
    />,
  );
  const trigger = screen.getByRole("button", {
    name: "Project actions for Old",
  });
  vi.spyOn(trigger, "getBoundingClientRect").mockReturnValue(
    DOMRect.fromRect({ x: 196, y: 120, width: 24, height: 24 }),
  );
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
    function (this: HTMLElement) {
      if (this === trigger) {
        return DOMRect.fromRect({ x: 196, y: 120, width: 24, height: 24 });
      }
      if (this.classList.contains("menu-popover")) {
        return DOMRect.fromRect({ x: 0, y: 0, width: 240, height: 120 });
      }
      return DOMRect.fromRect({ x: 0, y: 0, width: 0, height: 0 });
    },
  );

  fireEvent.click(trigger);
  const menu = screen.getByRole("menu", { name: "Project actions for Old" });
  expect(menu.style.left).toBe("196px");
  vi.restoreAllMocks();
});

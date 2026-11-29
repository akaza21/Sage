import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeAll, expect, it } from "vitest";
import { AgentHeaderMore } from "./ProjectChatActionMenu";
import { preloadAgentHeaderMenu } from "./agentTaskHeaderLazy";
import { MenuPopover } from "../ui/MenuPopover";
import { useRef, useState } from "react";

beforeAll(() => preloadAgentHeaderMenu());
afterEach(cleanup);
function NestedActions() {
  const trigger = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  return (
    <>
      <button
        ref={trigger}
        type="button"
        role="menuitem"
        onClick={() => setOpen(true)}
      >
        Project actions
      </button>
      <MenuPopover
        id="nested"
        ariaLabel="Nested actions"
        open={open}
        keepMounted
        triggerRef={trigger}
        portalTarget="closest-popover"
        onDismiss={() => setOpen(false)}
      >
        <button type="button" role="menuitem">
          Hidden action
        </button>
      </MenuPopover>
    </>
  );
}
it("skips retained nested-menu items while navigating the outer menu", () => {
  render(
    <AgentHeaderMore
      scope="chat-a"
      title="Task"
      projectName="Sage"
      disabled={false}
    >
      <NestedActions />
      <button type="button" role="menuitem">
        Second action
      </button>
    </AgentHeaderMore>,
  );
  fireEvent.click(
    screen.getByRole("button", { name: "Chat actions for Task task" }),
  );
  const project = screen.getByRole("menuitem", { name: "Project actions" });
  fireEvent.click(project);
  fireEvent.keyDown(screen.getByRole("menu", { name: "Nested actions" }), {
    key: "Escape",
  });
  fireEvent.keyDown(project, { key: "ArrowDown" });
  expect(screen.getByRole("menuitem", { name: "Second action" })).toHaveFocus();
});
it("opens the last item with ArrowUp", () => {
  render(
    <AgentHeaderMore
      scope="chat-a"
      title="Task"
      projectName="Sage"
      disabled={false}
    >
      <button type="button" role="menuitem">
        Project actions
      </button>
      <button type="button" role="menuitem">
        Last action
      </button>
    </AgentHeaderMore>,
  );
  fireEvent.keyDown(
    screen.getByRole("button", { name: "Chat actions for Task task" }),
    { key: "ArrowUp" },
  );
  expect(screen.getByRole("menuitem", { name: "Last action" })).toHaveFocus();
});
it("shows the real project without duplicate Changes, and restores Escape focus", () => {
  render(
    <AgentHeaderMore
      scope="chat-a"
      title="Task"
      projectName="Sage"
      disabled={false}
    >
      <button type="button" role="menuitem">
        Project actions
      </button>
    </AgentHeaderMore>,
  );
  const trigger = screen.getByRole("button", {
    name: "Chat actions for Task task",
  });
  fireEvent.click(trigger);
  expect(screen.getByText("Sage")).toBeVisible();
  expect(
    screen.getByRole("menuitem", { name: "Project actions" }),
  ).toBeVisible();
  expect(screen.queryByRole("menuitem", { name: "Changes" })).toBeNull();
  fireEvent.keyDown(screen.getByRole("menu", { name: "Chat tools" }), {
    key: "Escape",
  });
  expect(trigger).toHaveAttribute("aria-expanded", "false");
  expect(trigger).toHaveFocus();
});

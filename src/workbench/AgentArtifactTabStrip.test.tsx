import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import {
  lazy,
  Suspense,
  useState,
  type ComponentType,
  type ReactNode,
} from "react";
import { AgentArtifactTabStrip } from "./AgentArtifactTabStrip";
import type { AgentArtifactTarget } from "../app/agentArtifactFollowStore";
import type { AgentArtifactOwner } from "../domain/agentArtifact";
import type { SubagentPaneTab } from "../app/subagentPaneStore";

afterEach(cleanup);

function Tabs({ changesTab }: { changesTab?: ReactNode }) {
  const [selected, select] = useState<AgentArtifactTarget>({
    kind: "tab",
    tabId: "b",
  });
  return (
    <AgentArtifactTabStrip
      changesTab={changesTab}
      artifacts={["a", "b", "c"].map((id, position) => ({
        id,
        position,
        title: id,
        kind: "browser",
        pinned: false,
        dirty: false,
      }))}
      selectedTarget={selected}
      focusedOwner={null}
      focusedPage={null}
      previewSelected={false}
      previewOpen={false}
      subagentTabs={[]}
      selectedSubagentKey={null}
      subagentSelected={false}
      onSelectSubagentTab={() => {}}
      onCloseSubagentTab={() => {}}
      record={null}
      availableTargets={[]}
      activateTab={(tabId) => select({ kind: "tab", tabId })}
      closeTab={() => {}}
    />
  );
}
it("roves and selects resource tabs with arrows, Home and End", () => {
  render(<Tabs />);
  const tabs = screen.getAllByRole("tab");
  expect(tabs.map((tab) => tab.tabIndex)).toEqual([-1, 0, -1]);
  tabs[1].focus();
  fireEvent.keyDown(tabs[1], { key: "ArrowRight" });
  expect(tabs[2]).toHaveFocus();
  expect(tabs[2]).toHaveAttribute("aria-selected", "true");
  fireEvent.keyDown(tabs[2], { key: "ArrowRight" });
  expect(tabs[0]).toHaveFocus();
  fireEvent.keyDown(tabs[0], { key: "End" });
  expect(tabs[2]).toHaveFocus();
  fireEvent.keyDown(tabs[2], { key: "Home" });
  expect(tabs[0]).toHaveFocus();
  fireEvent.keyDown(tabs[0], { key: "ArrowLeft" });
  expect(tabs[2]).toHaveFocus();
});

it("keeps one tab stop when Changes finishes loading independently", async () => {
  let resolve!: (module: { default: ComponentType }) => void;
  const Changes = lazy(
    () =>
      new Promise<{ default: ComponentType }>((ready) => {
        resolve = ready;
      }),
  );
  render(
    <Tabs
      changesTab={
        <Suspense fallback={null}>
          <Changes />
        </Suspense>
      }
    />,
  );
  await act(async () =>
    resolve({
      default: () => (
        <button role="tab" aria-selected={false}>
          Changes
        </button>
      ),
    }),
  );
  expect(
    screen
      .getAllByRole("tab")
      .map((tab) => [tab.getAttribute("aria-selected"), tab.tabIndex]),
  ).toEqual([
    ["false", -1],
    ["false", -1],
    ["true", 0],
    ["false", -1],
  ]);
});

it("renders multiple named subagent tabs beside resources and closes only the clicked tab", () => {
  const owner = {
    projectId: "project-a",
    chatId: "chat-1",
    sessionId: "session-1",
  } as unknown as AgentArtifactOwner;
  const tabs: SubagentPaneTab[] = [
    {
      owner,
      itemId: "spawn-1",
      agentKey: "a",
      key: "spawn-1\u0000a",
      label: "Code Summarizer",
    },
    {
      owner,
      itemId: "spawn-2",
      agentKey: "b",
      key: "spawn-2\u0000b",
      label: "Test Runner",
    },
  ];
  function SubagentTabsHarness() {
    const [open, setOpen] = useState(tabs);
    const [active, setActive] = useState("spawn-1\u0000a");
    return (
      <AgentArtifactTabStrip
        artifacts={[]}
        selectedTarget={null}
        focusedOwner={owner}
        focusedPage={null}
        previewSelected={false}
        previewOpen={false}
        subagentTabs={open}
        selectedSubagentKey={active}
        subagentSelected={open.some((tab) => tab.key === active)}
        onSelectSubagentTab={(target) =>
          setActive(`${target.itemId}\u0000${target.agentKey}`)
        }
        onCloseSubagentTab={(target) =>
          setOpen((previous) =>
            previous.filter(
              (entry) =>
                !(
                  entry.itemId === target.itemId &&
                  entry.agentKey === target.agentKey
                ),
            ),
          )
        }
        record={null}
        availableTargets={[]}
        activateTab={() => {}}
        closeTab={() => {}}
      />
    );
  }
  render(<SubagentTabsHarness />);
  expect(screen.queryByRole("tab", { name: "Subagents" })).toBeNull();
  expect(screen.getByRole("tab", { name: "Code Summarizer" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  const second = screen.getByRole("tab", { name: "Test Runner" });
  expect(second).toHaveAttribute("aria-selected", "false");
  fireEvent.click(second);
  expect(second).toHaveAttribute("aria-selected", "true");
  fireEvent.click(
    screen.getByRole("button", { name: "Close Code Summarizer" }),
  );
  expect(screen.queryByRole("tab", { name: "Code Summarizer" })).toBeNull();
  expect(screen.getByRole("tab", { name: "Test Runner" })).toBeVisible();
});

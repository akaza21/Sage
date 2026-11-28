import {
  act,
  cleanup,
  render,
  renderHook,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, expect, it } from "vitest";

import type { AcpChatPage } from "../domain/acpProjection";
import type { AgentArtifactOwner } from "../domain/agentArtifact";
import { fakeNativeEachTest } from "../test/fakeNative";
import { SubagentResourceRows } from "./SubagentResourceRows";
import { useChildEpoch } from "./subagentLiveness";

const native = fakeNativeEachTest();
const CHILD_EVENT = "acp-child-projection-changed-v1";
const notice = (chatId: string, childProjectionEpoch: number) =>
  native.emit(CHILD_EVENT, {
    projectId: "project",
    chatId,
    childProjectionEpoch,
  });

afterEach(() => cleanup());

it("ignores a late child notice from a torn-down chat listener", async () => {
  const page = (chatId: string) =>
    ({ projectId: "project", chatId, turns: [] }) as unknown as AcpChatPage;
  // Chat a's listener registers only after the switch to b.
  const registerA = native.holdListen(1);
  const view = renderHook(({ chat }) => useChildEpoch(page(chat)), {
    initialProps: { chat: "a" },
  });
  view.rerender({ chat: "b" });
  await waitFor(() => expect(native.listeners(CHILD_EVENT)).toBe(1));
  act(() => notice("b", 4));
  expect(view.result.current).toBe(4);
  // Rust delivers a notice to chat a's listener the moment it registers,
  // before the torn-down hook can drop it.
  await act(async () => registerA(() => notice("a", 9)));
  expect(view.result.current).toBe(4);
  expect(native.listeners(CHILD_EVENT)).toBe(1);
});

const agents = [
  {
    id: "spawn:child",
    label: "Reviewer",
    status: "working" as const,
    target: {
      owner: {
        projectId: "project-a",
        chatId: "chat:a",
        sessionId: "session-1",
      } as AgentArtifactOwner,
      itemId: "spawn",
      agentKey: "child",
    },
  },
];

it("focuses the first dialog control in document order when lazy rows arrive", () => {
  const { rerender } = render(
    <div role="dialog" tabIndex={-1}>
      <button>Sources</button>
    </div>,
  );
  screen.getByRole("dialog").focus();
  rerender(
    <div role="dialog" tabIndex={-1}>
      <button>Sources</button>
      <SubagentResourceRows agents={agents} onSelect={() => {}} />
    </div>,
  );
  expect(screen.getByRole("button", { name: "Sources" })).toHaveFocus();
});

it("does not move focus from Sources when lazy rows arrive", () => {
  const { rerender } = render(
    <div role="dialog" tabIndex={-1}>
      <button>Sources</button>
    </div>,
  );
  screen.getByRole("button", { name: "Sources" }).focus();
  rerender(
    <div role="dialog" tabIndex={-1}>
      <button>Sources</button>
      <SubagentResourceRows agents={agents} onSelect={() => {}} />
    </div>,
  );
  expect(screen.getByRole("button", { name: "Sources" })).toHaveFocus();
});

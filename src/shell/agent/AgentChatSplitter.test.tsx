import { act, fireEvent, render, screen } from "@testing-library/react";
import { createRef } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { AgentChatSplitter } from "./AgentChatSplitter";
import { useAgentChatSplitStore } from "./agentChatSplitStore";
import {
  SIDE_CHAT_SPLIT,
  useSideChatState,
} from "../../shared/state/sideChatState";

afterEach(() => {
  useSideChatState.setState({ split: SIDE_CHAT_SPLIT });
  useAgentChatSplitStore.setState({ persistentPair: null });
});

function renderSplitter(persistentProjectId?: string) {
  const panesRef = createRef<HTMLDivElement>();
  render(
    <div ref={panesRef}>
      <AgentChatSplitter
        panesRef={panesRef}
        persistentProjectId={persistentProjectId}
      />
    </div>,
  );
  return {
    panesRef,
    splitter: screen.getByRole("separator", { name: "Resize chat panes" }),
  };
}

const split = () => useSideChatState.getState().split;

describe("AgentChatSplitter", () => {
  it("steps by 5, or 10 with Shift, and clamps to 30-70", () => {
    useSideChatState.setState({ split: 50 });
    const { splitter } = renderSplitter();
    expect(splitter).toHaveAttribute("aria-valuenow", "50");
    expect(splitter).toHaveAttribute("aria-valuemin", "30");
    expect(splitter).toHaveAttribute("aria-valuemax", "70");

    fireEvent.keyDown(splitter, { key: "ArrowLeft" });
    expect(split()).toBe(45);
    fireEvent.keyDown(splitter, { key: "ArrowRight", shiftKey: true });
    expect(split()).toBe(55);
    fireEvent.keyDown(splitter, { key: "ArrowRight", shiftKey: true });
    fireEvent.keyDown(splitter, { key: "ArrowRight", shiftKey: true });
    expect(split()).toBe(70);
    expect(splitter).toHaveAttribute("aria-valuenow", "70");
    fireEvent.keyDown(splitter, { key: "Home" });
    expect(split()).toBe(30);
    fireEvent.keyDown(splitter, { key: "ArrowLeft" });
    expect(split()).toBe(30);
    fireEvent.keyDown(splitter, { key: "End" });
    expect(split()).toBe(70);
  });

  it("previews pointer drag per animation frame via CSS variable with 0 store commits and commits once on pointer-up", () => {
    useSideChatState.setState({ split: 50 });
    const { panesRef, splitter } = renderSplitter();
    const rectSpy = vi
      .spyOn(panesRef.current!, "getBoundingClientRect")
      .mockReturnValue({
        left: 100,
        width: 1000,
      } as DOMRect);
    const pendingFrames: FrameRequestCallback[] = [];
    const rafSpy = vi
      .spyOn(window, "requestAnimationFrame")
      .mockImplementation((cb) => {
        pendingFrames.push(cb);
        return pendingFrames.length;
      });
    const cancelSpy = vi
      .spyOn(window, "cancelAnimationFrame")
      .mockImplementation(() => undefined);
    const commits = vi.fn();
    const unsub = useSideChatState.subscribe(commits);
    try {
      expect(splitter).not.toHaveClass("agent-chat-splitter--active");
      fireEvent.pointerDown(splitter, { clientX: 700, pointerId: 1 });
      expect(splitter).toHaveClass("agent-chat-splitter--active");
      fireEvent.pointerMove(splitter, { clientX: 650, pointerId: 1 });
      fireEvent.pointerMove(splitter, { clientX: 1050, pointerId: 1 });
      expect(rectSpy).toHaveBeenCalledTimes(1);
      expect(pendingFrames).toHaveLength(1);
      expect(commits).not.toHaveBeenCalled();
      expect(split()).toBe(50);
      act(() => pendingFrames.shift()?.(16));
      expect(
        panesRef.current!.style.getPropertyValue("--agent-chat-split"),
      ).toBe("70%");
      expect(panesRef.current!.style.gridTemplateColumns).toBe(
        "minmax(0,70fr) 8px minmax(0,30fr)",
      );
      expect(splitter).toHaveAttribute("aria-valuenow", "70");

      fireEvent.pointerUp(splitter, { clientX: 1050, pointerId: 1 });
      expect(splitter).not.toHaveClass("agent-chat-splitter--active");
      expect(commits).toHaveBeenCalledTimes(1);
      expect(split()).toBe(70);
      expect(
        panesRef.current!.style.getPropertyValue("--agent-chat-split"),
      ).toBe("");
    } finally {
      rafSpy.mockRestore();
      cancelSpy.mockRestore();
      unsub();
    }
  });

  it("commits persistent split once on pointer release", () => {
    useAgentChatSplitStore.setState({
      persistentPair: {
        projectId: "proj-1",
        primaryChatId: "c1",
        secondaryChatId: "c2",
        splitPercent: 50,
      },
    });
    const { panesRef, splitter } = renderSplitter("proj-1");
    vi.spyOn(panesRef.current!, "getBoundingClientRect").mockReturnValue({
      left: 0,
      width: 1000,
    } as DOMRect);
    const commits = vi.fn();
    const unsub = useAgentChatSplitStore.subscribe(commits);
    try {
      fireEvent.pointerDown(splitter, { clientX: 400, pointerId: 2 });
      fireEvent.pointerMove(splitter, { clientX: 620, pointerId: 2 });
      expect(commits).not.toHaveBeenCalled();
      expect(
        useAgentChatSplitStore.getState().persistentPair?.splitPercent,
      ).toBe(50);

      fireEvent.pointerUp(splitter, { clientX: 620, pointerId: 2 });
      expect(commits).toHaveBeenCalledTimes(1);
      expect(
        useAgentChatSplitStore.getState().persistentPair?.splitPercent,
      ).toBe(62);
    } finally {
      unsub();
    }
  });

  it("restores inline columns, clears CSS var and cancels pending rAF when unmounted mid-drag or when persistent commit is rejected", () => {
    useSideChatState.setState({ split: 50 });
    const panesRef = createRef<HTMLDivElement>();
    const { rerender } = render(
      <div ref={panesRef}>
        <AgentChatSplitter panesRef={panesRef} />
      </div>,
    );
    vi.spyOn(panesRef.current!, "getBoundingClientRect").mockReturnValue({
      left: 0,
      width: 1000,
    } as DOMRect);
    const pendingFrames: FrameRequestCallback[] = [];
    const rafSpy = vi
      .spyOn(window, "requestAnimationFrame")
      .mockImplementation((cb) => {
        pendingFrames.push(cb);
        return pendingFrames.length;
      });
    const cancelSpy = vi
      .spyOn(window, "cancelAnimationFrame")
      .mockImplementation(() => undefined);
    try {
      const splitter = screen.getByRole("separator", {
        name: "Resize chat panes",
      });
      fireEvent.pointerDown(splitter, { clientX: 500, pointerId: 3 });
      expect(splitter).toHaveClass("agent-chat-splitter--active");
      expect(document.documentElement.dataset.resizing).toBe("col");
      fireEvent.pointerMove(splitter, { clientX: 700, pointerId: 3 });
      expect(pendingFrames).toHaveLength(1);

      rerender(<div ref={panesRef} />);
      expect(cancelSpy).toHaveBeenCalledWith(1);
      expect(document.documentElement.dataset.resizing).toBeUndefined();
      // Even if a stale frame fires after unmount, it writes nothing.
      act(() => pendingFrames.shift()?.(16));
      expect(document.querySelector(".agent-chat-splitter--active")).toBeNull();
      expect(
        panesRef.current!.style.getPropertyValue("--agent-chat-split"),
      ).toBe("");
      expect(panesRef.current!.style.gridTemplateColumns).toBe(
        "minmax(0,50fr) 8px minmax(0,50fr)",
      );
      expect(split()).toBe(50);
    } finally {
      rafSpy.mockRestore();
      cancelSpy.mockRestore();
    }

    useAgentChatSplitStore.setState({
      persistentPair: {
        projectId: "other-project",
        primaryChatId: "c1",
        secondaryChatId: "c2",
        splitPercent: 50,
      },
    });
    rerender(
      <div ref={panesRef}>
        <AgentChatSplitter
          panesRef={panesRef}
          persistentProjectId="stale-project"
        />
      </div>,
    );
    const staleSplitter = screen.getByRole("separator", {
      name: "Resize chat panes",
    });
    fireEvent.pointerDown(staleSplitter, { clientX: 500, pointerId: 4 });
    fireEvent.pointerMove(staleSplitter, { clientX: 700, pointerId: 4 });
    fireEvent.pointerUp(staleSplitter, { clientX: 700, pointerId: 4 });
    expect(panesRef.current!.style.gridTemplateColumns).toBe(
      "minmax(0,50fr) 8px minmax(0,50fr)",
    );
    expect(staleSplitter).toHaveAttribute("aria-valuenow", "50");
  });
});

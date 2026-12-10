import { act, fireEvent, render, screen } from "@testing-library/react";
import {
  Profiler,
  useCallback,
  useRef,
  useState,
  type ProfilerOnRenderCallback,
} from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { TurnProjection } from "../../../../domain/acp";
import { useFollowEnd } from "../../transcript/useFollowEnd";
import { page } from "../acpProjection.fixture";
import { PromptPageContext } from "../acpChatPresentationTypes";
import { VirtualTurnList } from "./VirtualTurnList";
import {
  projectTurnBlocks,
  splitMarkdownChunks,
} from "./turnPresentationBlocks";
import { estimateTurnBlockCount } from "./turnViewModel";
import type { TurnListHost } from "../../transcript/chatScroll";
import { useTurnListNavigation } from "../../transcript/useTurnListNavigation";

const rowHeights = new Map<string, number>();
const observers = new Set<ResizeObserverCallback>();
let scrollTop = 0;

function height(element: Element): number {
  if (element.classList.contains("acp-virtual-turn-row"))
    return (
      rowHeights.get(
        element.firstElementChild!.getAttribute("data-turn-id")!,
      ) ?? 72
    );
  return Number.parseFloat((element as HTMLElement).style.height) || 0;
}

function scrollHeight() {
  const list = document.querySelector(".acp-virtual-turns");
  return list
    ? [...list.children].reduce(
        (total, child) =>
          total +
          height(child) +
          (child.classList.contains("acp-virtual-turn-row") ? 24 : 0),
        24,
      )
    : 400;
}

beforeEach(() => {
  vi.useFakeTimers();
  scrollTop = 0;
  rowHeights.clear();
  observers.clear();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      private observed = new Set<Element>();
      private scheduled = false;
      constructor(private callback: ResizeObserverCallback) {
        observers.add(callback);
      }
      observe(target: Element) {
        this.observed.add(target);
        if (this.scheduled) return;
        this.scheduled = true;
        setTimeout(() => {
          this.scheduled = false;
          if (!observers.has(this.callback) || this.observed.size === 0) return;
          const entries = [...this.observed]
            .filter((el) => el.isConnected)
            .map(
              (el) =>
                ({
                  target: el,
                  borderBoxSize: [{ blockSize: height(el), inlineSize: 700 }],
                  contentRect: { height: height(el), width: 700 },
                }) as unknown as ResizeObserverEntry,
            );
          if (entries.length > 0) {
            this.callback(entries, this as unknown as ResizeObserver);
          }
        }, 0);
      }
      unobserve(target: Element) {
        this.observed.delete(target);
      }
      disconnect() {
        this.observed.clear();
        observers.delete(this.callback);
      }
    },
  );
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(400);
  vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockImplementation(
    scrollHeight,
  );
  vi.spyOn(HTMLElement.prototype, "scrollTop", "get").mockImplementation(
    () => scrollTop,
  );
  vi.spyOn(HTMLElement.prototype, "scrollTop", "set").mockImplementation(
    (value) => {
      scrollTop = Math.max(0, Math.min(value, scrollHeight() - 400));
    },
  );
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
    function (this: HTMLElement) {
      if (this.classList.contains("message-list"))
        return new DOMRect(0, 0, 700, 400);
      const row = this.closest(".acp-virtual-turn-row");
      if (row) {
        let top = 12 - scrollTop;
        for (const child of row.parentElement!.children) {
          if (child === row) break;
          top +=
            height(child) +
            (child.classList.contains("acp-virtual-turn-row") ? 24 : 0);
        }
        return new DOMRect(0, top, 700, height(row));
      }
      return new DOMRect(
        0,
        this.classList.contains("acp-virtual-turns") ? 12 - scrollTop : 0,
        700,
        400,
      );
    },
  );
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

function turns(first = 1, count = 100) {
  const turn = page("completed").turns[0]!;
  return Array.from({ length: count }, (_, index) => ({
    ...turn,
    id: ("turn-" + (first + index)) as TurnProjection["id"],
    ordinal: first + index,
  }));
}

function History({
  turns,
  onCommit,
}: {
  turns: readonly TurnProjection[];
  onCommit?: ProfilerOnRenderCallback;
}) {
  const transcriptRef = useRef<HTMLDivElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const endRef = useRef<HTMLDivElement>(null);
  const hostRef = useRef<TurnListHost | null>(null);
  const [scrollport, setScrollport] = useState<HTMLDivElement | null>(null);
  const bindTranscript = useCallback((node: HTMLDivElement | null) => {
    transcriptRef.current = node;
    setScrollport(node);
  }, []);
  const navigationRef = useTurnListNavigation(scrollport, hostRef, turns);
  const { jumpToLatest, updateFollowEnd } = useFollowEnd({
    ownerKey: "chat-1",
    revision: "1",
    transcriptRef,
    contentRef,
    endRef,
  });
  return (
    <>
      <div
        ref={bindTranscript}
        className="message-list"
        onScroll={updateFollowEnd}
      >
        <div ref={contentRef}>
          <Profiler id="turn-list" onRender={onCommit ?? (() => {})}>
            <VirtualTurnList
              navigationRef={hostRef}
              turns={turns}
              renderTurn={(turn) => (
                <article className="acp-turn" data-turn-id={turn.id}>
                  {turn.id}
                  <p>{streamedText(turn)}</p>
                </article>
              )}
            />
          </Profiler>
          <div ref={endRef} />
        </div>
      </div>
      <button
        onClick={() => navigationRef.current?.scrollToTurn("turn-12", "auto")}
      >
        Go to retained turn
      </button>
      <button
        onClick={() => {
          jumpToLatest();
          fireEvent.scroll(transcriptRef.current!);
        }}
      >
        Jump to latest
      </button>
    </>
  );
}

function visibleAnchor() {
  const row = [...document.querySelectorAll<HTMLElement>(".acp-turn")].find(
    (element) => element.getBoundingClientRect().bottom > 16,
  )!;
  return { id: row.dataset.turnId, top: row.getBoundingClientRect().top };
}

it("mounts a requested retained Turn at 12px and preserves it through resize and prepend", () => {
  const current = turns();
  const view = render(<History turns={current} />);
  scrollTo(scrollHeight());
  expect(document.querySelector('[data-turn-id="turn-12"]')).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Go to retained turn" }));
  act(() => vi.advanceTimersByTime(50));
  expect(visibleAnchor()).toEqual({ id: "turn-12", top: 12 });
  act(() => fireEvent.scroll(document.querySelector(".message-list")!));
  rowHeights.set("turn-11", 240);
  act(() => {
    for (const observer of observers) observer([], {} as ResizeObserver);
  });
  view.rerender(<History turns={[...turns(-9, 10), ...current]} />);
  act(() => vi.advanceTimersByTime(50));
  expect(visibleAnchor()).toEqual({ id: "turn-12", top: 12 });
  scrollTo(0);
  expect(visibleAnchor().id).not.toBe("turn-12");
});

function scrollTo(top: number) {
  const transcript = document.querySelector<HTMLElement>(".message-list")!;
  act(() => {
    fireEvent.wheel(transcript);
    transcript.scrollTop = top;
    fireEvent.scroll(transcript);
  });
  act(() => vi.advanceTimersByTime(50));
}

it("Jump to latest lands at the true end after short Turn estimates are measured", () => {
  render(<History turns={turns()} />);
  scrollTo(0);
  fireEvent.click(screen.getByRole("button", { name: "Jump to latest" }));
  act(() => vi.advanceTimersByTime(400));
  // jsdom fires no scroll event for the timed jump's own scrollTop writes.
  fireEvent.scroll(document.querySelector(".message-list")!);
  act(() => vi.advanceTimersByTime(50));
  expect(scrollHeight() - scrollTop - 400).toBeLessThanOrEqual(1);
  expect(document.querySelector('[data-turn-id="turn-100"]')).not.toBeNull();
});

it("retains the settled anchor after a correction scroll event and another history prepend", () => {
  const current = turns();
  const view = render(<History turns={current} />);
  scrollTo(scrollHeight() / 2);
  const before = visibleAnchor();
  const older = [...turns(-9, 10), ...current];
  view.rerender(<History turns={older} />);
  expect(visibleAnchor()).toEqual(before);
  expect(document.querySelectorAll(".acp-turn").length).toBeLessThanOrEqual(40);
  const overscan = document.querySelector<HTMLElement>(".acp-turn")!;
  expect(overscan.dataset.turnId).not.toBe(before.id);
  rowHeights.set(overscan.dataset.turnId!, 120);
  act(() => {
    fireEvent.scroll(document.querySelector(".message-list")!);
    for (const observer of [...observers]) observer([], {} as ResizeObserver);
  });
  expect(visibleAnchor()).toEqual(before);
  act(() => vi.advanceTimersByTime(50));
  const all = [...turns(-19, 10), ...older];
  view.rerender(<History turns={all} />);
  expect(visibleAnchor()).toEqual(before);
  document.querySelector<HTMLElement>(".message-list")!.scrollTop = 0;
  view.rerender(<History turns={[...all]} />);
  expect(scrollTop).toBe(0);
  expect(visibleAnchor().id).toBe("turn--19");
});

it("keeps the same visible Turn when a measured overscan row grows", () => {
  render(<History turns={turns()} />);
  scrollTo(scrollHeight() / 2);
  const before = visibleAnchor();
  const first = document.querySelector<HTMLElement>(".acp-turn")!;
  expect(first.dataset.turnId).not.toBe(before.id);
  rowHeights.set(first.dataset.turnId!, 360);
  act(() => {
    for (const observer of [...observers]) observer([], {} as ResizeObserver);
  });
  expect(visibleAnchor()).toEqual(before);
});

it("yields to reader movement before its scroll event after a row below the viewport grows", () => {
  const current = turns();
  const view = render(<History turns={current} />);
  scrollTo(scrollHeight() / 2);
  // Release any pin from settling the window's initial measurements.
  scrollTo(scrollTop + 1);
  const before = visibleAnchor();
  const pinnedTop = scrollTop;
  const below = [...document.querySelectorAll<HTMLElement>(".acp-turn")].at(
    -1,
  )!;
  expect(below.getBoundingClientRect().top).toBeGreaterThanOrEqual(400);
  rowHeights.set(below.dataset.turnId!, 240);
  act(() => {
    for (const observer of [...observers]) observer([], {} as ResizeObserver);
  });
  expect(scrollTop).toBe(pinnedTop);
  expect(visibleAnchor()).toEqual(before);

  document.querySelector<HTMLElement>(".message-list")!.scrollTop = 0;
  view.rerender(<History turns={[...current]} />);
  expect(scrollTop).toBe(0);
  expect(visibleAnchor().id).toBe("turn-1");
});

function streamedText(turn: TurnProjection) {
  const [item] = turn.items;
  return item?.kind === "text" ? item.payload.text : "";
}

function withText(turn: TurnProjection, text: string, revision: number) {
  const [item] = turn.items;
  return {
    ...turn,
    revision: String(revision) as TurnProjection["revision"],
    items: [{ ...item, payload: { role: "assistant", text } }],
  } as TurnProjection;
}

it("streams each delta into the pinned final Turn in one commit, staying at the end", () => {
  let current = turns();
  let commits = 0;
  const view = render(
    <History turns={current} onCommit={() => (commits += 1)} />,
  );
  scrollTo(scrollHeight());
  const pinnedTop = scrollTop;
  expect(scrollHeight() - pinnedTop - 400).toBeLessThanOrEqual(1);
  commits = 0;

  let streamed = "";
  for (let delta = 1; delta <= 30; delta += 1) {
    streamed += `delta ${delta} `;
    current = [
      ...current.slice(0, -1),
      withText(current.at(-1)!, streamed, delta + 1),
    ];
    view.rerender(<History turns={current} onCommit={() => (commits += 1)} />);

    const last = document.querySelector('[data-turn-id="turn-100"]');
    expect(last).toHaveTextContent(streamed.trim());
    expect(scrollTop).toBe(pinnedTop);
    expect(commits).toBe(delta);
  }
  act(() => vi.advanceTimersByTime(50));
  expect(scrollHeight() - scrollTop - 400).toBeLessThanOrEqual(1);
  expect(
    document.querySelector('[data-turn-id="turn-100"]')!.getBoundingClientRect()
      .bottom,
  ).toBeLessThanOrEqual(400);
});

it("uses a single shared ResizeObserver reading borderBoxSize without per-row DOM layout reads", () => {
  const rowMeasureSpy = vi.fn();
  const rectMock = vi.mocked(HTMLElement.prototype.getBoundingClientRect);
  const originalImpl = rectMock.getMockImplementation()!;
  rectMock.mockImplementation(function (this: HTMLElement) {
    if (this.classList.contains("acp-virtual-turn-row")) rowMeasureSpy();
    return originalImpl.call(this);
  });
  const current = turns();
  render(<History turns={current} />);
  act(() => vi.advanceTimersByTime(50));
  const initialObserverCount = observers.size;
  expect(initialObserverCount).toBeLessThanOrEqual(3);
  expect(rowMeasureSpy).not.toHaveBeenCalled();

  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(2400);
  rowMeasureSpy.mockClear();
  const mountedRows = [
    ...document.querySelectorAll<HTMLElement>(".acp-virtual-turn-row"),
  ];
  expect(mountedRows.length).toBeGreaterThan(3);
  act(() => {
    for (const observer of [...observers]) {
      observer(
        mountedRows.map(
          (row, idx) =>
            ({
              target: row,
              borderBoxSize: [{ blockSize: 120 + idx, inlineSize: 700 }],
              contentRect: { height: 0, width: 700 },
            }) as unknown as ResizeObserverEntry,
        ),
        {} as ResizeObserver,
      );
    }
  });
  expect(observers.size).toBe(initialObserverCount);
  expect(rowMeasureSpy).not.toHaveBeenCalled();
});

it("virtualizes a single giant turn into bounded blocks while keeping code fences intact", () => {
  const samplePage = page("completed");
  const baseTurn = samplePage.turns[0]!;
  const sections = Array.from({ length: 24 }, (_, idx) => {
    const code = "```ts\nconst part" + idx + " = " + idx + ";\n```\n";
    return `## Section ${idx}\n\n${`Paragraph detail for block ${idx}. `.repeat(24)}\n\n${code}`;
  });
  const longText = sections.join("\n\n");
  const chunks = splitMarkdownChunks(longText, 1_800);
  expect(chunks.length).toBeGreaterThan(8);
  for (const chunk of chunks) {
    const fenceCount = (chunk.match(/```/g) ?? []).length;
    expect(fenceCount % 2).toBe(0);
  }

  const giantTurn: TurnProjection = {
    ...baseTurn,
    items: [
      ...baseTurn.items.filter(
        (i) => !(i.kind === "text" && i.payload.role === "assistant"),
      ),
      {
        ...baseTurn.items.find(
          (i) => i.kind === "text" && i.payload.role === "assistant",
        )!,
        payload: { role: "assistant", text: longText },
      } as TurnProjection["items"][number],
    ],
  };
  expect(estimateTurnBlockCount(giantTurn)).toBeGreaterThan(10);

  const giantPage = { ...samplePage, turns: [giantTurn] };
  const blocks = projectTurnBlocks(
    [giantTurn],
    {
      page: giantPage,
      dayTimestamps: [undefined],
      incompleteTurnIds: new Set(),
      fileSummaryInDock: false,
    },
    (turn) => (
      <article className="acp-turn" data-turn-id={turn.id}>
        {turn.id}
      </article>
    ),
  );
  expect(blocks.length).toBeGreaterThan(10);

  const hostRef = { current: null } as { current: TurnListHost | null };
  render(
    <div className="message-list">
      <PromptPageContext value={giantPage}>
        <VirtualTurnList
          turns={[giantTurn]}
          blocks={blocks}
          navigationRef={hostRef}
        />
      </PromptPageContext>
    </div>,
  );
  const renderedRows = document.querySelectorAll(".acp-virtual-turn-row");
  expect(renderedRows.length).toBeLessThan(blocks.length);
  expect(renderedRows.length).toBeLessThanOrEqual(16);
});

it("restores measured row heights across unmount and remount for the same chatKey", () => {
  const sampleTurns = turns(1, 20);
  const samplePage = { ...page("completed"), turns: sampleTurns };
  rowHeights.set("turn-20", 340);
  const renderTurn = (turn: TurnProjection) => (
    <article className="acp-turn" data-turn-id={turn.id}>
      {turn.id}
    </article>
  );

  const first = render(
    <div className="message-list">
      <PromptPageContext value={samplePage}>
        <VirtualTurnList
          chatKey="proj:height-cache-test"
          turns={sampleTurns}
          renderTurn={renderTurn}
        />
      </PromptPageContext>
    </div>,
  );
  act(() => {
    vi.runAllTimers();
  });
  first.unmount();

  // Remount with a fresh default row height (72) before ResizeObserver fires:
  // spacer height reflects the cached 340px measurement immediately.
  rowHeights.clear();
  const second = render(
    <div className="message-list">
      <PromptPageContext value={samplePage}>
        <VirtualTurnList
          chatKey="proj:height-cache-test"
          turns={sampleTurns}
          renderTurn={renderTurn}
        />
      </PromptPageContext>
    </div>,
  );
  const bottomSpacer = (root: HTMLElement) => {
    const spacers = root.querySelectorAll<HTMLElement>(
      ".acp-virtual-turns > div[aria-hidden='true']",
    );
    return Number.parseFloat(spacers[spacers.length - 1]?.style.height || "0");
  };
  const measuredSpacer = bottomSpacer(second.container);
  second.unmount();

  // Compare against an uncached chatKey which starts from estimated 264px rows.
  const cold = render(
    <div className="message-list">
      <PromptPageContext value={samplePage}>
        <VirtualTurnList
          chatKey="proj:height-cache-cold"
          turns={sampleTurns}
          renderTurn={renderTurn}
        />
      </PromptPageContext>
    </div>,
  );
  expect(measuredSpacer).not.toBe(bottomSpacer(cold.container));
  cold.unmount();
});

it("invalidates cached answer chunks when item lifecycle completes with unchanged text", () => {
  const samplePage = page("completed");
  const baseTurn = samplePage.turns[0]!;
  const baseAssistant = baseTurn.items.find(
    (i) => i.kind === "text" && i.payload.role === "assistant",
  )!;
  const longText = Array.from(
    { length: 4 },
    (_, idx) =>
      `## Part ${idx}\n\n${`Long streaming paragraph ${idx}. `.repeat(30)}`,
  ).join("\n\n");
  expect(splitMarkdownChunks(longText, 1_800).length).toBeGreaterThan(1);

  const buildTurn = (
    turnState: TurnProjection["state"],
    lifecycle: "streaming" | "completed",
    revision: string,
    terminalAt: number | null,
    text = longText,
  ): TurnProjection => ({
    ...baseTurn,
    state: turnState,
    items: [
      ...baseTurn.items.filter(
        (i) => !(i.kind === "text" && i.payload.role === "assistant"),
      ),
      {
        ...baseAssistant,
        id: "item-lifecycle-complete" as typeof baseAssistant.id,
        revision: revision as typeof baseAssistant.revision,
        lifecycle,
        terminalAt,
        payload: { role: "assistant", text },
      } as TurnProjection["items"][number],
    ],
  });

  const projectFirstAnswer = (turn: TurnProjection) => {
    const turnPage = { ...samplePage, turns: [turn] };
    const blocks = projectTurnBlocks(
      [turn],
      {
        page: turnPage,
        dayTimestamps: [undefined],
        incompleteTurnIds: new Set(),
        fileSummaryInDock: false,
      },
      () => null,
    );
    const firstAns = blocks.find(([k]) => k.endsWith(":ans:0"));
    expect(firstAns).toBeDefined();
    return { turnPage, renderChunk: firstAns![5] };
  };

  // First project while streaming (populates chunk cache with lifecycle="streaming").
  const streamingTurn = buildTurn("cancelled", "streaming", "1", null);
  const streamingProj = projectFirstAnswer(streamingTurn);
  const view = render(
    <PromptPageContext value={streamingProj.turnPage}>
      {streamingProj.renderChunk()}
    </PromptPageContext>,
  );
  expect(
    view.container
      .querySelector("article.acp-message")
      ?.getAttribute("data-answer-state"),
  ).toBe("partial");

  // Transition to completed with IDENTICAL text (next revision): cached streaming
  // chunk must be invalidated so the earlier chunk renders as completed.
  const completedTurn = buildTurn("cancelled", "completed", "2", 999);
  const completedProj = projectFirstAnswer(completedTurn);
  view.rerender(
    <PromptPageContext value={completedProj.turnPage}>
      {completedProj.renderChunk()}
    </PromptPageContext>,
  );
  expect(
    view.container
      .querySelector("article.acp-message")
      ?.getAttribute("data-answer-state"),
  ).toBeNull();
  view.unmount();
});

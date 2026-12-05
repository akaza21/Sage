import {
  useCallback,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";

import type { TurnProjection } from "../../../domain/acp";
import type { TurnListHost, VirtualTurnTarget } from "../chatScroll";
import type { VirtualTurnBlock } from "./turnPresentationBlocks";
import {
  bsearch,
  computeBlockLayout,
  type BlockLayout,
} from "./virtualTurnLayout";

const ESTIMATED_ROW_HEIGHT = 264;
const listTop = (l: HTMLElement, sp: HTMLElement) =>
  l.getBoundingClientRect().top - sp.getBoundingClientRect().top + sp.scrollTop;
const atEnd = (sp: HTMLElement) =>
  sp.scrollHeight - sp.scrollTop - sp.clientHeight <= 1;

type SavedAnchor = readonly [key: string, turnId: string, inset: number];

function anchorAt(
  blocks: readonly VirtualTurnBlock[],
  blockOffsets: readonly number[],
  relTop: number,
): SavedAnchor | null {
  if (!blocks.length) return null;
  const target = Math.max(0, relTop + 16);
  const i = bsearch(
    Math.max(0, blocks.length - 1),
    (m) => blockOffsets[m + 1]! - (blocks[m]![3] ? 24 : 12) <= target,
  );
  const b = blocks[i];
  return b ? [b[0], b[1].id, blockOffsets[i]! - relTop] : null;
}

function visibleWindow(
  blockOffsets: readonly number[],
  blockCount: number,
  top0: number,
  vh: number,
): readonly [number, number] {
  const totalHeight = blockOffsets[blockCount]!;
  const top = Number.isFinite(top0)
    ? Math.max(0, top0)
    : Math.max(0, totalHeight - vh);
  const start = Math.max(
    0,
    bsearch(blockOffsets.length - 1, (m) => blockOffsets[m]! < top - vh) - 1,
  );
  const end = Math.min(
    blockCount,
    bsearch(blockOffsets.length - 1, (m) => blockOffsets[m]! < top + 2 * vh) +
      1,
  );
  return [start, end];
}

export function VirtualTurnList({
  turns,
  blocks: suppliedBlocks,
  renderTurn,
  navigationRef,
}: {
  turns: readonly TurnProjection[];
  blocks?: readonly VirtualTurnBlock[];
  renderTurn?: (turn: TurnProjection, index: number) => ReactNode;
  navigationRef?: RefObject<TurnListHost | null>;
}) {
  const blocks = useMemo<readonly VirtualTurnBlock[]>(
    () =>
      suppliedBlocks ??
      turns.map((turn, turnIndex) => [
        turn.id,
        turn,
        turnIndex,
        true,
        ESTIMATED_ROW_HEIGHT,
        () => renderTurn?.(turn, turnIndex) ?? null,
      ]),
    [renderTurn, suppliedBlocks, turns],
  );

  const listRef = useRef<HTMLDivElement>(null);
  const [heights, setHeights] = useState<ReadonlyMap<string, number>>(
    () => new Map(),
  );
  const [viewport, setViewport] = useState<readonly [number, number]>([
    Infinity,
    700,
  ]);
  const navigationAnchor = useRef<VirtualTurnTarget | null>(null);
  // Short internal keys avoid repeating long property names in the bundle.
  const stRef = useRef({
    h: new Map<string, number>(),
    k: new WeakMap<Element, string>(),
    n: new Map<string, HTMLDivElement>(),
    o: null as ResizeObserver | null,
    pf: undefined as string | undefined,
    a: null as SavedAnchor | null,
    p: null as readonly [SavedAnchor, number] | null,
    e: false,
    lt: null as number | null,
    vp: [Infinity, 700] as readonly [number, number],
    win: [0, 0] as readonly [number, number],
    lo: null as number | null,
    ly: null as unknown as BlockLayout,
    b: blocks as readonly VirtualTurnBlock[],
  });

  const layout = useMemo(
    () => computeBlockLayout(blocks, heights, turns.length),
    [blocks, heights, turns.length],
  );
  const [blockOffsets, turnOffsets, blockIndexByKey, firstBlockByTurnId] =
    layout;
  const totalHeight = blockOffsets[blocks.length]!;

  const syncHeights = () => setHeights(new Map(stRef.current.h));

  useLayoutEffect(() => {
    const st = stRef.current;
    st.ly = layout;
    st.b = blocks;
    let pruned = false;
    for (const k of st.h.keys()) {
      if (!blockIndexByKey.has(k)) {
        st.h.delete(k);
        pruned = true;
      }
    }
    if (pruned) syncHeights();
  }, [blockIndexByKey, blocks, layout]);

  const [top0, vh] = viewport;
  const [start, end] = visibleWindow(blockOffsets, blocks.length, top0, vh);
  useLayoutEffect(() => {
    stRef.current.win = [start, end];
  }, [start, end]);

  const port = () => listRef.current?.closest<HTMLElement>(".message-list");
  const readViewport = useCallback((event?: Event) => {
    const st = stRef.current;
    const list = listRef.current;
    const scrollport = port();
    if (!list || !scrollport) return;
    if (!event || st.lo === null) st.lo = listTop(list, scrollport);
    const nextTop = scrollport.scrollTop - st.lo;
    if (
      !navigationAnchor.current &&
      (event || st.p || st.lt !== null) &&
      scrollport.scrollTop !== (st.p?.[1] ?? st.lt)
    ) {
      st.p = null;
      st.e = atEnd(scrollport);
      st.a = anchorAt(st.b, st.ly[0], nextTop);
    }
    st.lt = scrollport.scrollTop;
    const height = scrollport.clientHeight;
    const [nextStart, nextEnd] = visibleWindow(
      st.ly[0],
      st.b.length,
      nextTop,
      height,
    );
    if (
      nextStart !== st.win[0] ||
      nextEnd !== st.win[1] ||
      !Number.isFinite(st.vp[0]) ||
      st.vp[1] !== height
    ) {
      st.vp = [nextTop, height];
      st.win = [nextStart, nextEnd];
      setViewport(st.vp);
    }
  }, []);

  useLayoutEffect(() => {
    const st = stRef.current;
    const scrollport = port();
    const observer =
      typeof ResizeObserver === "undefined"
        ? null
        : new ResizeObserver((entries) => {
            const [offs, , idxMap] = st.ly;
            let changed = false;
            let resizedPrior = false;
            let viewportResized = false;
            const consider = (key: string, height: number) => {
              const idx = idxMap.get(key);
              if (idx === undefined || height <= 0 || !Number.isFinite(height))
                return;
              const prior = st.h.get(key);
              const base = prior ?? st.b[idx]?.[4] ?? ESTIMATED_ROW_HEIGHT;
              if (Math.abs(base - height) >= 1) {
                st.h.set(key, height);
                changed = true;
                if (prior !== undefined) resizedPrior = true;
              }
            };
            if (!entries.length) {
              viewportResized = true;
              for (const [k, n] of st.n)
                consider(k, n.getBoundingClientRect().height);
            } else {
              for (const entry of entries) {
                if (entry.target === scrollport) {
                  viewportResized = true;
                  continue;
                }
                const k = st.k.get(entry.target);
                if (k) {
                  consider(
                    k,
                    entry.borderBoxSize?.[0]?.blockSize ||
                      entry.contentRect?.height ||
                      entry.target.getBoundingClientRect().height,
                  );
                }
              }
            }
            if (viewportResized) readViewport();
            if (!changed) return;
            const list = listRef.current;
            if (list && scrollport) {
              if (
                !navigationAnchor.current &&
                !resizedPrior &&
                atEnd(scrollport)
              )
                st.e = true;
              if (resizedPrior && !navigationAnchor.current && !st.e && !st.p) {
                const saved =
                  st.a ??
                  anchorAt(
                    st.b,
                    offs,
                    scrollport.scrollTop - listTop(list, scrollport),
                  );
                if (saved) st.p = [saved, scrollport.scrollTop];
              }
            }
            syncHeights();
          });
    st.o = observer;
    if (observer) {
      if (scrollport) observer.observe(scrollport);
      for (const node of st.n.values()) observer.observe(node);
    }
    if (scrollport) {
      readViewport();
      scrollport.addEventListener("scroll", readViewport, { passive: true });
    }
    return () => {
      observer?.disconnect();
      st.o = null;
      scrollport?.removeEventListener("scroll", readViewport);
    };
  }, [readViewport]);

  useLayoutEffect(() => {
    const list = listRef.current;
    if (!list) return;
    const st = stRef.current;
    const kids = list.children;
    for (const [k, prev] of st.n) {
      const idx = blockIndexByKey.get(k);
      const cur =
        idx !== undefined && idx >= start && idx < end
          ? kids[idx - start + 1]
          : undefined;
      if (cur !== prev) {
        st.o?.unobserve?.(prev);
        st.k.delete(prev);
        st.n.delete(k);
      }
    }
    for (let i = 1; i < kids.length - 1; i += 1) {
      const key = blocks[start + i - 1]?.[0];
      const node = kids[i] as HTMLDivElement;
      if (key && st.n.get(key) !== node) {
        st.n.set(key, node);
        st.k.set(node, key);
        st.o?.observe(node);
      }
    }
  }, [blockIndexByKey, blocks, start, end]);

  useImperativeHandle(
    navigationRef,
    () => ({
      turns,
      offsets: turnOffsets,
      list: listRef,
      target: navigationAnchor,
      refresh: () => {
        readViewport();
        setViewport((c) => [c[0], c[1]]);
      },
      clearPins: () => {
        stRef.current.p = null;
        stRef.current.e = false;
      },
    }),
    [turns, turnOffsets, readViewport],
  );

  useLayoutEffect(() => {
    const st = stRef.current;
    const first = turns[0]?.id;
    const prev = st.pf;
    st.pf = first;
    const list = listRef.current;
    const scrollport = port();
    if (!list || !scrollport) return;
    if (first && prev && first !== prev && !navigationAnchor.current && st.a) {
      st.p ??= [st.a, scrollport.scrollTop];
    }
    if (st.e) {
      scrollport.scrollTop = scrollport.scrollHeight - scrollport.clientHeight;
      readViewport();
    } else if (navigationAnchor.current) {
      navigationAnchor.current.align(
        list,
        scrollport,
        turns,
        turnOffsets,
        readViewport,
      );
      return;
    } else {
      const saved = st.p;
      if (scrollport.scrollTop !== (saved ? saved[1] : st.lt)) {
        readViewport();
      } else if (saved) {
        const [aKey, aTurnId, aInset] = saved[0];
        const idx =
          blockIndexByKey.get(aKey) ?? firstBlockByTurnId.get(aTurnId);
        if (idx === undefined) {
          st.p = null;
        } else {
          const nextTop =
            listTop(list, scrollport) + blockOffsets[idx]! - aInset;
          if (Math.abs(nextTop - scrollport.scrollTop) >= 1) {
            scrollport.scrollTop = nextTop;
            st.p = [saved[0], scrollport.scrollTop];
            readViewport();
          }
        }
      }
    }
    if (!st.p) {
      st.a = anchorAt(
        blocks,
        blockOffsets,
        scrollport.scrollTop - listTop(list, scrollport),
      );
    }
  }, [
    blockIndexByKey,
    blockOffsets,
    blocks,
    end,
    firstBlockByTurnId,
    readViewport,
    start,
    turnOffsets,
    turns,
  ]);

  return (
    <div
      ref={listRef}
      className="acp-virtual-turns"
      role="list"
      aria-label="Chat turns"
    >
      <div aria-hidden="true" style={{ height: blockOffsets[start] }} />
      {blocks.slice(start, end).map(([key, , , isTurnEnd, , render], off) => (
        <div
          key={key}
          className={
            isTurnEnd
              ? "acp-virtual-turn-row"
              : "acp-virtual-turn-row acp-virtual-turn-row--part"
          }
          role="listitem"
          aria-posinset={start + off + 1}
          aria-setsize={blocks.length}
        >
          {render()}
        </div>
      ))}
      <div
        aria-hidden="true"
        style={{ height: Math.max(0, totalHeight - blockOffsets[end]!) }}
      />
    </div>
  );
}

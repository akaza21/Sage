import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type RefObject,
} from "react";
import { ChevronDown, ChevronRight } from "../../ui/leanIcons";
import { resourceKey } from "../../domain/resourceIdentity";
import {
  provenanceLabel,
  type ChangesEntry,
  type ChangesScope,
} from "./agentChanges";
import { ChangesFileDiff } from "./ChangesFileDiff";
import type { ChangesDiffStyle } from "./ChangesToolbar";

const MAX_STACK_ENTRIES = 300;
const OVERSCAN_PX = 480;
const COLLAPSED_CARD_HEIGHT = 40;

function estimateCardHeight(entry: ChangesEntry, collapsed: boolean): number {
  if (collapsed) return COLLAPSED_CARD_HEIGHT;
  if (entry.unavailable) return 112;
  const lineCount = (entry.additions ?? 0) + (entry.deletions ?? 0);
  return Math.max(160, Math.min(lineCount + 8, 60) * 24 + 64);
}

function firstCardAtOrAfter(tops: readonly number[], y: number): number {
  let lo = 0;
  let hi = Math.max(0, tops.length - 2);
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (tops[mid + 1]! <= y) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

function StackedLiveCard({
  entry,
  entryKey,
  scope,
  revision,
  diffStyle,
  chatId,
  active,
  collapsed,
  onToggleCollapse,
  onSelect,
  onHeightMeasured,
}: {
  entry: ChangesEntry;
  entryKey: string;
  scope: ChangesScope;
  revision: number;
  diffStyle: ChangesDiffStyle;
  chatId: string | null;
  active: boolean;
  collapsed: boolean;
  onToggleCollapse: (key: string) => void;
  onSelect: (key: string) => void;
  onHeightMeasured: (key: string, height: number) => void;
}) {
  const cardRef = useRef<HTMLElement>(null);

  useLayoutEffect(() => {
    const node = cardRef.current;
    if (!node || collapsed || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver((items) => {
      const measured = Math.ceil(items[0]?.contentRect.height ?? 0);
      if (measured > COLLAPSED_CARD_HEIGHT) {
        onHeightMeasured(entryKey, measured);
      }
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, [collapsed, entryKey, onHeightMeasured]);

  return (
    <section
      ref={cardRef}
      className={`changes-card${active ? " changes-card--active" : ""}`}
      aria-label={`Changes ${entry.resource.relativePath}`}
      data-changes-card={entryKey}
    >
      <header className="changes-card__header">
        <button
          type="button"
          className="changes-card__toggle"
          aria-expanded={!collapsed}
          onClick={() => {
            onSelect(entryKey);
            onToggleCollapse(entryKey);
          }}
        >
          {collapsed ? (
            <ChevronRight size={14} aria-hidden="true" />
          ) : (
            <ChevronDown size={14} aria-hidden="true" />
          )}
          <span
            className={`changes-rail__badge changes-rail__badge--${entry.statusBadge}`}
            aria-hidden="true"
          >
            {entry.statusBadge}
          </span>
          <span
            className="changes-card__path"
            title={entry.resource.relativePath}
          >
            {entry.resource.relativePath}
          </span>
        </button>
        <span className="changes-card__provenance">
          {provenanceLabel(entry)}
        </span>
        {entry.additions !== null || entry.deletions !== null ? (
          <span className="diff-header__counts">
            <span>{entry.additions !== null ? `+${entry.additions}` : ""}</span>
            <span>{entry.deletions !== null ? `−${entry.deletions}` : ""}</span>
          </span>
        ) : null}
      </header>
      {!collapsed ? (
        entry.unavailable ? (
          <p className="resource-state changes-card__notice">
            {entry.unavailable}
          </p>
        ) : (
          <div
            className="changes-card__body"
            onClick={() => onSelect(entryKey)}
          >
            <ChangesFileDiff
              key={`${scope}:${entryKey}`}
              entry={entry}
              diffStyle={diffStyle}
              chatId={chatId}
              refreshRevision={revision}
              showHeader={false}
            />
          </div>
        )
      ) : null}
    </section>
  );
}

export function StackedChangesList({
  entries,
  activeKey,
  onSelectKey,
  diffStyle,
  chatId,
  scope,
  revision,
  scrollContainerRef,
  scrollRequest,
}: {
  entries: readonly ChangesEntry[];
  activeKey: string | null;
  onSelectKey: (key: string) => void;
  diffStyle: ChangesDiffStyle;
  chatId: string | null;
  scope: ChangesScope;
  revision: number;
  scrollContainerRef: RefObject<HTMLDivElement | null>;
  scrollRequest: number;
}) {
  const visibleEntries = useMemo(
    () => entries.slice(0, MAX_STACK_ENTRIES),
    [entries],
  );
  const stackRef = useRef<HTMLDivElement>(null);
  const [heightCache, setHeightCache] = useState<ReadonlyMap<string, number>>(
    () => new Map(),
  );
  const [collapsedKeys, setCollapsedKeys] = useState<ReadonlySet<string>>(
    () => new Set(),
  );
  const [viewport, setViewport] = useState<readonly [number, number]>([0, 720]);

  const resolveScroller = useCallback(
    () =>
      scrollContainerRef.current ??
      stackRef.current?.closest<HTMLElement>(".changes-surface") ??
      null,
    [scrollContainerRef],
  );

  const onHeightMeasured = useCallback((key: string, height: number) => {
    setHeightCache((prev) => {
      const existing = prev.get(key);
      if (existing !== undefined && Math.abs(existing - height) < 4) {
        return prev;
      }
      const next = new Map(prev);
      if (!next.has(key) && next.size >= MAX_STACK_ENTRIES) {
        next.delete(next.keys().next().value!);
      }
      next.set(key, height);
      return next;
    });
  }, []);

  const toggleCollapse = useCallback((key: string) => {
    setCollapsedKeys((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else if (next.size < MAX_STACK_ENTRIES) next.add(key);
      return next;
    });
  }, []);

  const { keys, heights, tops } = useMemo(() => {
    const entryKeys: string[] = [];
    const entryHeights: number[] = [];
    const offsets: number[] = [];
    let top = 0;
    for (const entry of visibleEntries) {
      const key = resourceKey(entry.resource);
      const collapsed = collapsedKeys.has(key);
      const h = collapsed
        ? COLLAPSED_CARD_HEIGHT
        : (heightCache.get(key) ?? estimateCardHeight(entry, false));
      entryKeys.push(key);
      entryHeights.push(h);
      offsets.push(top);
      top += h;
    }
    offsets.push(top);
    return { keys: entryKeys, heights: entryHeights, tops: offsets };
  }, [collapsedKeys, heightCache, visibleEntries]);

  useLayoutEffect(() => {
    const container = resolveScroller();
    if (!container) return;
    let frame = 0;
    const measure = () => {
      frame = 0;
      const top = container.scrollTop;
      const height = container.clientHeight || 720;
      setViewport((prev) =>
        Math.abs(prev[0] - top) < 24 && Math.abs(prev[1] - height) < 24
          ? prev
          : [top, height],
      );
    };
    const schedule = () => {
      frame ||= requestAnimationFrame(measure);
    };
    measure();
    container.addEventListener("scroll", schedule, { passive: true });
    const observer =
      typeof ResizeObserver === "undefined"
        ? null
        : new ResizeObserver(schedule);
    observer?.observe(container);
    return () => {
      if (frame) cancelAnimationFrame(frame);
      container.removeEventListener("scroll", schedule);
      observer?.disconnect();
    };
  }, [resolveScroller]);

  useEffect(() => {
    if (scrollRequest === 0 || !activeKey) return;
    const container = resolveScroller();
    const targetIndex = keys.indexOf(activeKey);
    if (!container || targetIndex < 0) return;
    container.scrollTop = tops[targetIndex] ?? 0;
    const frame = requestAnimationFrame(() => {
      setViewport([container.scrollTop, container.clientHeight || 720]);
    });
    return () => cancelAnimationFrame(frame);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- scrolls only when scrollRequest increments
  }, [scrollRequest]);

  const windowStart =
    visibleEntries.length === 0
      ? 0
      : firstCardAtOrAfter(tops, Math.max(0, viewport[0] - OVERSCAN_PX));
  const windowEnd =
    visibleEntries.length === 0
      ? 0
      : Math.min(
          visibleEntries.length,
          firstCardAtOrAfter(tops, viewport[0] + viewport[1] + OVERSCAN_PX) + 1,
        );

  return (
    <div
      ref={stackRef}
      className="changes-stack"
      role="feed"
      aria-label="Stacked file diffs"
    >
      {visibleEntries.map((entry, index) => {
        const key = keys[index]!;
        const inWindow = index >= windowStart && index < windowEnd;
        const collapsed = collapsedKeys.has(key);
        const active = key === activeKey;
        if (inWindow) {
          return (
            <StackedLiveCard
              key={key}
              entry={entry}
              entryKey={key}
              scope={scope}
              revision={revision}
              diffStyle={diffStyle}
              chatId={chatId}
              active={active}
              collapsed={collapsed}
              onToggleCollapse={toggleCollapse}
              onSelect={onSelectKey}
              onHeightMeasured={onHeightMeasured}
            />
          );
        }
        return (
          <section
            key={key}
            className="changes-card changes-card--placeholder"
            style={{ height: heights[index] }}
            aria-label={`Changes ${entry.resource.relativePath}`}
            data-changes-placeholder={key}
          >
            <header className="changes-card__header">
              <button
                type="button"
                className="changes-card__toggle"
                aria-expanded={!collapsed}
                onClick={() => onSelectKey(key)}
              >
                <span
                  className={`changes-rail__badge changes-rail__badge--${entry.statusBadge}`}
                  aria-hidden="true"
                >
                  {entry.statusBadge}
                </span>
                <span
                  className="changes-card__path"
                  title={entry.resource.relativePath}
                >
                  {entry.resource.relativePath}
                </span>
              </button>
              <span className="changes-card__provenance">
                {provenanceLabel(entry)}
              </span>
            </header>
          </section>
        );
      })}
    </div>
  );
}

import {
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type RefObject,
} from "react";
import { resourceKey } from "../../domain/resourceIdentity";
import { observeResizeSettled } from "../../ui/resizeSession";
import type { ChangesEntry } from "./agentChanges";

const MAX_RAIL_ENTRIES = 300;

function splitPath(relativePath: string): [basename: string, dir: string] {
  const slash = relativePath.lastIndexOf("/");
  if (slash < 0) return [relativePath, ""];
  return [relativePath.slice(slash + 1), relativePath.slice(0, slash)];
}

export function DiffCounts({
  entry,
  className = "",
}: {
  entry: ChangesEntry;
  className?: string;
}) {
  if (entry.additions === null && entry.deletions === null) return null;
  return (
    <span className={`diff-header__counts${className ? ` ${className}` : ""}`}>
      <span>{entry.additions !== null ? `+${entry.additions}` : ""}</span>
      <span>{entry.deletions !== null ? `−${entry.deletions}` : ""}</span>
    </span>
  );
}

export function ChangesFileRail({
  entries,
  activeKey,
  onSelect,
  compact = false,
}: {
  entries: readonly ChangesEntry[];
  activeKey: string | null;
  onSelect: (key: string) => void;
  compact?: boolean;
}) {
  const visible = entries.slice(0, MAX_RAIL_ENTRIES);
  const buttonRefs = useRef<Array<HTMLButtonElement | null>>([]);

  const handleKeyDown = (
    event: KeyboardEvent<HTMLButtonElement>,
    index: number,
  ) => {
    const last = visible.length - 1;
    const nextIndex =
      event.key === "ArrowDown"
        ? Math.min(last, index + 1)
        : event.key === "ArrowUp"
          ? Math.max(0, index - 1)
          : event.key === "Home"
            ? 0
            : event.key === "End"
              ? last
              : event.key === "Enter" || event.key === " "
                ? index
                : -1;
    if (nextIndex < 0) return;
    if (nextIndex === index && event.key !== "Enter" && event.key !== " ")
      return;
    event.preventDefault();
    const target = visible[nextIndex];
    if (target) onSelect(resourceKey(target.resource));
    if (nextIndex !== index) buttonRefs.current[nextIndex]?.focus();
  };

  return (
    <nav
      className={`changes-rail${compact ? " changes-rail--compact" : ""}`}
      aria-label="Changed files"
    >
      <ul className="changes-rail__list" role="listbox" aria-label="File list">
        {visible.map((entry, index) => {
          const key = resourceKey(entry.resource);
          const active = key === activeKey;
          const [basename, dir] = splitPath(entry.resource.relativePath);
          return (
            <li
              key={key}
              className="changes-rail__row"
              role="option"
              aria-selected={active}
            >
              <button
                ref={(node) => {
                  buttonRefs.current[index] = node;
                }}
                type="button"
                className={`changes-rail__item${active ? " changes-rail__item--active" : ""}`}
                aria-current={active ? "true" : undefined}
                title={entry.resource.relativePath}
                onClick={() => onSelect(key)}
                onKeyDown={(event) => handleKeyDown(event, index)}
              >
                <span
                  className={`changes-rail__badge changes-rail__badge--${entry.statusBadge}`}
                  aria-hidden="true"
                >
                  {entry.statusBadge}
                </span>
                <span className="changes-rail__path">
                  <span className="changes-rail__name">{basename}</span>
                  {dir ? (
                    <span className="changes-rail__dir">{dir}</span>
                  ) : null}
                </span>
                <DiffCounts entry={entry} className="changes-rail__counts" />
              </button>
            </li>
          );
        })}
      </ul>
    </nav>
  );
}

export function useChangesPaneWidth(
  rootRef: RefObject<HTMLElement | null>,
  autoOpenMinWidth: number,
  railToggledRef: RefObject<boolean>,
  setRailOpen: (open: boolean) => void,
  splitMinWidth = 0,
  railSideMinWidth = 0,
) {
  const [flags, setFlags] = useState({
    narrowPane: false,
    compactRail: false,
  });
  const initializedRef = useRef(false);
  useLayoutEffect(() => {
    const node = rootRef.current;
    if (!node) return;
    const measure = () => {
      const next = Math.round(node.getBoundingClientRect().width);
      if (next > 0) {
        const narrowPane = next < splitMinWidth;
        const compactRail = next < railSideMinWidth;
        setFlags((prev) =>
          prev.narrowPane === narrowPane && prev.compactRail === compactRail
            ? prev
            : { narrowPane, compactRail },
        );
        if (!initializedRef.current && !railToggledRef.current) {
          initializedRef.current = true;
          setRailOpen(next >= autoOpenMinWidth);
        }
      }
    };
    measure();
    return observeResizeSettled(node, measure);
  }, [
    autoOpenMinWidth,
    railSideMinWidth,
    railToggledRef,
    rootRef,
    setRailOpen,
    splitMinWidth,
  ]);
  return flags;
}

export function ChangesEmptyState({
  scope,
  thisChatCount,
  gitAvailable,
  allGitCount,
  refreshing,
  onSelectThisChat,
  onSelectAllGit,
  onRefresh,
}: {
  scope: string;
  thisChatCount: number;
  gitAvailable: boolean;
  allGitCount: number;
  refreshing: boolean;
  onSelectThisChat: () => void;
  onSelectAllGit: () => void;
  onRefresh: () => void;
}) {
  const [label, onClick, disabled] =
    scope === "thisTurn" && thisChatCount > 0
      ? [`View This chat (${thisChatCount})`, onSelectThisChat, false]
      : gitAvailable &&
          allGitCount > 0 &&
          scope !== "unstaged" &&
          scope !== "staged"
        ? [`View All Git (${allGitCount})`, onSelectAllGit, false]
        : ["Refresh", onRefresh, refreshing];
  return (
    <div className="resource-state changes-pane__empty">
      <p>No changes in this scope.</p>
      <button
        type="button"
        className="button button--compact"
        disabled={disabled}
        onClick={onClick}
      >
        {label}
      </button>
    </div>
  );
}

import {
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type RefObject,
} from "react";
import { resourceKey } from "../../domain/resourceIdentity";
import type { ChangesEntry } from "./agentChanges";

const MAX_RAIL_ENTRIES = 300;

function splitPath(relativePath: string): [basename: string, dir: string] {
  const slash = relativePath.lastIndexOf("/");
  if (slash < 0) return [relativePath, ""];
  return [relativePath.slice(slash + 1), relativePath.slice(0, slash)];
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
    let nextIndex = -1;
    if (event.key === "ArrowDown") {
      nextIndex = Math.min(visible.length - 1, index + 1);
    } else if (event.key === "ArrowUp") {
      nextIndex = Math.max(0, index - 1);
    } else if (event.key === "Home") {
      nextIndex = 0;
    } else if (event.key === "End") {
      nextIndex = visible.length - 1;
    } else if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      const current = visible[index];
      if (current) onSelect(resourceKey(current.resource));
      return;
    }
    if (nextIndex >= 0 && nextIndex !== index) {
      event.preventDefault();
      const target = visible[nextIndex];
      if (target) onSelect(resourceKey(target.resource));
      buttonRefs.current[nextIndex]?.focus();
    }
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
                {entry.additions !== null || entry.deletions !== null ? (
                  <span className="diff-header__counts changes-rail__counts">
                    <span>
                      {entry.additions !== null ? `+${entry.additions}` : ""}
                    </span>
                    <span>
                      {entry.deletions !== null ? `−${entry.deletions}` : ""}
                    </span>
                  </span>
                ) : null}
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
) {
  const [paneWidth, setPaneWidth] = useState(0);
  const initializedRef = useRef(false);
  useLayoutEffect(() => {
    const node = rootRef.current;
    if (!node || typeof ResizeObserver === "undefined") return;
    const measure = () => {
      const next = Math.round(node.getBoundingClientRect().width);
      if (next > 0) {
        setPaneWidth(next);
        if (!initializedRef.current && !railToggledRef.current) {
          initializedRef.current = true;
          setRailOpen(next >= autoOpenMinWidth);
        }
      }
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(node);
    return () => observer.disconnect();
  }, [autoOpenMinWidth, railToggledRef, rootRef, setRailOpen]);
  return paneWidth;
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
  return (
    <div className="resource-state changes-pane__empty">
      <p>No changes in this scope.</p>
      {scope === "thisTurn" && thisChatCount > 0 ? (
        <button
          type="button"
          className="button button--compact"
          onClick={onSelectThisChat}
        >
          {`View This chat (${thisChatCount})`}
        </button>
      ) : gitAvailable &&
        allGitCount > 0 &&
        scope !== "unstaged" &&
        scope !== "staged" ? (
        <button
          type="button"
          className="button button--compact"
          onClick={onSelectAllGit}
        >
          {`View All Git (${allGitCount})`}
        </button>
      ) : (
        <button
          type="button"
          className="button button--compact"
          disabled={refreshing}
          onClick={onRefresh}
        >
          Refresh
        </button>
      )}
    </div>
  );
}

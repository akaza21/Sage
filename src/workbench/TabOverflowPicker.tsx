import { useId, useMemo, useRef, useState, type RefObject } from "react";
import { useWorkbenchStore } from "../app/store";
import type { WorkbenchTab } from "../domain/workbench";
import { FileKindIcon } from "../features/files/FileKindIcon";
import { GitCompareArrows, Globe2, Settings, X } from "../ui/leanIcons";
import { MenuPopover } from "../ui/MenuPopover";
import { closableTabs, closeBatch } from "./tabBatchClose";

export function TabOverflowPicker({
  open,
  triggerRef,
  visibleTabs,
  activeTabId,
  onDismiss,
}: {
  open: boolean;
  triggerRef: RefObject<HTMLButtonElement | null>;
  visibleTabs: readonly WorkbenchTab[];
  activeTabId: string | null;
  onDismiss: () => void;
}) {
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const pickerId = useId();
  const listId = useId();
  const allTabs = useWorkbenchStore((state) => state.tabs);
  const activateTab = useWorkbenchStore((state) => state.activateTab);
  const closeTab = useWorkbenchStore((state) => state.closeTab);

  const filtered = useMemo(() => {
    const normalized = query.trim().toLowerCase();
    if (!normalized) return visibleTabs;
    return visibleTabs.filter((tab) => {
      const haystack =
        `${tab.title} ${tab.resource?.relativePath ?? ""} ${tab.kind}`.toLowerCase();
      return haystack.includes(normalized);
    });
  }, [query, visibleTabs]);

  const safeIndex =
    filtered.length === 0 ? -1 : Math.min(activeIndex, filtered.length - 1);
  const activeOptionId =
    safeIndex >= 0 ? `${listId}-opt-${safeIndex}` : undefined;

  const savedClosable = closableTabs(
    visibleTabs.filter((tab) => !tab.dirty),
    allTabs,
  );
  const otherClosable = closableTabs(
    visibleTabs.filter((tab) => tab.id !== activeTabId),
    allTabs,
  );

  const selectTab = (tabId: string) => {
    onDismiss();
    void activateTab(tabId);
  };

  return (
    <MenuPopover
      id={pickerId}
      open={open}
      role="dialog"
      ariaLabel="Open tabs"
      className="tab-overflow-picker menu-popover--editor popup-material"
      triggerRef={triggerRef}
      initialFocus="first"
      onDismiss={onDismiss}
    >
      <div className="tab-overflow-picker__search">
        <input
          ref={inputRef}
          type="search"
          className="input"
          aria-label="Filter open tabs"
          aria-controls={listId}
          aria-activedescendant={activeOptionId}
          placeholder="Filter open tabs…"
          value={query}
          onChange={(event) => {
            setQuery(event.target.value);
            setActiveIndex(0);
          }}
          onKeyDown={(event) => {
            if (event.key === "ArrowDown" && filtered.length > 0) {
              event.preventDefault();
              setActiveIndex((idx) => (idx + 1) % filtered.length);
            } else if (event.key === "ArrowUp" && filtered.length > 0) {
              event.preventDefault();
              setActiveIndex(
                (idx) => (idx - 1 + filtered.length) % filtered.length,
              );
            } else if (event.key === "Enter" && safeIndex >= 0) {
              event.preventDefault();
              selectTab(filtered[safeIndex].id);
            }
          }}
        />
      </div>
      <div
        id={listId}
        className="tab-overflow-picker__list"
        role="listbox"
        aria-label="Open tabs"
      >
        {filtered.length === 0 ? (
          <p className="menu-empty">No matching tabs.</p>
        ) : (
          filtered.map((tab, index) => {
            const isActive = tab.id === activeTabId;
            const isHighlighted = index === safeIndex;
            const path = tab.resource?.relativePath ?? "";
            const folder = path.includes("/")
              ? path.slice(0, path.lastIndexOf("/"))
              : "";
            return (
              <div
                key={tab.id}
                id={`${listId}-opt-${index}`}
                role="option"
                aria-selected={isActive}
                className={`tab-overflow-picker__row${isActive ? " tab-overflow-picker__row--active" : ""}${isHighlighted ? " tab-overflow-picker__row--highlighted" : ""}`}
                onMouseEnter={() => setActiveIndex(index)}
              >
                <button
                  type="button"
                  className="tab-overflow-picker__select"
                  onClick={() => selectTab(tab.id)}
                >
                  {tab.kind === "file" ? (
                    <FileKindIcon path={path || tab.title} size={14} />
                  ) : tab.kind === "diff" ? (
                    <GitCompareArrows size={14} aria-hidden="true" />
                  ) : tab.kind === "settings" ? (
                    <Settings size={14} aria-hidden="true" />
                  ) : (
                    <Globe2 size={14} aria-hidden="true" />
                  )}
                  <span className="tab-overflow-picker__copy">
                    <span className="tab-overflow-picker__title">
                      <span>{tab.title}</span>
                      {tab.kind === "diff" ? (
                        <span className="tab__kind-tag">Diff</span>
                      ) : null}
                    </span>
                    {folder ? (
                      <span className="tab-overflow-picker__folder">
                        {folder}
                      </span>
                    ) : null}
                  </span>
                  {tab.dirty ? (
                    <span className="tab__dirty" title="Unsaved changes" />
                  ) : null}
                </button>
                {!tab.pinned ? (
                  <button
                    type="button"
                    className="tab-overflow-picker__close"
                    aria-label={`Close ${tab.title}`}
                    onClick={() => closeTab(tab.id)}
                  >
                    <X size={13} aria-hidden="true" />
                  </button>
                ) : null}
              </div>
            );
          })
        )}
      </div>
      <div className="tab-overflow-picker__footer">
        <button
          type="button"
          className="menu-item"
          disabled={savedClosable.length === 0}
          onClick={() => {
            onDismiss();
            closeBatch(savedClosable, closeTab);
          }}
        >
          Close Saved
        </button>
        <button
          type="button"
          className="menu-item"
          disabled={otherClosable.length === 0}
          onClick={() => {
            onDismiss();
            closeBatch(otherClosable, closeTab);
          }}
        >
          Close Others
        </button>
      </div>
    </MenuPopover>
  );
}

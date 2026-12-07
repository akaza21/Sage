import { useId, useMemo, useState, type RefObject } from "react";
import { useWorkbenchStore } from "../../app/store";
import type { WorkbenchTab } from "../../domain/workbench";
import { FileKindIcon } from "../../features/files/explorer/FileKindIcon";
import { GitCompareArrows, Globe2, Settings, X } from "../../ui/leanIcons";
import { SearchablePickerPopover } from "../../ui/SearchablePickerPopover";
import type { SearchablePickerOption } from "../../ui/PickerOption";
import { closableTabs, closeBatch } from "./useResourceTabStrip";

function tabIcon(tab: WorkbenchTab, path: string) {
  if (tab.kind === "file")
    return <FileKindIcon path={path || tab.title} size={14} />;
  if (tab.kind === "diff")
    return <GitCompareArrows size={14} aria-hidden="true" />;
  if (tab.kind === "settings") return <Settings size={14} aria-hidden="true" />;
  return <Globe2 size={14} aria-hidden="true" />;
}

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
  const [draft, setDraft] = useState("");
  const [query, setQuery] = useState("");
  const pickerId = useId();
  const allTabs = useWorkbenchStore((state) => state.tabs);
  const activateTab = useWorkbenchStore((state) => state.activateTab);
  const closeTab = useWorkbenchStore((state) => state.closeTab);

  const candidates = useMemo<SearchablePickerOption[]>(
    () =>
      visibleTabs.map((tab) => {
        const path = tab.resource?.relativePath ?? "";
        const folder = path.includes("/")
          ? path.slice(0, path.lastIndexOf("/"))
          : "";
        return {
          id: tab.id,
          label: tab.title,
          labelNode: (
            <span className="tab-overflow-picker__title">
              {tab.title}
              {tab.dirty ? (
                <span className="tab__dirty" title="Unsaved changes" />
              ) : null}
              {tab.kind === "diff" ? (
                <span className="tab__kind-tag">Diff</span>
              ) : null}
            </span>
          ),
          subtitle: folder || undefined,
          searchText: `${tab.title} ${path} ${tab.kind}`,
          leadingNode: tabIcon(tab, path),
          trailingAction: tab.pinned
            ? undefined
            : {
                label: `Close ${tab.title}`,
                icon: <X size={13} aria-hidden="true" />,
                onAction: () => closeTab(tab.id),
              },
        };
      }),
    [closeTab, visibleTabs],
  );

  if (!open) return null;

  const savedClosable = closableTabs(
    visibleTabs.filter((tab) => !tab.dirty),
    allTabs,
  );
  const otherClosable = closableTabs(
    visibleTabs.filter((tab) => tab.id !== activeTabId),
    allTabs,
  );

  const dismiss = () => {
    setDraft("");
    setQuery("");
    onDismiss();
  };

  return (
    <SearchablePickerPopover
      id={pickerId}
      activeFallback="first"
      ariaLabel="Open tabs"
      dismissOnTab={false}
      popoverRole="dialog"
      popoverClassName="tab-overflow-picker popup-material"
      candidates={candidates}
      selected={candidates.find((candidate) => candidate.id === activeTabId)}
      selectedId={activeTabId}
      draft={draft}
      setDraft={setDraft}
      query={query}
      onQueryChange={setQuery}
      close={dismiss}
      focusMoved={() => false}
      keyboardOpen={false}
      menuAppearance
      portalTarget="document"
      searchable
      searchPlaceholder="Filter open tabs…"
      triggerRef={triggerRef}
      onSelect={(tabId) => {
        void activateTab(tabId);
      }}
      trailing={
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
      }
    />
  );
}

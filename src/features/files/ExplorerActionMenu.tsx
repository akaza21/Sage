import {
  useCallback,
  useContext,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type RefObject,
} from "react";
import { Copy, Ellipsis, FolderPlus } from "../../ui/leanIcons";

import { useWorkbenchStore } from "../../app/store";
import { selectOpenProject } from "../../app/workbenchSelectors";
import { MenuPopover } from "../../ui/MenuPopover";
import {
  pointerPopoverPosition,
  type PopoverPoint,
} from "../../ui/pointerPopoverPosition";
import {
  explorerSelectionAction,
  isExplorerScopeCurrent,
} from "./explorerActionDialogController";
import { ExplorerContextMenuContext } from "./explorerContextMenu";
import { ExplorerReleasesOpenFiles } from "./explorerOpenFiles";
import { RenameFileControl } from "./RenameFileControl";
import { RenameFolderControl } from "./RenameFolderControl";
import { TrashResourceControl } from "./TrashResourceControl";

export function ExplorerActionMenu() {
  const project = useWorkbenchStore(selectOpenProject);
  const projectGeneration = useWorkbenchStore(
    (state) => state.projectGeneration,
  );
  const transitionEpoch = useWorkbenchStore(
    (state) => state.nativeTransitionEpoch,
  );
  const projectTransitioning = useWorkbenchStore(
    (state) => state.projectTransitioning,
  );
  const selectedResource = useWorkbenchStore((state) => state.selectedResource);
  const directoryListings = useWorkbenchStore(
    (state) => state.directoryListings,
  );
  const tabs = useWorkbenchStore((state) => state.tabs);
  // The resource only: the whole editor state changes with every keystroke.
  const activeResource = useWorkbenchStore(
    (state) => state.activeEditor?.resource ?? null,
  );
  const releaseOpenFiles = useContext(ExplorerReleasesOpenFiles);
  const action = explorerSelectionAction(
    {
      activeEditor: activeResource && { resource: activeResource },
      directoryListings,
      selectedResource,
      tabs,
    },
    releaseOpenFiles,
  );
  const addProjectRoot = useWorkbenchStore((state) => state.addProjectRoot);
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const [openingFocus, setOpeningFocus] = useState<"first" | "last">("first");
  // Null when the button opened the menu.
  const [row, setRow] = useState<HTMLElement | null>(null);
  // Null when the keyboard opened the menu.
  const [point, setPoint] = useState<PopoverPoint | null>(null);
  // A new object per anchor, so the popover follows the row it now belongs to.
  const anchorRef = useMemo<RefObject<HTMLButtonElement | null>>(
    () => ({
      get current() {
        return row?.isConnected
          ? (row as HTMLButtonElement)
          : triggerRef.current;
      },
    }),
    [row],
  );
  // A close hands the focus back on the next frame; reopening before then
  // (a right-click on another row, the "…" button) must keep it instead.
  const focusFrame = useRef<number | null>(null);
  const keepFocus = useCallback(() => {
    if (focusFrame.current !== null) cancelAnimationFrame(focusFrame.current);
    focusFrame.current = null;
  }, []);
  const contextMenu = useContext(ExplorerContextMenuContext);
  useEffect(
    () =>
      contextMenu?.register((anchor, at) => {
        keepFocus();
        setRow(anchor);
        setPoint(at ?? null);
        setOpeningFocus("first");
        setOpen(true);
      }),
    [contextMenu, keepFocus],
  );
  const menuId = useId();
  const actionSource = action.kind === "unavailable" ? null : action.source;
  const rootName =
    project?.roots.find((root) => root.id === actionSource?.rootId)?.name ??
    null;

  const closeMenu = useCallback(
    (restoreFocus = true) => {
      setOpen(false);
      keepFocus();
      if (restoreFocus) {
        focusFrame.current = requestAnimationFrame(() => {
          focusFrame.current = null;
          anchorRef.current?.focus();
        });
      }
    },
    [anchorRef, keepFocus],
  );

  useEffect(() => {
    if (!open || !project) return;
    const scope = {
      projectId: project.id,
      projectGeneration,
      transitionEpoch,
    };
    return useWorkbenchStore.subscribe((state) => {
      if (!isExplorerScopeCurrent(state, scope)) {
        setOpen(false);
      }
    });
  }, [open, project, projectGeneration, transitionEpoch]);

  return (
    <div className="explorer-action-menu">
      <button
        ref={triggerRef}
        type="button"
        aria-label="More Explorer actions"
        aria-controls={menuId}
        // A menu a row opened belongs to that row.
        aria-expanded={open && row === null}
        aria-haspopup="menu"
        title={project ? "More Explorer actions" : "Open a project first"}
        disabled={!project || projectTransitioning}
        onClick={() => {
          keepFocus();
          setOpeningFocus("first");
          setOpen((c) => !c || row !== null);
          setRow(null);
        }}
        onKeyDown={(e) => {
          if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
          e.preventDefault();
          keepFocus();
          setOpeningFocus(e.key === "ArrowUp" ? "last" : "first");
          setRow(null);
          setOpen(true);
        }}
      >
        <Ellipsis size={16} aria-hidden="true" />
      </button>
      <MenuPopover
        id={menuId}
        open={open}
        ariaLabel="Explorer actions"
        positionAt={
          row && point
            ? (popover) => pointerPopoverPosition(point, popover)
            : undefined
        }
        className="menu-popover--editor editor-menu popup-material explorer-action-menu__surface"
        initialFocus={openingFocus}
        keepMounted
        triggerRef={anchorRef}
        onDismiss={(reason) => {
          if (reason === "outside") closeMenu();
          else setOpen(false);
        }}
      >
        <button
          className="menu-item explorer-action-menu__item"
          type="button"
          role="menuitem"
          tabIndex={0}
          onClick={() => {
            if (row && action.kind === "file") {
              void navigator.clipboard
                ?.writeText(action.source.relativePath)
                .catch(() => {});
              closeMenu();
            } else {
              closeMenu();
              void addProjectRoot();
            }
          }}
        >
          {row && action.kind === "file" ? (
            <Copy size={14} aria-hidden="true" />
          ) : (
            <FolderPlus size={14} aria-hidden="true" />
          )}
          <span>
            {row && action.kind === "file"
              ? "Copy relative path"
              : "Add folder root"}
          </span>
        </button>
        {action.kind === "file" || action.kind === "emptyFolder" ? (
          <>
            {action.kind === "file" ? (
              <RenameFileControl
                source={action.source}
                rootName={rootName}
                returnFocusRef={anchorRef}
                onDialogOpen={() => setOpen(false)}
              />
            ) : (
              <RenameFolderControl
                source={action.source}
                rootName={rootName}
                returnFocusRef={anchorRef}
                onDialogOpen={() => setOpen(false)}
              />
            )}
            <TrashResourceControl
              source={action.source}
              kind={action.kind}
              rootName={rootName}
              returnFocusRef={anchorRef}
              onDialogOpen={() => setOpen(false)}
            />
          </>
        ) : (
          <div
            className="menu-item explorer-action-menu__reason"
            role="menuitem"
            aria-disabled="true"
            tabIndex={-1}
          >
            {action.reason}
          </div>
        )}
      </MenuPopover>
    </div>
  );
}

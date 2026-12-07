import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
  type RefObject,
} from "react";

import {
  fileHasUnsavedChanges,
  UNSAVED_FILE_REASON,
} from "../../../app/tabState";
import { type WorkbenchState } from "../../../app/store";
import { useFilesWorkbench, type FilesWorkbenchView } from "../state/selectors";
import {
  parentResource,
  resourceKey,
  sameOrDescendantResource,
  sameResource,
} from "../../../domain/resourceIdentity";
import type { TrashResourceKind } from "../../../domain/project";
import type { ResourceRef } from "../../../domain/resource";
import { ExplorerReleasesOpenFiles } from "../../../shared/state/workbenchSlots";
import type { PopoverPoint } from "../../../ui/pointerPopoverPosition";

const UUID_FOLDER_RE =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export function displayRootName(name: string): string {
  return UUID_FOLDER_RE.test(name.trim()) ? "Local Scratch" : name;
}

export function resourceFromKey(key: string): ResourceRef | null {
  const separator = key.indexOf(":");
  if (separator <= 0) return null;
  const rootLen = Number(key.slice(0, separator));
  if (!Number.isInteger(rootLen) || rootLen < 0) return null;
  const start = separator + 1;
  if (key.length < start + rootLen) return null;
  return {
    rootId: key.slice(start, start + rootLen),
    relativePath: key.slice(start + rootLen),
  };
}

type OpenAt = (anchor: HTMLElement, point?: PopoverPoint) => void;

export interface ExplorerContextMenu {
  register: (openAt: OpenAt) => () => void;
  open: (anchor: HTMLElement, point?: PopoverPoint) => boolean;
}

export function createExplorerContextMenu(): ExplorerContextMenu {
  let current: OpenAt | null = null;
  return {
    register: (openAt) => {
      current = openAt;
      return () => {
        if (current === openAt) current = null;
      };
    },
    open: (anchor, point) => {
      if (!current) return false;
      current(anchor, point);
      return true;
    },
  };
}

export const ExplorerContextMenuContext =
  createContext<ExplorerContextMenu | null>(null);

export const isContextMenuKey = (event: { key: string; shiftKey: boolean }) =>
  event.key === "ContextMenu" || (event.key === "F10" && event.shiftKey);

export function useResourceHasOpenTab(
  source: ResourceRef | null,
  includeDescendants: boolean,
  releasesOpenFile: boolean,
  checkActiveEditor = false,
) {
  return useFilesWorkbench((state) =>
    source && !releasesOpenFile
      ? state.tabs.some(
          (tab) =>
            (tab.kind === "file" || tab.kind === "diff") &&
            (includeDescendants
              ? sameOrDescendantResource(tab.resource, source)
              : sameResource(tab.resource, source)),
        ) ||
        (checkActiveEditor &&
          sameOrDescendantResource(state.activeEditor?.resource, source))
      : false,
  );
}

export type ExplorerSelectionAction =
  | { kind: "file"; source: ResourceRef }
  | { kind: "emptyFolder"; source: ResourceRef }
  | { kind: "unavailable"; reason: string };

type ExplorerSelectionState = Pick<
  WorkbenchState,
  "directoryListings" | "selectedResource" | "tabs"
> & { activeEditor: { resource: ResourceRef } | null };

const SELECT_CLOSED = "Select a visible closed file or empty folder.";
const INCOMPLETE_LISTING =
  "Explorer cannot act on a selection from an incomplete listing.";

export function explorerSelectionAction(
  state: ExplorerSelectionState,
  releaseOpenFiles = false,
): ExplorerSelectionAction {
  const source = state.selectedResource;
  if (!source || source.relativePath.length === 0) {
    return { kind: "unavailable", reason: SELECT_CLOSED };
  }

  const parentListing =
    state.directoryListings[resourceKey(parentResource(source))];
  if (parentListing?.phase !== "ready" || parentListing.value.truncated) {
    return { kind: "unavailable", reason: INCOMPLETE_LISTING };
  }

  const entry = parentListing.value.entries.find((candidate) =>
    sameResource(candidate.resource, source),
  );
  if (!entry || (entry.kind !== "file" && entry.kind !== "directory")) {
    return { kind: "unavailable", reason: SELECT_CLOSED };
  }

  if (entry.kind === "file" && releaseOpenFiles) {
    return fileHasUnsavedChanges(state, source)
      ? { kind: "unavailable", reason: UNSAVED_FILE_REASON }
      : { kind: "file", source };
  }

  const sourceOpen =
    state.tabs.some(
      (tab) =>
        (tab.kind === "file" || tab.kind === "diff") &&
        sameOrDescendantResource(tab.resource, source),
    ) || sameOrDescendantResource(state.activeEditor?.resource, source);
  if (sourceOpen) {
    return {
      kind: "unavailable",
      reason: "Close this resource before renaming or recycling it.",
    };
  }
  if (entry.kind === "file") return { kind: "file", source };

  const folderListing = state.directoryListings[resourceKey(source)];
  if (folderListing?.phase !== "ready" || folderListing.value.truncated) {
    return { kind: "unavailable", reason: INCOMPLETE_LISTING };
  }
  if (folderListing.value.entries.length > 0) {
    return {
      kind: "unavailable",
      reason: "Only empty folders can be renamed or recycled.",
    };
  }
  return { kind: "emptyFolder", source };
}

interface ExplorerActionTarget {
  kind: TrashResourceKind;
  source: ResourceRef;
}

interface CapturedExplorerActionTarget extends ExplorerActionTarget {
  projectId: string;
  projectGeneration: number;
  transitionEpoch: number;
}

export interface ExplorerActionDialogController {
  target: CapturedExplorerActionTarget | null;
  openDialog: (target: ExplorerActionTarget) => boolean;
  closeDialog: (restoreFocus?: boolean, force?: boolean) => void;
  runWithTarget: (
    mutation: (target: ExplorerActionTarget) => Promise<boolean>,
  ) => Promise<boolean | null>;
}

export interface ExplorerActionScope {
  projectId: string;
  projectGeneration: number;
  transitionEpoch: number;
}

export function isExplorerScopeCurrent(
  state: Pick<
    WorkbenchState,
    | "projectTransitioning"
    | "project"
    | "projectGeneration"
    | "nativeTransitionEpoch"
  >,
  scope: ExplorerActionScope,
): boolean {
  return (
    !state.projectTransitioning &&
    state.project?.id === scope.projectId &&
    state.projectGeneration === scope.projectGeneration &&
    state.nativeTransitionEpoch === scope.transitionEpoch
  );
}

function targetIsCurrent(
  state: FilesWorkbenchView,
  target: CapturedExplorerActionTarget,
  releaseOpenFiles: boolean,
) {
  if (!isExplorerScopeCurrent(state, target)) {
    return false;
  }
  const action = explorerSelectionAction(state, releaseOpenFiles);
  return (
    action.kind === target.kind && sameResource(action.source, target.source)
  );
}

export function useExplorerActionDialog({
  clearError,
  inFlight,
  returnFocusRef,
}: {
  clearError: () => void;
  inFlight: boolean;
  returnFocusRef: RefObject<HTMLButtonElement | null>;
}): ExplorerActionDialogController {
  const [target, setTarget] = useState<CapturedExplorerActionTarget | null>(
    null,
  );
  const targetRef = useRef<CapturedExplorerActionTarget | null>(null);
  const closingRef = useRef(false);
  const ownMutationRef = useRef(false);
  const releaseOpenFiles = useContext(ExplorerReleasesOpenFiles);

  const closeDialog = useCallback(
    (restoreFocus = true, force = false) => {
      if ((inFlight && !force) || closingRef.current) return;
      closingRef.current = true;
      targetRef.current = null;
      setTarget(null);
      clearError();
      if (restoreFocus) queueMicrotask(() => returnFocusRef.current?.focus());
    },
    [clearError, inFlight, returnFocusRef],
  );

  const openDialog = useCallback(
    (nextTarget: ExplorerActionTarget) => {
      const state = useFilesWorkbench.getState();
      if (!state.project) return false;
      const captured: CapturedExplorerActionTarget = {
        kind: nextTarget.kind,
        source: { ...nextTarget.source },
        projectId: state.project.id,
        projectGeneration: state.projectGeneration,
        transitionEpoch: state.nativeTransitionEpoch,
      };
      if (!targetIsCurrent(state, captured, releaseOpenFiles)) return false;
      closingRef.current = false;
      clearError();
      targetRef.current = captured;
      setTarget(captured);
      return true;
    },
    [clearError, releaseOpenFiles],
  );

  useEffect(() => {
    if (!target) return;
    return useFilesWorkbench.subscribe((state) => {
      if (
        !ownMutationRef.current &&
        !targetIsCurrent(state, target, releaseOpenFiles)
      ) {
        closeDialog(false, true);
      }
    });
  }, [closeDialog, releaseOpenFiles, target]);

  const runWithTarget = useCallback(
    async (mutation: (value: ExplorerActionTarget) => Promise<boolean>) => {
      const captured = targetRef.current;
      if (!captured || inFlight) return null;
      if (
        !targetIsCurrent(
          useFilesWorkbench.getState(),
          captured,
          releaseOpenFiles,
        )
      ) {
        closeDialog(false, true);
        return null;
      }

      ownMutationRef.current = true;
      let succeeded: boolean;
      try {
        succeeded = await mutation({
          kind: captured.kind,
          source: { ...captured.source },
        });
      } finally {
        ownMutationRef.current = false;
      }

      if (succeeded) closeDialog(true, true);
      else if (
        !targetIsCurrent(
          useFilesWorkbench.getState(),
          captured,
          releaseOpenFiles,
        )
      ) {
        closeDialog(false, true);
      }
      return succeeded;
    },
    [closeDialog, inFlight, releaseOpenFiles],
  );

  return { target, openDialog, closeDialog, runWithTarget };
}

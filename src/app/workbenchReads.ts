import type { WorkbenchTab } from "../domain/chat";
import type { ProjectListItem, ProjectSummary } from "../domain/project";
import { useWorkbenchStore } from "./store";

/**
 * Shared, primitive-or-identity workbench reads every feature needs: the open
 * project and its generation/transition fence, and the tab strip. Features
 * use these named hooks (or their own `state/selectors.ts`) instead of the
 * whole workbench store, so each subscription names exactly what it reads.
 */

/** The open project, or null before one is open. */
export function useOpenProject(): ProjectSummary | null {
  return useWorkbenchStore((state) => state.project);
}

/** The open project's id, or null; stable across unrelated project edits. */
export function useOpenProjectId(): string | null {
  return useWorkbenchStore((state) => state.project?.id ?? null);
}

/** Bumps when the open project's identity or layout is replaced. */
export function useProjectGeneration(): number {
  return useWorkbenchStore((state) => state.projectGeneration);
}

/** The native transition fence the desktop runtime reports. */
export function useNativeTransitionEpoch(): number {
  return useWorkbenchStore((state) => state.nativeTransitionEpoch);
}

/** True while a project switch, chat move or other transition is committing. */
export function useProjectTransitioning(): boolean {
  return useWorkbenchStore((state) => state.projectTransitioning);
}

/** Every project the rail lists. */
export function useProjectList(): ProjectListItem[] {
  return useWorkbenchStore((state) => state.projects);
}

/** The workbench tab strip, in order. */
export function useWorkbenchTabs(): WorkbenchTab[] {
  return useWorkbenchStore((state) => state.tabs);
}

/** The active tab's id, or null when nothing is active. */
export function useActiveTabId(): string | null {
  return useWorkbenchStore((state) => state.activeTabId);
}

import type { WorkbenchState } from "./storeTypes";
import { useWorkbenchStore } from "./store";

/**
 * Shared, primitive-or-identity workbench reads every feature needs: the open
 * project and its generation/transition fence, and the tab strip. Features
 * use these named hooks (or their own `state/selectors.ts`) instead of the
 * whole workbench store, so each subscription names exactly what it reads.
 */

const readField =
  <K extends keyof WorkbenchState>(key: K) =>
  (): WorkbenchState[K] =>
    useWorkbenchStore((state) => state[key]);

/** The open project, or null before one is open. */
export const useOpenProject = readField("project");

/** The open project's id, or null; stable across unrelated project edits. */
export function useOpenProjectId(): string | null {
  return useWorkbenchStore((state) => state.project?.id ?? null);
}

/** Bumps when the open project's identity or layout is replaced. */
export const useProjectGeneration = readField("projectGeneration");

/** The native transition fence the desktop runtime reports. */
export const useNativeTransitionEpoch = readField("nativeTransitionEpoch");

/** True while a project switch, chat move or other transition is committing. */
export const useProjectTransitioning = readField("projectTransitioning");

/** Every project the rail lists. */
export const useProjectList = readField("projects");

/** The workbench tab strip, in order. */
export const useWorkbenchTabs = readField("tabs");

/** The active tab's id, or null when nothing is active. */
export const useActiveTabId = readField("activeTabId");

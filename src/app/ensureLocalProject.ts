import type { BootstrapSnapshot } from "../domain/workbench";
import { getWorkbenchPorts } from "../ports/workbenchRuntime";

export function localProjectTransitionSpec(previousProjectId: string | null) {
  return {
    invoke: (expectedTransitionEpoch: number) =>
      getWorkbenchPorts().project.ensureLocalProject(expectedTransitionEpoch),
    validateCommitted: (snapshot: BootstrapSnapshot) =>
      snapshot.project !== null &&
      (previousProjectId === null ||
        snapshot.project.id !== previousProjectId ||
        snapshot.project.roots.length === 0),
    classifyUnknown: (snapshot: BootstrapSnapshot) =>
      snapshot.project?.roots.length === 0
        ? ("committed" as const)
        : snapshot.project?.id === previousProjectId ||
            previousProjectId === null
          ? ("unchanged" as const)
          : null,
    preserveChatOwnership: false,
  };
}

import type { BootstrapSnapshot } from "../domain/workbench";
import { getWorkbenchPorts } from "../ports/workbenchRuntime";
import { currentProjectLayout as layout } from "./projectProjection";
import type { WorkbenchState } from "./storeTypes";

export function switchProjectTransitionSpec(
  projectId: string,
  previousProjectId: string,
  get: () => WorkbenchState,
) {
  return {
    preInvalidate: true,
    prepare: () => get().flushActiveEditor(),
    invoke: (expectedTransitionEpoch: number) =>
      getWorkbenchPorts().project.switchProject(
        {
          targetProjectId: projectId,
          currentLayout: layout(get())!,
        },
        expectedTransitionEpoch,
      ),
    validateCommitted: (snapshot: BootstrapSnapshot) =>
      snapshot.project?.id === projectId,
    classifyUnknown: (snapshot: BootstrapSnapshot) =>
      snapshot.project?.id === projectId
        ? ("committed" as const)
        : snapshot.project?.id === previousProjectId
          ? ("unchanged" as const)
          : null,
    preserveChatOwnership: false,
  };
}

import type { CreateProjectRequest } from "../domain/workbench";

export interface ProjectSlice {
  projectGeneration: number;
  chatLayoutEpoch: number;
  nativeTransitionEpoch: number;
  projectTransitioning: boolean;
  initialize: () => Promise<void>;
  persistLayout: () => Promise<void>;
  closeWorkbench: () => Promise<void>;
  createProject: (request: CreateProjectRequest) => Promise<boolean>;
  ensureLocalProject: () => Promise<void>;
  addProjectRoot: () => Promise<void>;
  switchProject: (projectId: string) => Promise<void>;
}

export type ArtifactKind = "markdown" | "diagram" | "html";

export interface ArtifactSummary {
  id: string;
  projectId: string;
  chatId: string;
  turnId: string | null;
  title: string;
  kind: ArtifactKind;
  summary: string;
  actionable: boolean;
  version: number;
  unresolvedAnnotationCount: number;
  resolvedAnnotationCount: number;
  createdAt: number;
  updatedAt: number;
  filePath: string | null;
}

/** Shared project identity labels for pickers and navigation. Never rename projects. */
type ProjectNameSource = { id: string; name: string; parentPath?: string };

export function projectNameOption(
  { id, name, parentPath: parent }: ProjectNameSource,
  projects: readonly ProjectNameSource[],
) {
  const duplicate = projects.some(
    (other) => other.id !== id && other.name === name,
  );
  const path = parent ?? "No source folder";
  return {
    id,
    label: name,
    subtitle: duplicate
      ? path.length > 64
        ? `...${path.slice(-61)}`
        : path
      : undefined,
    accessibleLabel: duplicate
      ? `${name}, ${path}${projects.some((other) => other.id !== id && other.name === name && other.parentPath === parent) ? `, ${id}` : ""}`
      : undefined,
  };
}

export const MAX_AGENT_RAIL_PROJECTS = 64;

/**
 * Model and effort belong to the harness they were picked in, so the native
 * store replaces the record whole; one without a harness clears it.
 */
export interface NewChatDefaults {
  harnessId: string | null;
  modelId: string | null;
  effort: string | null;
}

/** A default that cannot run is reported, never rewritten. */
type DefaultHarnessStatus =
  "available" | "detecting" | "unavailable" | "notInstalled" | "unknown";

/** `unknown`: nothing discovered can judge it yet, so a new chat checks it
 * against the session's configuration. */
type DefaultOptionStatus = "available" | "unavailable" | "unknown";

/** Each status is null when that value is not stored. */
export interface NewChatDefaultsState {
  defaults: NewChatDefaults;
  harnessStatus: DefaultHarnessStatus | null;
  modelStatus: DefaultOptionStatus | null;
  effortStatus: DefaultOptionStatus | null;
}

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

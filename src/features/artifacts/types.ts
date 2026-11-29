import { isRecord } from "../../domain/guards";

export const MAX_ARTIFACTS_PER_CHAT = 32;
export const MAX_ARTIFACT_VERSION = 20;
export const MAX_ARTIFACT_ANNOTATION_QUOTE_BYTES = 1024;
export const MAX_ARTIFACT_ANNOTATION_ANCHOR_BYTES = 256;
export const MAX_ARTIFACT_ANNOTATION_COMMENT_BYTES = 2048;

export type ArtifactKind = "markdown" | "diagram" | "html";

export interface ArtifactVersionSummary {
  version: number;
  title: string;
  summary: string;
  createdAt: number;
}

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

export interface ArtifactAnnotation {
  id: string;
  projectId: string;
  chatId: string;
  artifactId: string;
  version: number;
  quote: string;
  anchor: string;
  comment: string;
  resolved: boolean;
  createdAt: number;
  resolvedAt: number | null;
}

export interface ArtifactRecord extends ArtifactSummary {
  content: string;
  requestedVersion: number;
  versions: readonly ArtifactVersionSummary[];
  unresolvedAnnotations: readonly ArtifactAnnotation[];
  annotations: readonly ArtifactAnnotation[];
}

export interface ArtifactUpdatedEventV1 {
  artifact: ArtifactSummary;
  open: boolean;
  isNew: boolean;
}

export interface ArtifactPreferences {
  autoOpenArtifacts: boolean;
}

function isArtifactKind(value: unknown): value is ArtifactKind {
  return value === "markdown" || value === "diagram" || value === "html";
}

function finiteInt(value: unknown): number | null {
  return typeof value === "number" && Number.isSafeInteger(value)
    ? value
    : null;
}

export function parseArtifactSummary(value: unknown): ArtifactSummary | null {
  if (!isRecord(value)) return null;
  const version = finiteInt(value.version);
  const unresolved = finiteInt(value.unresolvedAnnotationCount);
  const resolved = finiteInt(value.resolvedAnnotationCount);
  const createdAt = finiteInt(value.createdAt);
  const updatedAt = finiteInt(value.updatedAt);
  if (
    typeof value.id !== "string" ||
    !value.id ||
    typeof value.projectId !== "string" ||
    !value.projectId ||
    typeof value.chatId !== "string" ||
    !value.chatId ||
    (value.turnId !== null && typeof value.turnId !== "string") ||
    typeof value.title !== "string" ||
    !isArtifactKind(value.kind) ||
    typeof value.summary !== "string" ||
    typeof value.actionable !== "boolean" ||
    version === null ||
    version < 1 ||
    version > MAX_ARTIFACT_VERSION ||
    unresolved === null ||
    unresolved < 0 ||
    resolved === null ||
    resolved < 0 ||
    createdAt === null ||
    updatedAt === null ||
    (value.filePath !== null && typeof value.filePath !== "string")
  ) {
    return null;
  }
  return {
    id: value.id,
    projectId: value.projectId,
    chatId: value.chatId,
    turnId: value.turnId,
    title: value.title,
    kind: value.kind,
    summary: value.summary,
    actionable: value.actionable,
    version,
    unresolvedAnnotationCount: unresolved,
    resolvedAnnotationCount: resolved,
    createdAt,
    updatedAt,
    filePath: value.filePath,
  };
}

export function parseArtifactVersionSummary(
  value: unknown,
): ArtifactVersionSummary | null {
  if (!isRecord(value)) return null;
  const version = finiteInt(value.version);
  const createdAt = finiteInt(value.createdAt);
  if (
    version === null ||
    version < 1 ||
    version > MAX_ARTIFACT_VERSION ||
    typeof value.title !== "string" ||
    typeof value.summary !== "string" ||
    createdAt === null
  ) {
    return null;
  }
  return { version, title: value.title, summary: value.summary, createdAt };
}

export function parseArtifactAnnotation(
  value: unknown,
): ArtifactAnnotation | null {
  if (!isRecord(value)) return null;
  const version = finiteInt(value.version);
  const createdAt = finiteInt(value.createdAt);
  const resolvedAt =
    value.resolvedAt === null ? null : finiteInt(value.resolvedAt);
  if (
    typeof value.id !== "string" ||
    !value.id ||
    typeof value.projectId !== "string" ||
    typeof value.chatId !== "string" ||
    typeof value.artifactId !== "string" ||
    version === null ||
    version < 1 ||
    typeof value.quote !== "string" ||
    typeof value.anchor !== "string" ||
    typeof value.comment !== "string" ||
    typeof value.resolved !== "boolean" ||
    createdAt === null ||
    (value.resolvedAt !== null && resolvedAt === null)
  ) {
    return null;
  }
  return {
    id: value.id,
    projectId: value.projectId,
    chatId: value.chatId,
    artifactId: value.artifactId,
    version,
    quote: value.quote,
    anchor: value.anchor,
    comment: value.comment,
    resolved: value.resolved,
    createdAt,
    resolvedAt,
  };
}

export function parseArtifactRecord(value: unknown): ArtifactRecord | null {
  const summary = parseArtifactSummary(value);
  if (!summary || !isRecord(value)) return null;
  const requestedVersion = finiteInt(value.requestedVersion);
  if (
    typeof value.content !== "string" ||
    requestedVersion === null ||
    requestedVersion < 1 ||
    !Array.isArray(value.versions) ||
    !Array.isArray(value.unresolvedAnnotations) ||
    !Array.isArray(value.annotations)
  ) {
    return null;
  }
  const versions = value.versions
    .map(parseArtifactVersionSummary)
    .filter((entry): entry is ArtifactVersionSummary => entry !== null);
  const unresolvedAnnotations = value.unresolvedAnnotations
    .map(parseArtifactAnnotation)
    .filter((entry): entry is ArtifactAnnotation => entry !== null);
  const annotations = value.annotations
    .map(parseArtifactAnnotation)
    .filter((entry): entry is ArtifactAnnotation => entry !== null);
  return {
    ...summary,
    content: value.content,
    requestedVersion,
    versions,
    unresolvedAnnotations,
    annotations,
  };
}

export function parseArtifactUpdatedEvent(
  value: unknown,
): ArtifactUpdatedEventV1 | null {
  if (!isRecord(value)) return null;
  const artifact = parseArtifactSummary(value.artifact);
  if (
    !artifact ||
    typeof value.open !== "boolean" ||
    typeof value.isNew !== "boolean"
  ) {
    return null;
  }
  return { artifact, open: value.open, isNew: value.isNew };
}

export function parseArtifactPreferences(
  value: unknown,
): ArtifactPreferences | null {
  if (!isRecord(value) || typeof value.autoOpenArtifacts !== "boolean")
    return null;
  return { autoOpenArtifacts: value.autoOpenArtifacts };
}

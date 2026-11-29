import { decimalU64Counter, isRecord } from "./guards";
import { utf8ByteLength } from "./text";
import { unsafeDisplayCharacter } from "./browserContext";

export const MAX_ARTIFACT_ID_BYTES = 64;
export const MAX_ARTIFACT_TITLE_BYTES = 160;
export const MAX_ARTIFACT_ANCHOR_BYTES = 256;
export const MAX_ARTIFACT_QUOTE_BYTES = 1024;
export const MAX_ARTIFACT_COMMENT_BYTES = 2048;
export const MAX_ARTIFACT_VERSION = 20;

export interface ArtifactAnnotationContext {
  kind: "artifactAnnotation";
  artifactId: string;
  annotationId: string;
  title: string;
  version: string;
  quote: string;
  anchor: string;
  comment: string;
}

const ARTIFACT_ANNOTATION_KEYS =
  "anchor,annotationId,artifactId,comment,kind,quote,title,version";

function validArtifactId(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    utf8ByteLength(value) <= MAX_ARTIFACT_ID_BYTES &&
    /^[A-Za-z0-9_-]+$/.test(value)
  );
}

function safeBoundedText(
  value: unknown,
  maxBytes: number,
  allowNewline = false,
): value is string {
  return (
    typeof value === "string" &&
    utf8ByteLength(value) <= maxBytes &&
    ![...value].some(
      (character) =>
        !(allowNewline && character === "\n") &&
        unsafeDisplayCharacter(character),
    )
  );
}

export function parseArtifactAnnotationContext(
  value: unknown,
): ArtifactAnnotationContext | null {
  if (!isRecord(value) || value.kind !== "artifactAnnotation") return null;
  if (Object.keys(value).sort().join() !== ARTIFACT_ANNOTATION_KEYS)
    return null;
  const version = decimalU64Counter(value.version, { allowZero: false });
  if (!version || Number(version) < 1 || Number(version) > MAX_ARTIFACT_VERSION)
    return null;
  if (
    !validArtifactId(value.artifactId) ||
    !validArtifactId(value.annotationId) ||
    !safeBoundedText(value.title, MAX_ARTIFACT_TITLE_BYTES) ||
    value.title.length === 0 ||
    !safeBoundedText(value.anchor, MAX_ARTIFACT_ANCHOR_BYTES) ||
    !safeBoundedText(value.quote, MAX_ARTIFACT_QUOTE_BYTES, true) ||
    value.quote.trim().length === 0 ||
    !safeBoundedText(value.comment, MAX_ARTIFACT_COMMENT_BYTES, true)
  ) {
    return null;
  }
  const comment = value.comment.trim();
  if (comment.length === 0) return null;
  return {
    kind: "artifactAnnotation",
    artifactId: value.artifactId,
    annotationId: value.annotationId,
    title: value.title,
    version,
    quote: value.quote,
    anchor: value.anchor,
    comment,
  };
}

export function isArtifactAnnotation(context: {
  kind: string;
}): context is ArtifactAnnotationContext {
  return context.kind === "artifactAnnotation";
}

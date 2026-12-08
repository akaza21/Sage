import {
  dispatchAttachChatContext,
  dispatchCaptureChatOwnership,
  dispatchDetachChatContext,
} from "../../app/workbenchReads";
import {
  attachedContextKey,
  type ArtifactAnnotationContext,
} from "../../domain/attachedContext";
import type { ArtifactAnnotation, ArtifactSummary } from "./types";

export async function copyArtifactText(
  text: string,
  setCopied: (copied: boolean) => void,
): Promise<void> {
  try {
    await navigator.clipboard?.writeText(text);
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1600);
  } catch {
    // Clipboard unavailable in constrained webview contexts.
  }
}

export function toArtifactAnnotationContext(
  artifact: Pick<ArtifactSummary, "id" | "title" | "version">,
  annotation: ArtifactAnnotation,
): ArtifactAnnotationContext {
  return {
    kind: "artifactAnnotation",
    artifactId: artifact.id,
    annotationId: annotation.id,
    title: artifact.title,
    version: String(annotation.version || artifact.version),
    quote: annotation.quote,
    anchor: annotation.anchor,
    comment: annotation.comment,
  };
}

export function attachArtifactAnnotationToChat(
  chatId: string,
  artifact: Pick<ArtifactSummary, "id" | "title" | "version">,
  annotation: ArtifactAnnotation,
): boolean {
  const intent = dispatchCaptureChatOwnership(chatId);
  if (!intent) return false;
  return dispatchAttachChatContext(
    intent,
    toArtifactAnnotationContext(artifact, annotation),
  );
}

export function detachArtifactAnnotationFromChat(
  chatId: string,
  artifactId: string,
  annotationId: string,
): boolean {
  const intent = dispatchCaptureChatOwnership(chatId);
  if (!intent) return false;
  const key = attachedContextKey({
    kind: "artifactAnnotation",
    artifactId,
    annotationId,
    title: "",
    version: "1",
    quote: "",
    anchor: "",
    comment: "",
  });
  return dispatchDetachChatContext(intent, key);
}

import { useArtifactsWorkbench } from "./state/selectors";
import {
  attachedContextKey,
  MAX_ATTACHED_CONTEXTS_PER_TURN,
  type ArtifactAnnotationContext,
} from "../../domain/attachedContext";
import type { ArtifactAnnotation, ArtifactSummary } from "./types";

const nextFrame = () =>
  new Promise((resolve) => requestAnimationFrame(() => resolve(undefined)));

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
  const state = useArtifactsWorkbench.getState();
  const intent = state.captureChatOwnership(chatId);
  if (!intent) return false;
  return state.attachChatContext(
    intent,
    toArtifactAnnotationContext(artifact, annotation),
  );
}

export function detachArtifactAnnotationFromChat(
  chatId: string,
  artifactId: string,
  annotationId: string,
): boolean {
  const state = useArtifactsWorkbench.getState();
  const intent = state.captureChatOwnership(chatId);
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
  return state.detachChatContext(intent, key);
}

export async function submitPromptToChat(
  chatId: string,
  prompt: string,
  options?: {
    contexts?: readonly ArtifactAnnotationContext[];
    onRestorePane?: () => void;
  },
): Promise<boolean> {
  await useArtifactsWorkbench.getState().activateTab(chatId);
  const state = useArtifactsWorkbench.getState();
  const intent = state.captureChatOwnership(chatId);
  if (!intent) return false;

  for (const ctx of (options?.contexts ?? []).slice(
    0,
    MAX_ATTACHED_CONTEXTS_PER_TURN,
  )) {
    state.attachChatContext(intent, ctx);
  }

  const trimmed = prompt.trim();
  const existing = state.chatUiById[chatId]?.composerText ?? "";
  const finalText = existing.trim() ? existing : trimmed;
  if (finalText && !state.setChatComposer(intent, finalText)) return false;

  options?.onRestorePane?.();
  const form = () =>
    document.querySelector<HTMLFormElement>(
      `.agent-chat-pane[data-chat-id="${CSS.escape(chatId)}"] form.composer`,
    );
  for (let frame = 0; frame < 120; frame += 1) {
    await nextFrame();
    const field = form()?.querySelector("textarea");
    if (!field || field.value === finalText) break;
  }
  const targetForm = form();
  if (!targetForm) return false;
  targetForm.requestSubmit();
  return true;
}

import { useEffect } from "react";
import { whenIdle } from "../../../ui/useRetainedElement";
import { preloadWorkbenchChatRowMenu } from "../../../shared/state/workbenchSlots";
import { ComposerOptionsPart } from "../lazy/composerOptionsPart";
import { preloadChatHandoffControl } from "../lazy/handoffControlPart";
import type * as LocationChunk from "../home/ComposerLocationStrip";
import type * as SlashChunk from "../commands/ComposerSlashController";
import type * as LiveActivityChunk from "../ChatLiveActivityFooter";
import { lazyParts } from "../../../ui/lazyPartsFactory";

export const LiveActivityPart = lazyParts<typeof LiveActivityChunk>(
  () => import("../ChatLiveActivityFooter"),
);

export const LocationPart = lazyParts<typeof LocationChunk>(
  () => import("../home/ComposerLocationStrip"),
);

/** The `/` controller facade: composer commands and a chat's first send. */
export const SlashPart = lazyParts<
  Pick<typeof SlashChunk, "ComposerSlashController" | "FirstChatSend">
>(() => import("../commands/ComposerSlashController"));

/**
 * The session strip's chunk. The composer mounts its chrome gate from it,
 * which the transcript already loads for any chat with a session surface;
 * the gate fetches the chrome itself only while the session reports some.
 */
export { NoticePart } from "../lazyParts";

export const preloadChatAccess = () =>
  import("../harness-controls/ChatAccessSelection");

export const preloadModelMenu = () =>
  import("../harness-controls/ComposerModelMenu");

let composerChunksPreloaded = false;

function preloadComposerLazyChunks(): void {
  if (composerChunksPreloaded) return;
  composerChunksPreloaded = true;
  void preloadModelMenu().catch(() => undefined);
  void preloadChatAccess().catch(() => undefined);
  void SlashPart.preload().catch(() => undefined);
  void ComposerOptionsPart.preload().catch(() => undefined);
  void preloadWorkbenchChatRowMenu().catch(() => undefined);
  void preloadChatHandoffControl().catch(() => undefined);
}

export function usePreloadComposerChunks(): void {
  useEffect(
    () =>
      composerChunksPreloaded ? undefined : whenIdle(preloadComposerLazyChunks),
    [],
  );
}

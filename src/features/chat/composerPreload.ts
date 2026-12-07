import { useEffect } from "react";
import { whenIdle } from "../../ui/whenIdle";
import { preloadWorkbenchChatRowMenu } from "../../shared/state/workbenchSlots";
import { ComposerOptionsPart } from "./lazy/composerOptionsPart";
import { preloadChatHandoffControl } from "./lazy/handoffControlPart";
import { SlashPart } from "./composerLazyParts";

export const preloadChatAccess = () => import("./ChatAccessSelection");
export const preloadModelMenu = () => import("./ComposerModelMenu");
export const preloadDraftEffortControl = () => import("./DraftEffortControl");

let composerChunksPreloaded = false;

export function preloadComposerLazyChunks(): void {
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

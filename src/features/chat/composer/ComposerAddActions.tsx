import { useEffect } from "react";
import { useStore } from "zustand";
import {
  harnessModelCache,
  harnessModelIdentity,
  rememberHarnessModels,
} from "../../../app/harnessModelCache";
import type { HarnessDefinition, ModelOption } from "../../../domain/harness";
import { desktop } from "../../../services/desktop";
import type {
  ComposerAddActionsProps,
  ComposerOptionsProps,
} from "./chatComposerRegionProps";
import { lazyParts } from "../../../ui/lazyPartsFactory";
// The + menu Extensions and managed MCP views load with this menu chunk.
import { ExtensionsPopover } from "./ComposerExtensions";
import type * as SectionChunk from "../commands/ComposerSectionMenu";
const SectionPart = lazyParts<
  Pick<typeof SectionChunk, "ComposerOptionsMenu" | "ComposerSectionMenu">
>(() => import("../commands/ComposerSectionMenu"));

/** The harness lists nothing new this soon after a failed listing. */
const RELIST_AFTER_MS = 60_000;

/**
 * Asks `harness` for the models it lists before a session, for a chat whose
 * harness is not the one the workbench selected and whose models the cache
 * does not hold, and remembers them. A harness that lists nothing is asked
 * once more after its own backoff.
 */
export function ListedHarnessModels({
  harness,
}: {
  harness: HarnessDefinition | undefined;
}) {
  const identity = harnessModelIdentity(harness);
  const harnessId = harness?.installState === "available" ? harness.id : null;
  const generation = useStore(harnessModelCache, (state) => state.entries);
  useEffect(() => {
    if (harnessId === null) return;
    let current = true;
    let tries = 2;
    let relist: ReturnType<typeof setTimeout> | undefined;
    const list = () =>
      desktop
        .listHarnessModels(harnessId)
        .catch((): ModelOption[] => [])
        .then((models) => {
          // Models listed for an account that has since changed are dropped.
          if (!current || harnessModelCache.getState().entries !== generation)
            return;
          rememberHarnessModels(identity, models);
          if (models.length === 0 && --tries > 0)
            relist = setTimeout(list, RELIST_AFTER_MS);
        });
    void list();
    return () => {
      current = false;
      clearTimeout(relist);
    };
  }, [generation, harnessId, identity]);
  return null;
}

export {
  ComposerNoticeSurface,
  HarnessAccountMenu,
} from "../harness-controls/ChatSignInNotices";

export function ComposerOptionsMenu(props: ComposerOptionsProps) {
  return (
    <SectionPart
      part="ComposerOptionsMenu"
      {...props}
      extensions={ExtensionsPopover}
    />
  );
}
export function ComposerAddActions(props: ComposerAddActionsProps) {
  return <SectionPart part="ComposerSectionMenu" {...props} />;
}

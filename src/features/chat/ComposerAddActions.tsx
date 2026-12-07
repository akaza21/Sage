import type {
  ComposerAddActionsProps,
  ComposerOptionsProps,
} from "./chatComposerRegionProps";
import { lazyParts } from "../../ui/lazyPartsFactory";
// The + menu Extensions and managed MCP views load with this menu chunk.
import { ExtensionsPopover } from "./ComposerExtensions";
import type * as SectionChunk from "./ComposerSectionMenu";
const SectionPart = lazyParts<
  Pick<typeof SectionChunk, "ComposerOptionsMenu" | "ComposerSectionMenu">
>(() => import("./ComposerSectionMenu"));

export { ListedHarnessModels } from "./ListedHarnessModels";
export { ComposerNoticeSurface, HarnessAccountMenu } from "./ChatSignInNotices";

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

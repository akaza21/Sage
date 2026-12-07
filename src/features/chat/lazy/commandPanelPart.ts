import { lazyParts } from "../../../ui/lazyPartsFactory";
import type * as CommandPanelChunk from "../ComposerCommandPanel";

export const CommandPanelPart = lazyParts<
  Pick<
    typeof CommandPanelChunk,
    "LocalHostPopover" | "McpStatusPopover" | "ProviderUsagePopover"
  >
>(() => import("../ComposerCommandPanel"));

import { useUiAppearanceStore } from "../../../shared/state/uiAppearanceStore";
import { lazyParts } from "../../../ui/lazyPartsFactory";
import type * as UsageChunk from "./ComposerUsageContext";
import type { AcpUsageRequest } from "../../../domain/acp/acpUsage";
import type { ChatUsage } from "../acp/projection/chatUsage";
import "../../../styles/composer-context.css";

const UsageContext = lazyParts<typeof UsageChunk>(
  () => import("./ComposerUsageContext"),
);

export function ComposerContext({
  usage,
  usageRequest = null,
  visible = true,
}: {
  usage: ChatUsage | null;
  usageRequest?: AcpUsageRequest | null;
  visible?: boolean;
}) {
  const showContextUsage = useUiAppearanceStore(
    (s) => s.appearance.showContextUsage,
  );
  if (
    !showContextUsage ||
    (!usageRequest &&
      (!usage ||
        !Number.isSafeInteger(usage.contextWindow) ||
        usage.contextWindow! <= 0))
  )
    return null;
  return (
    <div className="composer__context-slot">
      {visible && (
        <UsageContext
          part="default"
          usage={usage}
          usageRequest={usageRequest}
        />
      )}
    </div>
  );
}

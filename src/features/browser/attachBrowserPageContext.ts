import {
  dispatchAttachChatContext,
  readActiveTabId,
} from "../../app/workbenchReads";
import { pinnedAgentChatOwner } from "../../shared/state/agentChatOwner";
import { parseBrowserPageContext } from "../../domain/attachedContext";
import type { ChatOwnershipIntent } from "../../domain/chatOwnership";
import {
  browserStatus,
  browserPageContext,
} from "../../ports/nativeBrowserPort";

const STALE_CONTEXT = "Browser page or focused chat changed; try again.";

export async function attachBrowserPageContext(
  tabId: string,
  focusedChatId: string | null,
  intent: ChatOwnershipIntent,
) {
  const tabChanged = () => readActiveTabId() !== tabId;
  const before = await browserStatus(tabId);
  if (tabChanged()) throw new Error(STALE_CONTEXT);
  if (before.loading || before.error || !before.url)
    throw new Error("Browser page unavailable; try again.");
  const captured = parseBrowserPageContext(
    await browserPageContext(tabId, before.revision),
  );
  if (tabChanged()) throw new Error(STALE_CONTEXT);
  const current = await browserStatus(tabId);
  if (
    !captured ||
    captured.tabId !== tabId ||
    current.loading ||
    current.error ||
    current.url !== before.url ||
    current.revision !== before.revision ||
    tabChanged() ||
    pinnedAgentChatOwner() !== focusedChatId
  )
    throw new Error(STALE_CONTEXT);
  if (!dispatchAttachChatContext(intent, captured)) {
    throw new Error("Could not attach the page to the focused chat.");
  }
}

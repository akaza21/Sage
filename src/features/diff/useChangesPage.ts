import { useCallback, useState, useSyncExternalStore } from "react";
import { acpProjectionStoreFor } from "../../app/acpProjectionRegistry";
import type { AcpChatPage } from "../../domain/acpProjection";

const noopSubscribe = () => () => {};
const nullSnapshot = () => null;

export function useChangesPage(
  suppliedPage: AcpChatPage | null,
  storeChatId: string | null,
) {
  const [heldSuppliedPage, setHeldSuppliedPage] = useState<AcpChatPage | null>(
    () => suppliedPage,
  );
  const subscribe = useCallback(
    (onChange: () => void) =>
      storeChatId
        ? acpProjectionStoreFor(storeChatId).subscribe(onChange)
        : noopSubscribe(),
    [storeChatId],
  );
  const getSnapshot = useCallback(
    () =>
      storeChatId
        ? acpProjectionStoreFor(storeChatId).getState().page
        : nullSnapshot(),
    [storeChatId],
  );
  const storePage = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);

  const refresh = () => {
    if (suppliedPage !== null) setHeldSuppliedPage(suppliedPage);
  };

  return {
    page: suppliedPage !== null ? heldSuppliedPage : storePage,
    refresh,
  };
}

import { useEffect, useState } from "react";
import { acpProjectionStoreFor } from "../../app/acpProjectionRegistry";
import type { AcpChatPage } from "../../domain/acpProjection";

export function useChangesPage(
  suppliedPage: AcpChatPage | null,
  storeChatId: string | null,
) {
  const [heldSuppliedPage, setHeldSuppliedPage] = useState<AcpChatPage | null>(
    () => suppliedPage,
  );
  const [storePage, setStorePage] = useState<AcpChatPage | null>(() =>
    storeChatId ? acpProjectionStoreFor(storeChatId).getState().page : null,
  );
  useEffect(() => {
    if (!storeChatId) {
      setStorePage(null);
      return;
    }
    const store = acpProjectionStoreFor(storeChatId);
    setStorePage(store.getState().page);
    return store.subscribe((state) => {
      setStorePage((prev) => (prev === state.page ? prev : state.page));
    });
  }, [storeChatId]);

  const refresh = () => {
    if (suppliedPage !== null) setHeldSuppliedPage(suppliedPage);
    else if (storeChatId)
      setStorePage(acpProjectionStoreFor(storeChatId).getState().page);
  };

  return {
    page: suppliedPage !== null ? heldSuppliedPage : storePage,
    refresh,
  };
}

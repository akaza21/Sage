import { useStore } from "zustand";
import { acpProjectionStoreFor } from "../../../app/acp/acpProjectionRegistry";
import { useHarnessSlice } from "../../harness";
import type { HarnessBrand } from "../../../domain/harness";

/**
 * Resolves the curated brand token for the active chat's bound harness,
 * falling back to the selected draft harness before a session exists.
 */
export function useActiveHarnessBrand(
  chatId: string | null | undefined,
): HarnessBrand | undefined {
  const page = useStore(
    acpProjectionStoreFor(chatId ?? null),
    (state) => state.page,
  );
  const harnesses = useHarnessSlice((state) => state.harnesses);
  const selectedHarnessId = useHarnessSlice((state) => state.selectedHarnessId);
  const activeBindingId = page?.sessions.find(
    (session) => session.id === page.currentSessionId,
  )?.bindingId;
  return (
    (activeBindingId
      ? harnesses.find((harness) => harness.bindingId === activeBindingId)
          ?.brand
      : undefined) ??
    harnesses.find((harness) => harness.id === selectedHarnessId)?.brand ??
    undefined
  );
}

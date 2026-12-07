import {
  currentAcpSession,
  useAcpPageSelect,
} from "../../../app/acp/acpPageSelectors";
import { useHarnessSlice } from "../../harness";
import type { HarnessBrand } from "../../../domain/harness";

/**
 * Resolves the curated brand token for the active chat's bound harness,
 * falling back to the selected draft harness before a session exists.
 */
export function useActiveHarnessBrand(
  chatId: string | null | undefined,
): HarnessBrand | undefined {
  const activeBindingId = useAcpPageSelect(
    chatId,
    (page) => currentAcpSession(page)?.bindingId,
  );
  const harnesses = useHarnessSlice((state) => state.harnesses);
  const selectedHarnessId = useHarnessSlice((state) => state.selectedHarnessId);

  return (
    (activeBindingId
      ? harnesses.find((harness) => harness.bindingId === activeBindingId)
          ?.brand
      : undefined) ??
    harnesses.find((harness) => harness.id === selectedHarnessId)?.brand ??
    undefined
  );
}

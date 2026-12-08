import {
  useHarnesses,
  useSelectedHarnessId,
} from "../../../app/workbenchReads";
import {
  currentAcpSession,
  useAcpPageSelect,
} from "../acp/state/acpPageSelectors";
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
  const harnesses = useHarnesses();
  const selectedHarnessId = useSelectedHarnessId();

  return (
    (activeBindingId
      ? harnesses.find((harness) => harness.bindingId === activeBindingId)
          ?.brand
      : undefined) ??
    harnesses.find((harness) => harness.id === selectedHarnessId)?.brand ??
    undefined
  );
}

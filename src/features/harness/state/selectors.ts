import { useWorkbenchStore } from "../../../app/store";
import { callAction, readField } from "../../../app/workbenchReads";
import type { HarnessDefinition } from "../../../domain/harness";

export const useSelectedModelId = /*#__PURE__*/ readField("selectedModelId");

export function useCanCancelHarnessSignIn(
  bindingId: string | null | undefined,
  menuItem: boolean,
): boolean {
  return useWorkbenchStore(
    (state) =>
      menuItem &&
      Boolean(bindingId) &&
      state.pendingHarnessSignIn?.bindingId === bindingId,
  );
}

export function useHarnessRefreshRequirement(
  harness: HarnessDefinition,
  check: boolean,
): string | null {
  return useWorkbenchStore((state) => {
    if (!check || harness.installState !== "available") {
      return null;
    }
    if (!harness.accountModelDiscovery || !harness.bindingId) {
      return null;
    }
    if (!state.project || state.projectTransitioning) {
      return "Open a workspace first.";
    }
    if (state.selectedHarnessId !== harness.id) {
      return `Select ${harness.name} to check sign-in.`;
    }
    if (
      state.harnessDiscoveryPhase === "checking" ||
      state.pendingHarnessSignIn
    ) {
      return "Harness is busy.";
    }
    return null;
  });
}

export const dispatchSignInHarnessWith =
  /*#__PURE__*/ callAction("signInHarnessWith");
export const dispatchLogoutHarness = /*#__PURE__*/ callAction("logoutHarness");

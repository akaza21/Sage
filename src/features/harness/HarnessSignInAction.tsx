import { useState, useSyncExternalStore } from "react";
import { getHarnessSlice, useHarnessSlice } from "./state/selectors";
import type { HarnessDefinition } from "../../domain/harness";
import {
  harnessSignInChecking,
  refreshHarnessSignIn,
  startHarnessSignIn,
  subscribeHarnessSignInChecking,
} from "./harnessSignIn";
import { signInProvider } from "./harnessSignInProvider";

/**
 * A menu item is the harness's one sign-in row: Sage rechecks the account on
 * window focus and after a sign-in, so the row shows that check inline
 * instead of offering a second Check row. `check` is the chat recovery's
 * explicit read after a refused turn.
 */
export function HarnessLoginAction({
  harness,
  menuItem = false,
  check = false,
}: {
  harness: HarnessDefinition;
  menuItem?: boolean;
  check?: boolean;
}) {
  const [wait, setWait] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const checkRequirement = useHarnessSlice(() =>
    check ? signInProvider(harness.id)?.refreshRequirement : null,
  );
  const canCancel = useHarnessSlice(
    (state) =>
      menuItem && state.pendingHarnessSignIn?.bindingId === harness.bindingId,
  );
  // A background read keeps the row focusable, so focus stays in the menu.
  const checking =
    useSyncExternalStore(
      subscribeHarnessSignInChecking,
      () => menuItem && harnessSignInChecking(harness.id),
    ) && !canCancel;
  const actionLabel = canCancel
    ? "Cancel sign-in"
    : wait === 1 && !check
      ? "Signing in…"
      : wait === 1 || checking
        ? "Checking…"
        : check
          ? "Check sign-in"
          : "Sign in";
  return (
    <>
      <button
        type="button"
        role={menuItem ? "menuitem" : undefined}
        className={menuItem ? "menu-item" : "button button--compact"}
        aria-label={
          canCancel
            ? `Cancel sign-in to ${harness.name}`
            : check
              ? "Check sign-in"
              : `Sign in to ${harness.name}`
        }
        aria-disabled={checking || undefined}
        disabled={!!checkRequirement || wait === (canCancel ? 2 : 1)}
        onClick={() => {
          if (checking) return;
          setError(null);
          setWait(canCancel ? 2 : 1);
          const work = canCancel
            ? getHarnessSlice().cancelHarnessSignIn()
            : check
              ? refreshHarnessSignIn(harness.id).then((s) => {
                  if (s !== "signedIn" && s !== "signedOut") throw new Error(s);
                  if (s === "signedOut")
                    setError(`${harness.name} is still signed out.`);
                })
              : startHarnessSignIn(harness.id);
          void work
            .catch(() =>
              setError(
                canCancel
                  ? "Could not cancel sign-in. Try again."
                  : `Could not ${check ? "check" : "start"} sign-in. ${harness.signIn?.command ? `Run ${harness.signIn.command} in a terminal.` : "Try again."}`,
              ),
            )
            .finally(() => setWait(0));
        }}
      >
        {menuItem && <span>{harness.name}</span>}
        <span>{actionLabel}</span>
      </button>
      {checkRequirement && <span>{checkRequirement}</span>}
      {error && <span role="alert">{error}</span>}
    </>
  );
}

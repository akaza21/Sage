import type { RefObject } from "react";
import { MenuPopover } from "../../ui/MenuPopover";
import { useId, useRef, useState, type ReactNode } from "react";
import { useHarnessSignIn } from "./ComposerHarnessMenuExtras";
import { HarnessLoginAction } from "./HarnessSignInAction";
import { harnessesNeedingSignIn } from "./harnessSignIn";

export {
  HarnessTurnFailureDetails as default,
  SignInRequiredMessage,
} from "./HarnessTurnRecovery";
export { ComposerHarnessMenuExtras } from "./ComposerHarnessMenuExtras";
export { AgentHarnessPanel } from "./AgentHarnessPanel";
export { HarnessSignInRecovery } from "./HarnessSignInRecovery";

/** With `onShowHarnesses` this is the Agent rail's harness button: a green
 *  dot when no checked harness needs sign-in, amber with the sign-in menu
 *  when one does. */
export function HarnessAccountMenu({
  avatar,
  onShowHarnesses,
}: {
  avatar: ReactNode;
  onShowHarnesses?: () => void;
}) {
  useHarnessSignIn(true);
  const needsSignIn = harnessesNeedingSignIn();
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuId = useId();
  const missing = needsSignIn.length > 0;
  if (!missing && open) setOpen(false);
  return (
    <>
      <button
        ref={missing ? triggerRef : undefined}
        type="button"
        className="account-avatar harness-account"
        aria-label={
          missing ? "Account: sign-in needed" : "Harnesses: signed in"
        }
        onClick={() => (missing ? setOpen((v) => !v) : onShowHarnesses?.())}
        aria-haspopup={missing ? "menu" : undefined}
        aria-expanded={missing ? open : undefined}
        aria-controls={missing && open ? menuId : undefined}
        onKeyDown={
          missing
            ? (e) =>
                (e.key === "ArrowDown" || e.key === "ArrowUp") &&
                (e.preventDefault(), setOpen(true))
            : undefined
        }
      >
        <span aria-hidden={missing || undefined}>{avatar}</span>
        <span
          className={`harness-account__attention${missing ? "" : " harness-account__attention--ok"}`}
          role={missing ? "img" : undefined}
          aria-label={missing ? "Harness sign-in needs attention" : undefined}
        />
      </button>
      {missing && open ? (
        <HarnessSignInMenu
          menuId={menuId}
          triggerRef={triggerRef}
          onDismiss={() => setOpen(false)}
        >
          {needsSignIn.map((harness) => (
            <div key={harness.id} role="none">
              <HarnessLoginAction harness={harness} menuItem />
            </div>
          ))}
        </HarnessSignInMenu>
      ) : null}
    </>
  );
}

function HarnessSignInMenu({
  menuId,
  triggerRef,
  children,
  onDismiss,
}: {
  menuId: string;
  triggerRef: RefObject<HTMLButtonElement | null>;
  children: ReactNode;
  onDismiss: () => void;
}) {
  return (
    <MenuPopover
      id={menuId}
      open
      triggerRef={triggerRef}
      ariaLabel="Harness sign-in"
      placement="above-start"
      initialFocus="first"
      className="harness-account__menu"
      onDismiss={onDismiss}
    >
      {children}
    </MenuPopover>
  );
}

import {
  useEffect,
  useId,
  useRef,
  useState,
  type KeyboardEvent,
  type RefObject,
} from "react";
import {
  grantChatAccess,
  PERMISSIVE_ACCESS as PERMISSIVE,
  prepareChatAccess,
} from "../state/sessionAccessActions";
import { flattenChoices } from "../../../domain/acp/acpSessionConfigControls";
import type {
  SessionAccessMode,
  SessionAccessModeCapability,
} from "../../../domain/sessionAccessMode";
import { SESSION_ACCESS_MODE_SCOPE } from "../../../domain/sessionAccessMode";
import { capitalizeLabel } from "../../../domain/text";
import { Check, ChevronRight } from "../../../ui/leanIcons";
import { Brain } from "../../../ui/leanIconNodesLazy";
import { MenuPopover } from "../../../ui/MenuPopover";
import { ModalDialog } from "../../../ui/ModalDialog";
import { CHAT_ACCESS_ICONS as ICONS } from "./chatAccessIcons";
import {
  chooseAccess,
  CONFIRMED_ACCESS as CONFIRMED,
} from "./chatAccessChoice";
import type { ComposerEffortMenuProps } from "../composer/chatComposerRegionProps";

const FULL_ACCESS: SessionAccessMode = "fullAccess";

const WARNING: Partial<Record<SessionAccessMode, string>> = {
  fullAccess:
    "The agent can change or delete files and run commands without asking, with no filesystem sandbox.",
};

export default function ComposerAccessMenu({
  id,
  triggerRef,
  candidates,
  effective,
  sessionId,
  harnessName,
  confirmation: confirm,
  onDraft,
  onDismiss,
}: {
  id: string;
  triggerRef: RefObject<HTMLButtonElement | null>;
  candidates: readonly SessionAccessModeCapability[];
  effective: SessionAccessMode | null;
  sessionId?: string;
  harnessName: string;
  confirmation?: SessionAccessMode | null;
  onDraft?: (mode: SessionAccessMode) => void;
  onDismiss: () => void;
}) {
  const [confirmation, setConfirmation] =
    useState<SessionAccessModeCapability | null>(
      () => candidates.find((candidate) => candidate.id === confirm) ?? null,
    );
  const [token, setToken] = useState<string | null>(null);
  const [closing, setClosing] = useState(false);
  const permissive =
    confirmation !== null && PERMISSIVE.includes(confirmation.id)
      ? confirmation.id
      : null;
  useEffect(() => {
    if (!closing) return;
    onDismiss();
    triggerRef.current?.focus();
  }, [closing, onDismiss, triggerRef]);
  // The native side issues a single-use token, bound to this chat and mode,
  // when the dialog opens; only the confirm below spends it, so a stale or
  // replayed command cannot skip the confirmation.
  useEffect(() => {
    if (!permissive || !sessionId) return;
    let live = true;
    void prepareChatAccess(sessionId, permissive).then((issued) => {
      if (!live) return;
      if (issued) setToken(issued);
      else setClosing(true);
    });
    return () => {
      live = false;
    };
  }, [permissive, sessionId]);
  const close = () => setClosing(true);
  const choose = (mode: SessionAccessMode) =>
    chooseAccess({ sessionId, onDraft }, mode);
  const selectable = !!sessionId || !!onDraft;
  if (closing) return null;
  if (confirmation && !candidates.includes(confirmation)) setConfirmation(null);
  if (confirmation && selectable && candidates.includes(confirmation)) {
    const warning = WARNING[confirmation.id];
    return (
      <ModalDialog
        className="dialog--scrim"
        labelledBy={id + "-confirm"}
        onDismiss={close}
      >
        <h2 id={id + "-confirm"}>
          {permissive
            ? `Allow ${confirmation.label.toLowerCase()} in this chat?`
            : `Switch to ${confirmation.label}?`}
        </h2>
        <div className="dialog-body">
          <p>{warning ?? confirmation.description}</p>
          <p>
            {permissive
              ? "Other chats and new chats keep their own access. "
              : null}
            {SESSION_ACCESS_MODE_SCOPE}
          </p>
        </div>
        <div className="dirty-dialog__actions">
          <button autoFocus className="button" type="button" onClick={close}>
            Cancel
          </button>
          <button
            className="button button--primary"
            type="button"
            disabled={permissive !== null && !!sessionId && token === null}
            onClick={() => {
              // A drafted permissive mode is confirmed natively once its
              // session has started, before the first prompt.
              if (!permissive || !sessionId) choose(confirmation.id);
              else if (token)
                void grantChatAccess(sessionId, permissive, token);
              close();
            }}
          >
            {permissive
              ? `Allow ${confirmation.label.toLowerCase()}`
              : "Switch access"}
          </button>
        </div>
      </ModalDialog>
    );
  }
  return (
    <MenuPopover
      id={id}
      open
      triggerRef={triggerRef}
      ariaLabel="Access mode"
      ariaDescribedBy={id + "-heading"}
      className="composer__popover composer-access-menu"
      initialFocus="selected"
      focusKey={
        effective + ":" + candidates.map((candidate) => candidate.id).join()
      }
      restoreFocusOnTab
      onDismiss={onDismiss}
      gap={8}
    >
      <p
        id={id + "-heading"}
        className="composer-access-menu__heading"
        aria-hidden="true"
      >
        {sessionId || onDraft
          ? `How should ${harnessName} actions be approved?`
          : "This chat's access can change once its session starts. Defaults for new chats are in Settings."}
      </p>
      {candidates.map((candidate) => {
        const Icon = ICONS[candidate.id];
        return (
          <button
            key={candidate.id}
            type="button"
            role="menuitemradio"
            className={`menu-item composer-access-menu__option${candidate.id === FULL_ACCESS ? " composer-access-menu__option--full" : ""}`}
            aria-label={candidate.label}
            aria-checked={candidate.id === effective}
            aria-disabled={!selectable}
            data-option-id={candidate.id}
            aria-describedby={id + "-" + candidate.id}
            tabIndex={-1}
            onClick={() => {
              if (!selectable) return;
              if (effective === candidate.id) close();
              else if (CONFIRMED.includes(candidate.id))
                setConfirmation(candidate);
              else {
                choose(candidate.id);
                close();
              }
            }}
          >
            <Icon size={14} aria-hidden="true" />
            <span>{candidate.label}</span>
            {candidate.id === effective ? (
              <Check size={14} aria-hidden="true" />
            ) : null}
            <span
              id={id + "-" + candidate.id}
              className="composer-access-menu__description"
            >
              {candidate.description}
            </span>
          </button>
        );
      })}
    </MenuPopover>
  );
}

/**
 * The non-unified model popover's "Thinking effort" row and submenu.
 */
export function ComposerEffortMenu({
  option,
  disabled,
  pending,
  onSetOption,
}: ComposerEffortMenuProps) {
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuId = useId();
  const levels = flattenChoices(option);
  const current = levels.find((l) => l.value === option.currentValue);
  if (!current) return null;
  const blocked = disabled || pending;
  const close = () => (setOpen(false), triggerRef.current?.focus());
  const stop = (e: KeyboardEvent, k: string, fn: () => void) =>
    e.key === k && (e.preventDefault(), e.stopPropagation(), fn());
  return (
    <div className="composer-effort">
      <button
        ref={triggerRef}
        type="button"
        className="composer-effort__trigger"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? menuId : undefined}
        aria-disabled={blocked}
        onClick={() => !blocked && setOpen(!open)}
        onKeyDown={(e) =>
          !blocked && stop(e, "ArrowRight", () => setOpen(true))
        }
      >
        <Brain size={14} aria-hidden="true" />
        <span>Thinking effort</span>
        <span className="composer-effort__level">
          {capitalizeLabel(current.name)}
        </span>
        <ChevronRight size={14} aria-hidden="true" />
      </button>
      <MenuPopover
        id={menuId}
        open={open}
        ariaLabel="Thinking effort"
        className="composer-effort__menu"
        initialFocus="selected"
        portalTarget="closest-popover"
        triggerRef={triggerRef}
        onDismiss={(r) => (r === "escape" ? close() : setOpen(false))}
      >
        <div onKeyDown={(e) => stop(e, "ArrowLeft", close)}>
          {levels.map((l) => {
            const checked = l.value === option.currentValue;
            return (
              <button
                key={l.value}
                type="button"
                role="menuitemradio"
                aria-checked={checked}
                className="menu-item composer-effort__item"
                onClick={() => (
                  !blocked &&
                    !checked &&
                    void onSetOption(option.id, { value: l.value }),
                  close()
                )}
              >
                <span>{capitalizeLabel(l.name)}</span>
                {l.value === option.defaultValue && (
                  <span className="menu-description">Default</span>
                )}
                {checked && <Check size={14} aria-hidden="true" />}
              </button>
            );
          })}
        </div>
      </MenuPopover>
    </div>
  );
}

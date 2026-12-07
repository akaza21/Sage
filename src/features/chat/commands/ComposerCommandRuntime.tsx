import { acpProjectionStoreFor } from "../../../app/acp/acpProjectionRegistry";
import {
  insertSlashCommand,
  pickComposerSlashCommand,
  takeComposerSlashPick,
} from "./insertSlashCommand";
import {
  liveOwnerKey,
  useSessionCommands,
  type SessionCommandsLoad,
} from "./useSessionCommands";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type RefObject,
  type ReactNode,
} from "react";
import "../../../styles/composer-slash.css";
import { isImeComposing } from "../../../ui/imeComposition";
import { useOwnedFieldAttributes } from "../../../ui/ownedFieldAttributes";
import type { SuggestionKeyEvent } from "../../../ui/textFieldSuggestionNavigation";
import { ComposerTerminalCatch } from "./ComposerTerminalCatch";
import type * as MenuChunk from "./ComposerSlashMenu";
import type * as PanelChunk from "./ComposerCommandPanel";
import { lazyParts } from "../../../ui/lazyPartsFactory";
import type { AcpCommandPanel } from "../../../domain/acp/acpCommand";
import {
  pendingSlashCommandHint,
  slashCommandName,
  slashCommandQuery,
  type PickedSlashCommand,
} from "./insertSlashCommand";
import { setPickedCommand } from "./slashCommandTurn";
import { useDraftCommands } from "../home/draftCommands";
import { useWorkbenchStore } from "../../../app/store";
import type { AvailableAcpCommand } from "../../../services/acpCommandsDesktop";

// Menus and typed sends share one lazy catalog entry and transport.
// eslint-disable-next-line react-refresh/only-export-components -- the chunk's command action, shared by its parts
export { slashCommandTurn, parseSlashCommand } from "./slashCommandTurn";
// For the facade's first-send hold.
// eslint-disable-next-line react-refresh/only-export-components -- the chunk's command port and picks
export { acpCommandsDesktop } from "../../../services/acpCommandsDesktop";
// eslint-disable-next-line react-refresh/only-export-components -- the first send checks a draft pick against it
export { readDraftCommands } from "../home/draftCommands";
// eslint-disable-next-line react-refresh/only-export-components -- see above
export { setPickedCommand };
// The new-chat draft's built-in rows insert through it, for Undo.
// eslint-disable-next-line react-refresh/only-export-components -- see above
export { insertSlashCommand };

const MenuPart = lazyParts<typeof MenuChunk>(
  () => import("./ComposerSlashMenu"),
);
const PanelPart = lazyParts<typeof PanelChunk>(
  () => import("./ComposerCommandPanel"),
);

const plainEnter = (e: SuggestionKeyEvent) =>
  e.key === "Enter" &&
  !(e.shiftKey || e.altKey || e.ctrlKey || e.metaKey || isImeComposing(e));

const CARET_EVENTS = ["input", "change", "select", "keyup", "mouseup"] as const;

export function ComposerSlashController({
  fieldRef,
  boundChatId,
  draft,
  disabled,
  fieldId,
  onTextChange,
  readyRef,
  text,
}: {
  fieldRef: RefObject<HTMLTextAreaElement | null>;
  boundChatId?: string;
  /** The new-chat draft: its harness's last reported commands, no session. */
  draft?: boolean;
  disabled: boolean;
  fieldId: string;
  onTextChange: (text: string) => void;
  readyRef: RefObject<boolean>;
  text: string;
}) {
  const keyHandlerRef = useRef<((event: SuggestionKeyEvent) => boolean) | null>(
    null,
  );
  const coldPage =
    !draft && boundChatId
      ? acpProjectionStoreFor(boundChatId).getState().page
      : null;
  const cold = !!coldPage?.turns.length && !liveOwnerKey(coldPage);
  const draftRows = useNewChatDraftCommands(
    !!draft,
    cold
      ? ((
          coldPage.sessions.find((s) => s.id === coldPage.currentSessionId) ??
          coldPage.sessions.at(-1)
        )?.bindingId ?? "")
      : null,
  );
  const anchorRef = useRef<HTMLElement | null>(null);
  const [scope, setScope] = useState(boundChatId);
  const [dismissed, setDismissed] = useState(false);
  const [focused, setFocused] = useState(false);
  const [caret, setCaret] = useState<number | null>(null);
  const [activeOptionId, setActiveOptionId] = useState<string | null>(null);
  const [picked, setPicked] = useState<PickedSlashCommand | null>(null);
  const [panel, setPanel] = useState<AcpCommandPanel | null>(null);
  const [status, setStatus] = useState("");
  const [terminalStatus, setTerminalStatus] = useState("");
  const [mounted, setMounted] = useState(false);
  const [failed, setFailed] = useState(false);
  if (scope !== boundChatId) {
    setScope(boundChatId);
    setDismissed(false);
    setPicked(null);
    setPanel(null);
  }
  const query = slashCommandQuery(text, caret);
  if (query === null) {
    if (dismissed) setDismissed(false);
    if (failed) setFailed(false);
  }
  if (!text && picked) setPicked(null);
  const open = query !== null && !dismissed && !failed && focused && !disabled;
  const shown = open && mounted;
  const listboxId = `${fieldId}-commands`;
  const hint = pendingSlashCommandHint(text, picked);
  const hintId = `${fieldId}-command-hint`;
  const dismiss = useCallback(() => setDismissed(true), []);
  const pick = useCallback(
    (command: PickedSlashCommand) => {
      const field = fieldRef.current;
      const panelKind = command.panel;
      if (panelKind) setPanel(panelKind);
      else setPicked(command);
      if (field) insertSlashCommand(field, panelKind ? null : command.name);
      else onTextChange(panelKind ? "" : `/${command.name} `);
    },
    [fieldRef, onTextChange],
  );
  // The send route reads the pick while the prompt still names it.
  const pickedName =
    picked && slashCommandName(text) === picked.name ? picked.name : null;
  useLayoutEffect(() => {
    if (!boundChatId) return;
    setPickedCommand(boundChatId, pickedName);
    return () => setPickedCommand(boundChatId, null);
  }, [boundChatId, pickedName]);
  const openRef = useRef(open);
  useLayoutEffect(() => {
    openRef.current = open;
  });
  useEffect(() => {
    const field = fieldRef.current;
    if (!field) return;
    // The list opens above the whole composer, at its full width.
    anchorRef.current =
      field.closest<HTMLElement>(".chat-dock-shell") ?? field.parentElement;
    const track = () => setCaret(field.selectionStart);
    const focus = () => setFocused(true);
    const blur = () => {
      setFocused(false);
      setDismissed(false);
      setFailed(false);
    };
    // Runs on the field before the composer's delegated handler, so a key
    // the open menu takes never sends or reaches the composer.
    const keyDown = (event: KeyboardEvent) => {
      if (!openRef.current) return;
      const handler = keyHandlerRef.current;
      const taken = handler
        ? handler(event)
        : // Before the list renders, Enter must not send a half-typed name.
          plainEnter(event) && (event.preventDefault(), true);
      if (taken) event.stopPropagation();
    };
    if (document.activeElement === field) {
      focus();
      track();
    }
    const m = (on: boolean) => {
      const fn = on ? "addEventListener" : "removeEventListener";
      for (const n of CARET_EVENTS) field[fn](n, track);
      field[fn]("focus", focus);
      field[fn]("blur", blur);
      field[fn]("keydown", keyDown as EventListener);
    };
    m(true);
    readyRef.current = true;
    return () => {
      readyRef.current = false;
      m(false);
    };
  }, [fieldRef, readyRef]);
  useEffect(() => {
    const field = fieldRef.current;
    if (!field || disabled) return;
    const adoptPick = () => {
      const command = takeComposerSlashPick(field);
      if (command) setPicked(command);
    };
    adoptPick();
    field.addEventListener("sage-command-picked", adoptPick);
    return () => field.removeEventListener("sage-command-picked", adoptPick);
  }, [disabled, fieldRef]);
  // Only while the caret is in the command name: the rest of the time the
  // field's other owners (such as the `@` picker) keep these attributes,
  // and the composer's own aria-expanded="false" comes back.
  useOwnedFieldAttributes(fieldRef, query !== null, () => ({
    "aria-autocomplete": "list",
    "aria-expanded": String(shown),
    "aria-controls": shown ? listboxId : null,
    "aria-activedescendant": shown && activeOptionId ? activeOptionId : null,
  }));
  // The composer renders its own description list; this keeps the hint in
  // it after every render.
  useLayoutEffect(() => {
    const field = fieldRef.current;
    if (!field) return;
    const described = (field.getAttribute("aria-describedby") ?? "")
      .split(" ")
      .filter((id) => id && id !== hintId);
    if (hint) described.push(hintId);
    const next = described.join(" ");
    if (next) field.setAttribute("aria-describedby", next);
    else field.removeAttribute("aria-describedby");
  });
  return (
    <>
      <ComposerCommandHint hint={hint} hintId={hintId} text={text} />
      {open ? (
        <MenuPart
          part="ComposerSlashMenu"
          catalog={ComposerCommandCatalog}
          anchorRef={anchorRef}
          boundChatId={boundChatId}
          draftCommands={
            draft || (cold && draftRows.length) ? draftRows : undefined
          }
          keyHandlerRef={keyHandlerRef}
          listboxId={listboxId}
          onActiveOptionChange={setActiveOptionId}
          onStatusChange={setStatus}
          onDismiss={dismiss}
          onLoadFailed={() => setFailed(true)}
          onMountedChange={setMounted}
          onPick={pick}
          query={query}
        />
      ) : null}
      {panel ? (
        <PanelPart
          part="ComposerCommandPanel"
          kind={panel}
          boundChatId={boundChatId}
          fieldRef={fieldRef}
          onClose={() => setPanel(null)}
        />
      ) : null}
      {boundChatId ? (
        // Keyed by chat: a field reused for another chat starts its own choice.
        <ComposerTerminalCatch
          key={boundChatId}
          chatId={boundChatId}
          fieldRef={fieldRef}
          onAnnounce={setTerminalStatus}
          text={text}
        />
      ) : null}
      {/* Mounted with the usable field, ahead of the menu and any caught
          command, so its first announcement is not lost. */}
      {disabled ? null : (
        <span className="sr-only" role="status" aria-live="polite">
          {open ? status : terminalStatus}
        </span>
      )}
    </>
  );
}

function useNewChatDraftCommands(
  on: boolean,
  coldBinding: string | null = null,
) {
  const cold = coldBinding !== null;
  const harnessId = useWorkbenchStore((s) =>
    on
      ? s.newChatDraft?.harnessId
      : cold
        ? coldBinding
          ? s.harnesses.find((h) => h.bindingId === coldBinding)?.id
          : s.selectedHarnessId
        : undefined,
  );
  const projectId = useWorkbenchStore((s) =>
    on ? s.newChatDraft?.projectId : cold ? s.project?.id : null,
  );
  return useDraftCommands(harnessId ?? undefined, projectId ?? null);
}

/** The draft's + menu rows, read in this chunk with the rest of the catalog. */
export function DraftCommandCatalog({
  children,
}: {
  children: (rows: AvailableAcpCommand[]) => ReactNode;
}) {
  return children(useNewChatDraftCommands(true));
}

export function ComposerCommandCatalog({
  boundChatId,
  children,
}: {
  boundChatId?: string;
  children: (
    load: SessionCommandsLoad | null,
    insertCommand: typeof pickComposerSlashCommand,
  ) => ReactNode;
}) {
  return children(useSessionCommands(boundChatId), pickComposerSlashCommand);
}

function ComposerCommandHint({
  hint,
  hintId,
  text,
}: {
  hint: string | null;
  hintId: string;
  text: string;
}) {
  return hint ? (
    <>
      <div className="composer__command-hint" aria-hidden="true">
        <span className="composer__command-hint-typed">{text}</span>
        {hint}
      </div>
      <span className="sr-only" id={hintId}>
        {`${text.trim()} expects ${hint}`}
      </span>
    </>
  ) : null;
}

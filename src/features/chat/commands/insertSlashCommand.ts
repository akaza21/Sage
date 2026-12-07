import type { AcpCommandPanel } from "../../../domain/acp/acpCommand";
// Goes through the editing commands so Undo restores what was typed.
export function insertSlashCommand(
  field: HTMLTextAreaElement,
  name: string | null,
  input = "",
) {
  const token = slashTokenEnd(field.value);
  const end = field.value.startsWith("/")
    ? token < field.value.length
      ? token + 1
      : token
    : 0;
  // A null name (a panel command) leaves nothing behind.
  const replacement =
    name === null
      ? ""
      : `/${name}${end ? field.value.charAt(token) || " " : " "}${input}${input && end < field.value.length ? " " : ""}`;
  field.focus();
  field.setSelectionRange(0, end);
  const inserted =
    typeof document.execCommand === "function" &&
    document.execCommand(
      replacement ? "insertText" : "delete",
      false,
      replacement,
    );
  if (!inserted) {
    field.setRangeText(replacement, 0, end, "end");
    field.dispatchEvent(new Event("input", { bubbles: true }));
  }
}

// A pending pick lives on its own textarea until the lazily loaded slash
// controller adopts it. One bounded descriptor; no global listener or cache.
export function pickComposerSlashCommand(
  field: HTMLTextAreaElement,
  command: { name: string; inputHint: string | null },
  input: string,
) {
  field.setAttribute(
    "data-sage-command-pick",
    JSON.stringify({ name: command.name, inputHint: command.inputHint }),
  );
  insertSlashCommand(field, command.name, input);
  field.dispatchEvent(new Event("sage-command-picked"));
}

export function takeComposerSlashPick(field: HTMLTextAreaElement) {
  const pick = field.getAttribute("data-sage-command-pick");
  field.removeAttribute("data-sage-command-pick");
  return pick
    ? (JSON.parse(pick) as { name: string; inputHint: string | null })
    : null;
}

// claude-agent-acp turns a first text block starting with `/name` into a
// Claude Code slash command.

function slashTokenEnd(text: string): number {
  const space = text.search(/\s/u);
  return space < 0 ? text.length : space;
}

// A null caret means the end.
export function slashCommandQuery(
  text: string,
  caret: number | null,
): string | null {
  if (!text.startsWith("/")) return null;
  const end = slashTokenEnd(text);
  const at = caret ?? text.length;
  return at >= 1 && at <= end ? text.slice(1, end) : null;
}

export interface PickedSlashCommand {
  name: string;
  inputHint: string | null;
  panel?: AcpCommandPanel;
}

export function slashCommandName(text: string): string | null {
  const match = /^\/([^\s/]+)(?:\s|$)/u.exec(text.trimStart());
  return match ? match[1]! : null;
}

export function pendingSlashCommandHint(
  text: string,
  picked: PickedSlashCommand | null,
): string | null {
  return picked?.inputHint && text === `/${picked.name} `
    ? picked.inputHint
    : null;
}

export type CaughtTerminalCommand = {
  input: string;
  name: string;
  command: string;
};
type TerminalCommandCatcher = (caught: CaughtTerminalCommand) => boolean;

// One mounted composer field per chat owns its caught command.
const catchers = new Map<string, TerminalCommandCatcher>();

export function registerTerminalCommandCatcher(
  chatId: string,
  catcher: TerminalCommandCatcher,
): () => void {
  catchers.set(chatId, catcher);
  return () => {
    if (catchers.get(chatId) === catcher) catchers.delete(chatId);
  };
}

/** The send path's hand-off: true when the chat's field took the command. */
export const catchTerminalCommand = (
  chatId: string,
  caught: CaughtTerminalCommand,
) => !!catchers.get(chatId)?.(caught);

const picks = new Map<string, string>();

export function setPickedCommand(chatId: string, name: string | null) {
  if (name) picks.set(chatId, name);
  else picks.delete(chatId);
}

export function pickedCommandFor(chatId: string): string | undefined {
  return picks.get(chatId);
}

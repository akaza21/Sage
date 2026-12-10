import type { AcpItem, ToolPresentation } from "../../../../domain/acp";
import { onHiddenReclaim } from "../../../../ui/useRetainedElement";

export interface ToolOutputSpillTarget {
  projectId: string;
  chatId: string;
  sessionId: string;
  itemId: string;
  digest: string;
  totalBytes: number;
  lines: number;
}

const expandedSpill = new Map<string, string>();
const spillListeners = new Set<() => void>();
const notifySpill = () => spillListeners.forEach((fn) => fn());

export const expandedSpillItemForChat = (chatId: string) =>
  expandedSpill.get(chatId) ?? null;

export function setExpandedSpillItem(
  chatId: string,
  itemId: string | null,
): void {
  if ((expandedSpill.get(chatId) ?? null) === itemId) return;
  expandedSpill.delete(chatId);
  if (itemId !== null) {
    expandedSpill.set(chatId, itemId);
    if (expandedSpill.size > 16)
      expandedSpill.delete(expandedSpill.keys().next().value!);
  }
  notifySpill();
}

export const subscribeExpandedSpill = (fn: () => void) => {
  spillListeners.add(fn);
  return () => spillListeners.delete(fn);
};

onHiddenReclaim(() => {
  if (expandedSpill.size) {
    expandedSpill.clear();
    notifySpill();
  }
});

export function commandRowText(summary: string): string {
  const wrapper =
    /^(?:&\s*)?("[^"]+"|'[^']+'|\S+)\s+(?:(?:-(?:noprofile|nologo|noninteractive|login)|-executionpolicy\s+\w+)\s+)*-(?:command|c|lc)\s+([\s\S]+)$/i.exec(
      summary,
    );
  if (!wrapper) return summary;
  const program = wrapper[1].replace(/^["']|["']$/g, "");
  if (
    !/(?:^|[\\/])(?:powershell|pwsh|bash|sh|zsh|dash)(?:\.exe)?$/i.test(
      program,
    ) &&
    program !== "[path]"
  )
    return summary;
  const command = wrapper[2].trim();
  return (command[0] === '"' || command[0] === "'") &&
    command.at(-1) === command[0]
    ? command.slice(1, -1)
    : command;
}

export const compactToolLabels: Partial<
  Record<ToolPresentation["kind"], string>
> = {
  execute: "Shell",
  read: "Read",
  edit: "Edit",
  delete: "Delete",
  move: "Move",
};

const LEGACY_TRUNCATED_PREFIX = "[output truncated] ";

function omittedNoteFor(truncated: boolean, b?: number, l?: number) {
  if (!truncated && !(b && b > 0) && !(l && l > 0)) return null;
  const sz =
    b && b > 0
      ? b >= 1_048_576
        ? `${(b / 1_048_576).toFixed(1)} MB`
        : b >= 1_024
          ? `${(b / 1_024).toFixed(1)} KB`
          : `${b} B`
      : "";
  const ln = l && l > 0 ? `${l.toLocaleString("en-US")} lines` : "";
  return sz || ln
    ? `⋯ ${sz && ln ? `${sz} / ${ln}` : sz || ln} omitted ⋯`
    : "⋯ Output truncated ⋯";
}

export function toolCommandContent(
  item: Extract<AcpItem, { kind: "toolCall" }>,
) {
  const { inputSummary, outputSummary, presentation } = item.payload;
  const execute = presentation.kind === "execute";
  const rawOutput = outputSummary ?? (execute ? presentation.outputTail : null);
  const legacy = rawOutput?.startsWith(LEGACY_TRUNCATED_PREFIX) === true;
  const outputHead = execute ? presentation.outputHead : undefined;
  const truncated = legacy || (execute && presentation.outputTruncated);
  const spill = execute ? presentation.outputSpill : undefined;
  return {
    commandLine: inputSummary?.trim()
      ? inputSummary
      : execute
        ? presentation.summary?.trim() || null
        : null,
    output: legacy
      ? rawOutput.slice(LEGACY_TRUNCATED_PREFIX.length)
      : rawOutput,
    outputHead,
    omittedNote: omittedNoteFor(
      truncated || Boolean(outputHead),
      execute ? presentation.outputOmittedBytes : undefined,
      execute ? presentation.outputOmittedLines : undefined,
    ),
    spillTarget: spill
      ? {
          projectId: item.projectId,
          chatId: item.chatId,
          sessionId: item.sessionId,
          itemId: item.id,
          ...spill,
        }
      : null,
  };
}

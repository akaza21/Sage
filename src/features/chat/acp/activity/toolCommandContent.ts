import type { AcpItem, ToolPresentation } from "../../../../domain/acp";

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
  };
}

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

export function toolCommandContent(
  item: Extract<AcpItem, { kind: "toolCall" }>,
) {
  const { inputSummary, outputSummary, presentation } = item.payload;
  const execute = presentation.kind === "execute";
  const rawOutput = outputSummary ?? (execute ? presentation.outputTail : null);
  const legacyPrefixed =
    rawOutput !== null && rawOutput.startsWith(LEGACY_TRUNCATED_PREFIX);
  const outputTruncated = execute
    ? presentation.outputTruncated || legacyPrefixed
    : legacyPrefixed;
  const output =
    legacyPrefixed && outputTruncated
      ? rawOutput.slice(LEGACY_TRUNCATED_PREFIX.length)
      : rawOutput;
  return {
    commandLine: inputSummary?.trim()
      ? inputSummary
      : execute
        ? presentation.summary?.trim() || null
        : null,
    output,
    outputHead: execute ? presentation.outputHead : undefined,
    outputTruncated,
    outputTotalBytes: execute ? presentation.outputTotalBytes : undefined,
    outputOmittedBytes: execute ? presentation.outputOmittedBytes : undefined,
    outputOmittedLines: execute ? presentation.outputOmittedLines : undefined,
    outputSpill: execute ? presentation.outputSpill : undefined,
  };
}

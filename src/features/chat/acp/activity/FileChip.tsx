import { WorkbenchFileKindIcon as FileKindIcon } from "../../../../shared/state/workbenchSlots";
import { CHAT_FILE_CHIP_NAME_CAP, chatFileChipCount } from "./FileChangeTotals";

export function ChatFileChip({
  path,
  rootLabel = null,
  additions = null,
  deletions = null,
}: {
  path: string;
  rootLabel?: string | null;
  additions?: number | null;
  deletions?: number | null;
}) {
  const name = chatFileChipBasename(path);
  if (!name) return null;
  const additionsLabel = chatFileChipCount("+", additions);
  const deletionsLabel = chatFileChipCount("-", deletions);
  return (
    <span className="chat-file-chip">
      <FileKindIcon path={path} size={14} />
      <span className="chat-file-chip__name">{name}</span>
      {rootLabel ? (
        <span className="chat-file-chip__root">{rootLabel}</span>
      ) : null}
      {additionsLabel ? (
        <span className="tab__count tab__count--add">{additionsLabel}</span>
      ) : null}
      {deletionsLabel ? (
        <span className="tab__count tab__count--del">{deletionsLabel}</span>
      ) : null}
    </span>
  );
}

export function chatFileChipBasename(relativePath: string): string | null {
  const trimmed = relativePath.trim();
  // eslint-disable-next-line no-control-regex -- rejects ASCII control characters in chip filenames
  if (!trimmed || /[\u0000-\u001f\u007f]/.test(trimmed)) return null;
  const parts = trimmed.split(/[\\/]/u).filter(Boolean);
  const base = parts[parts.length - 1];
  if (!base) return null;
  if (base.length <= CHAT_FILE_CHIP_NAME_CAP) return base;
  return `${base.slice(0, CHAT_FILE_CHIP_NAME_CAP - 1)}…`;
}

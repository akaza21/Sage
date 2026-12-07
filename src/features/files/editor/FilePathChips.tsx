import { ChevronRight } from "../../../ui/leanIcons";
import { FileKindIcon } from "../explorer/FileKindIcon";

export function FilePathChips({
  path,
  projectName,
  onSelectFolder,
}: {
  path: string;
  projectName?: string;
  onSelectFolder?: (folderRelativePath: string) => void;
}) {
  const parts =
    path && path.length <= 4096 ? path.split(/[\\/]/).filter(Boolean) : [];
  if (!parts.length)
    return <span className="file-breadcrumb__empty">{path}</span>;
  const entries: [string, string | null][] = parts.map((name, i) => [
    name,
    i === parts.length - 1 ? null : parts.slice(0, i + 1).join("/"),
  ]);
  const full: [string, string | null][] = projectName
    ? [[projectName, ""], ...entries]
    : entries;
  const head = full.slice(0, projectName ? 2 : 1);
  const segments =
    full.length <= 6
      ? full
      : [
          ...head,
          ["…", null] as [string, null],
          ...entries.slice(-(5 - head.length)),
        ];
  return (
    <nav className="file-breadcrumb" aria-label="File path">
      {segments.map(([label, folderPath], index) => {
        const last = index === segments.length - 1;
        return (
          <span className="file-breadcrumb__item" key={`${index}:${label}`}>
            {index > 0 && <ChevronRight size={12} aria-hidden="true" />}
            {last && <FileKindIcon path={path} size={14} />}
            {!last && folderPath !== null && onSelectFolder ? (
              <button
                className="file-breadcrumb__button"
                type="button"
                title={`Reveal ${folderPath || label} in Explorer`}
                onClick={() => onSelectFolder(folderPath)}
              >
                {label}
              </button>
            ) : (
              <span>{label}</span>
            )}
          </span>
        );
      })}
    </nav>
  );
}

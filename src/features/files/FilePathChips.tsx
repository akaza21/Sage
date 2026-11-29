import { ChevronRight } from "../../ui/leanIcons";
import { FileKindIcon } from "./FileKindIcon";

const MAX_BREADCRUMB_PATH_LENGTH = 4096;
const MAX_BREADCRUMB_SEGMENTS = 6;

type Segment = [label: string, relativePath: string | null];

function fileBreadcrumbSegments(path: string, projectName?: string): Segment[] {
  if (!path || path.length > MAX_BREADCRUMB_PATH_LENGTH) return [];
  const parts = path.split(/[\\/]/).filter(Boolean);
  if (!parts.length) return [];
  const entries: Segment[] = parts.map((name, i) => [
    name,
    i === parts.length - 1 ? null : parts.slice(0, i + 1).join("/"),
  ]);
  const full: Segment[] = projectName
    ? [[projectName, ""], ...entries]
    : entries;
  if (full.length <= MAX_BREADCRUMB_SEGMENTS) return full;
  const head = projectName ? full.slice(0, 2) : full.slice(0, 1);
  return [
    ...head,
    ["…", null],
    ...entries.slice(-(MAX_BREADCRUMB_SEGMENTS - head.length - 1)),
  ];
}

export function FilePathChips({
  path,
  projectName,
  onSelectFolder,
}: {
  path: string;
  projectName?: string;
  onSelectFolder?: (folderRelativePath: string) => void;
}) {
  const segments = fileBreadcrumbSegments(path, projectName);
  if (!segments.length)
    return <span className="file-breadcrumb__empty">{path}</span>;
  return (
    <nav className="file-breadcrumb" aria-label="File path">
      {segments.map(([label, folderPath], index) => {
        const last = index === segments.length - 1;
        return (
          <span className="file-breadcrumb__item" key={`${index}:${label}`}>
            {index > 0 ? <ChevronRight size={12} aria-hidden="true" /> : null}
            {last ? <FileKindIcon path={path} size={14} /> : null}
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

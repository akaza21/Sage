import { memo } from "react";

import { repositoryKey } from "../domain/repositoryInventory";
import type { RepositoryRef, RepositorySummary } from "../domain/workbench";

/**
 * The repositories found directly inside a folder that is not itself a Git
 * repository. Selecting one shows its changes below the list.
 */
export const SourceRepositoryList = memo(function SourceRepositoryList({
  refs,
  summaries,
  selected,
  truncated,
  disabled,
  onSelect,
}: {
  refs: readonly RepositoryRef[];
  summaries: readonly RepositorySummary[];
  selected: RepositoryRef | null;
  truncated: boolean;
  disabled: boolean;
  onSelect: (repository: RepositoryRef) => void;
}) {
  const byKey = new Map(
    summaries.map((summary) => [repositoryKey(summary.ref), summary]),
  );
  const selectedKey = selected ? repositoryKey(selected) : null;
  return (
    <div className="source-repositories">
      <ul className="source-repositories__list" aria-label="Repositories">
        {refs.map((ref) => {
          const key = repositoryKey(ref);
          const summary = byKey.get(key);
          const current = key === selectedKey;
          const name = ref.relativePath || "Repository root";
          const isRepo = summary?.state === "repository";
          const count = isRepo
            ? summary.changesOverflowed || summary.changeCount > 300
              ? "300+"
              : String(summary.changeCount)
            : null;
          return (
            <li key={key}>
              <button
                type="button"
                className="source-repositories__row"
                aria-label={
                  !summary
                    ? name
                    : isRepo
                      ? `${name}, ${summary.branch ?? "no branch"}, ${count} change${count === "1" ? "" : "s"}`
                      : `${name}, unavailable`
                }
                aria-current={current ? "true" : undefined}
                title={summary?.message ?? undefined}
                disabled={disabled}
                onClick={() => {
                  if (!current) onSelect(ref);
                }}
              >
                <span className="source-repositories__name">{name}</span>
                {summary ? (
                  <span className="source-repositories__branch">
                    {isRepo ? (summary.branch ?? "") : "Unavailable"}
                  </span>
                ) : null}
                {isRepo ? (
                  <span className="source-repositories__count">{count}</span>
                ) : null}
              </button>
            </li>
          );
        })}
      </ul>
      {truncated ? (
        <p className="sidebar__notice">More repositories not shown.</p>
      ) : null}
    </div>
  );
});

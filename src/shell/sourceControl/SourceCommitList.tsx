import type { GitRecentCommit } from "../../domain/repository";
import { visibleRecentCommits } from "../../features/git/sourceControlActions";

interface Props {
  rootLabel: string;
  commits?: GitRecentCommit[];
  truncated?: boolean;
}

export function SourceCommitList({
  rootLabel,
  commits,
  truncated = false,
}: Props) {
  const names = visibleRecentCommits(commits);
  if (names.length === 0 && !truncated) {
    return null;
  }
  return (
    <>
      {names.length > 0 ? (
        <>
          <p className="source-group-label">Recent commits</p>
          <ul
            className="source-commits"
            aria-label={`Recent commits in ${rootLabel}`}
          >
            {names.map((commit) => (
              <li key={commit.sha} className="source-commit">
                <span className="source-commit__sha">
                  {commit.sha.slice(0, 7)}
                </span>
                <span className="source-commit__subject">
                  {commit.subject || "Empty subject"}
                </span>
              </li>
            ))}
          </ul>
        </>
      ) : null}
      {truncated ? (
        <p className="tree__limit">Commit list capped at 64.</p>
      ) : null}
    </>
  );
}

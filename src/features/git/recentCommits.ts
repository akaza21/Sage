const MAX_RECENT_COMMITS = 64;

const FULL_SHA = /^[0-9a-f]{40}$/u;

interface RecentCommit {
  sha: string;
  subject: string;
}

function admitRecentCommitSha(sha: string): string | null {
  const normalized = sha.trim().toLowerCase();
  return FULL_SHA.test(normalized) ? normalized : null;
}

export function visibleRecentCommits(
  commits: readonly RecentCommit[] | undefined,
): RecentCommit[] {
  const visible: RecentCommit[] = [];
  for (const commit of commits ?? []) {
    const sha = admitRecentCommitSha(commit.sha);
    if (
      sha &&
      visible.push({ sha, subject: commit.subject }) === MAX_RECENT_COMMITS
    )
      break;
  }
  return visible;
}

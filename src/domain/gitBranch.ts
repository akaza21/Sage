export function currentLocalBranchName(
  branch: string | null | undefined,
): string | null {
  if (!branch || branch.endsWith(" (detached)")) {
    return null;
  }
  return branch;
}

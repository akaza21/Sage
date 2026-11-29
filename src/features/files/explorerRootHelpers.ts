import type { ResourceRef } from "../../domain/workbench";

const UUID_FOLDER_RE =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/** Formats a root directory display name, substituting a friendly scratch label for raw UUIDs. */
export function displayRootName(name: string): string {
  return UUID_FOLDER_RE.test(name.trim()) ? "Local Scratch" : name;
}

/** Parses a length-prefixed resource key back into its root id and relative path. */
export function resourceFromKey(key: string): ResourceRef | null {
  const separator = key.indexOf(":");
  if (separator <= 0) return null;
  const rootLen = Number(key.slice(0, separator));
  if (!Number.isInteger(rootLen) || rootLen < 0) return null;
  const start = separator + 1;
  if (key.length < start + rootLen) return null;
  return {
    rootId: key.slice(start, start + rootLen),
    relativePath: key.slice(start + rootLen),
  };
}

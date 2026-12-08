import { diffCacheResourceKey } from "../../../domain/diffIdentity";
import {
  boundedRecordUpdate,
  boundedResourceStateUpdate,
  resourceKey,
  resourceKeyIsSameOrDescendant,
} from "../../../domain/resourceIdentity";
export { boundedRecordUpdate, boundedResourceStateUpdate };
import type { ResourceRef } from "../../../domain/resource";

export function boundedExpandedUpdate(
  current: Record<string, boolean>,
  keys: string[],
  limit: number,
) {
  return boundedRecordUpdate(current, keys, true, limit);
}

export function withoutResourceHierarchy<T>(
  current: Record<string, T>,
  source: ResourceRef,
) {
  return Object.fromEntries(
    Object.entries(current).filter(
      ([key]) =>
        !resourceKeyIsSameOrDescendant(diffCacheResourceKey(key), source),
    ),
  ) as Record<string, T>;
}

export function remapExpandedResourceHierarchy(
  current: Record<string, boolean>,
  source: ResourceRef,
  target: ResourceRef,
) {
  const sourceWasExpanded = Boolean(current[resourceKey(source)]);
  const next = withoutResourceHierarchy(current, source);
  if (sourceWasExpanded) {
    next[resourceKey(target)] = true;
  }
  return next;
}

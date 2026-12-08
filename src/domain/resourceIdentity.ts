import type { ResourceRef } from "./resource";

export type { ResourceRef };

export function resourceKey(resource: ResourceRef): string {
  return `${resource.rootId.length}:${resource.rootId}${resource.relativePath}`;
}

export function sameResource(
  left: ResourceRef | null | undefined,
  right: ResourceRef | null | undefined,
): boolean {
  return (
    left?.rootId === right?.rootId && left?.relativePath === right?.relativePath
  );
}

export function sameOrDescendantResource(
  candidate: ResourceRef | null | undefined,
  source: ResourceRef,
): boolean {
  return (
    candidate?.rootId === source.rootId &&
    (candidate.relativePath === source.relativePath ||
      candidate.relativePath.startsWith(`${source.relativePath}/`))
  );
}

export function resourceKeyIsSameOrDescendant(
  key: string,
  source: ResourceRef,
): boolean {
  const sourceKey = resourceKey(source);
  return key === sourceKey || key.startsWith(`${sourceKey}/`);
}

export function childResource(rootId: string, relativePath = ""): ResourceRef {
  return { rootId, relativePath };
}

export function parentResource(resource: ResourceRef): ResourceRef {
  const separator = resource.relativePath.lastIndexOf("/");
  return {
    rootId: resource.rootId,
    relativePath:
      separator === -1 ? "" : resource.relativePath.slice(0, separator),
  };
}

export function resourceTitle(resource: ResourceRef): string {
  return resource.relativePath.split("/").at(-1) || resource.relativePath;
}

export type ResourceState<T> =
  | { phase: "loading" }
  | { phase: "ready"; value: T }
  | { phase: "error"; message: string };

export function boundedRecordUpdate<V>(
  current: Record<string, V>,
  keys: readonly string[],
  value: V,
  limit: number,
) {
  const next = { ...current };
  for (const key of keys) {
    delete next[key];
    next[key] = value;
  }
  for (const expired of Object.keys(next).slice(
    0,
    Math.max(0, Object.keys(next).length - limit),
  )) {
    delete next[expired];
  }
  return next;
}

export function boundedResourceStateUpdate<T>(
  current: Record<string, ResourceState<T>>,
  key: string,
  value: ResourceState<T>,
  limit: number,
) {
  return boundedRecordUpdate(current, [key], value, limit);
}

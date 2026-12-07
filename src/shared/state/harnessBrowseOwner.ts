import type { PreviewProjectionOwner } from "../../domain/previewProjection";

let owner: PreviewProjectionOwner | null = null;

export const harnessBrowseOwner = () => owner;

export function setCurrentHarnessBrowseOwner(
  next: PreviewProjectionOwner | null,
): void {
  owner = next;
}

import type { ResourceRef } from "../../../domain/workbench";
import { invokeNative } from "../../../ports/nativeInvoke";

/** The files feature's native commands (FE-16). */

export interface ImagePreviewResponse {
  dataUrl: string;
  mimeType: string;
  byteLen: number;
}

/** A bounded data-URL preview of one workspace image. */
export function readWorkspaceImagePreview(
  resource: ResourceRef,
): Promise<ImagePreviewResponse> {
  return invokeNative<ImagePreviewResponse>("read_workspace_image_preview", {
    resource,
  });
}

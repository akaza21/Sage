import { useEffect, useState } from "react";

import { errorMessage } from "../../domain/errors";
import type { ResourceRef } from "../../domain/workbench";
import { invokeNative, isTauriRuntime } from "../../ports/nativeInvoke";
import { ResourceStateNotice } from "../../ui/ResourceStateNotice";
import { FilePathChips } from "./editor/FilePathChips";
import "./image-file-surface.css";

interface ImagePreviewResponse {
  dataUrl: string;
  mimeType: string;
  byteLen: number;
}

type ImageState =
  | { phase: "loading" }
  | { phase: "ready"; image: ImagePreviewResponse }
  | { phase: "error"; message: string };

const ZOOM_STEPS = [25, 50, 100, 200, 400] as const;

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

export function ImageFileSurface({
  resource,
  path,
  hostHeader = false,
  onSelectBreadcrumbFolder,
}: {
  resource: ResourceRef;
  path: string;
  hostHeader?: boolean;
  onSelectBreadcrumbFolder?: (dir: string) => void;
}) {
  const [state, setState] = useState<ImageState>(() =>
    isTauriRuntime()
      ? { phase: "loading" }
      : {
          phase: "error",
          message: "Image preview requires the Sage desktop runtime.",
        },
  );
  const [zoom, setZoom] = useState<number | "fit">("fit");
  const [dimensions, setDimensions] = useState<{
    width: number;
    height: number;
  } | null>(null);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let cancelled = false;
    void invokeNative<ImagePreviewResponse>("read_workspace_image_preview", {
      resource,
    })
      .then((image) => {
        if (!cancelled) setState({ phase: "ready", image });
      })
      .catch((error: unknown) => {
        if (!cancelled)
          setState({ phase: "error", message: errorMessage(error) });
      });
    return () => {
      cancelled = true;
    };
  }, [resource]);

  const stepZoom = (delta: -1 | 1) => {
    setZoom((current) => {
      const value = current === "fit" ? 100 : current;
      const index = ZOOM_STEPS.findIndex((step) => step >= value);
      const base = index < 0 ? ZOOM_STEPS.length - 1 : index;
      return ZOOM_STEPS[
        Math.max(0, Math.min(ZOOM_STEPS.length - 1, base + delta))
      ];
    });
  };

  return (
    <section
      className="file-surface resource-document image-file-surface"
      aria-label={`Image preview ${path}`}
    >
      <header className="image-file-surface__header">
        {!hostHeader ? (
          <FilePathChips
            path={path}
            onSelectFolder={onSelectBreadcrumbFolder}
          />
        ) : null}
        <span className="image-file-surface__controls">
          {dimensions ? (
            <span>
              {dimensions.width} × {dimensions.height}
            </span>
          ) : null}
          {state.phase === "ready" ? (
            <span>
              {formatBytes(state.image.byteLen)} ·{" "}
              {state.image.mimeType.replace("image/", "").toUpperCase()}
            </span>
          ) : null}
          <button
            type="button"
            aria-label="Zoom out"
            onClick={() => stepZoom(-1)}
          >
            −
          </button>
          <button
            type="button"
            aria-label="Reset zoom"
            onClick={() => setZoom(zoom === "fit" ? 100 : "fit")}
          >
            {zoom === "fit" ? "Fit" : `${zoom}%`}
          </button>
          <button
            type="button"
            aria-label="Zoom in"
            onClick={() => stepZoom(1)}
          >
            +
          </button>
        </span>
      </header>
      <div className="image-file-surface__stage">
        {state.phase === "loading" ? (
          <ResourceStateNotice state="loading" title={`Loading ${path}…`} />
        ) : state.phase === "error" ? (
          <ResourceStateNotice
            state="idle"
            title={`Cannot display ${path}`}
            detail={state.message}
          />
        ) : (
          <div className="image-file-surface__canvas">
            <img
              className={`image-file-surface__img ${zoom === "fit" ? "image-file-surface__img--fit" : ""}`}
              src={state.image.dataUrl}
              alt={path}
              style={
                zoom === "fit" || !dimensions
                  ? undefined
                  : {
                      width: `${Math.max(1, Math.round((dimensions.width * zoom) / 100))}px`,
                      height: `${Math.max(1, Math.round((dimensions.height * zoom) / 100))}px`,
                    }
              }
              onLoad={(event) =>
                setDimensions({
                  width: event.currentTarget.naturalWidth,
                  height: event.currentTarget.naturalHeight,
                })
              }
            />
          </div>
        )}
      </div>
    </section>
  );
}

export default ImageFileSurface;

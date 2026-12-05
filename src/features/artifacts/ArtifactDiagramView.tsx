import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
} from "react";
import { Copy } from "../../ui/leanIcons";
import { Download } from "../../ui/leanIconNodesLazy";
import { exportSvgToPng } from "./diagramExport";
import { sanitizeSvgMarkup, type SanitizedSvg } from "./svgSanitizer";

const MIN_ZOOM = 0.25;
const MAX_ZOOM = 4;
const ZOOM_STEP = 0.25;

function looksLikeRawSvg(source: string): boolean {
  return /^\s*(?:<\?xml[\s\S]*?\?>\s*)?<svg\b/iu.test(source);
}

export function ArtifactDiagramView({
  source,
  title,
}: {
  source: string;
  title: string;
}) {
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const stageRef = useRef<HTMLDivElement | null>(null);
  const [asyncResult, setAsyncResult] = useState<{
    forSource: string;
    rendered: SanitizedSvg | null;
    error: string | null;
  } | null>(null);
  const [transform, setTransform] = useState<{
    forSource: string;
    zoom: number;
    pan: { x: number; y: number };
  }>({ forSource: source, zoom: 1, pan: { x: 0, y: 0 } });
  const [status, setStatus] = useState("");
  const dragging = useRef<{
    startX: number;
    startY: number;
    originX: number;
    originY: number;
  } | null>(null);

  const isRawSvg = looksLikeRawSvg(source);
  const rawSvgResult = useMemo(() => {
    if (!isRawSvg) return null;
    const sanitized = sanitizeSvgMarkup(source);
    return sanitized
      ? { rendered: sanitized, error: null }
      : { rendered: null, error: "SVG markup could not be safely sanitized." };
  }, [isRawSvg, source]);

  useEffect(() => {
    if (isRawSvg) return;
    let active = true;
    void import("./mermaidEngine")
      .then(({ renderMermaidToSvg }) => renderMermaidToSvg(source))
      .then((svg) => {
        if (active)
          setAsyncResult({ forSource: source, rendered: svg, error: null });
      })
      .catch((cause: unknown) => {
        if (!active) return;
        setAsyncResult({
          forSource: source,
          rendered: null,
          error:
            cause instanceof Error
              ? cause.message
              : "Could not render Mermaid diagram.",
        });
      });
    return () => {
      active = false;
    };
  }, [isRawSvg, source]);

  const rendered = isRawSvg
    ? (rawSvgResult?.rendered ?? null)
    : asyncResult?.forSource === source
      ? asyncResult.rendered
      : null;
  const error = isRawSvg
    ? (rawSvgResult?.error ?? null)
    : asyncResult?.forSource === source
      ? asyncResult.error
      : null;
  const zoom = transform.forSource === source ? transform.zoom : 1;
  const pan = transform.forSource === source ? transform.pan : { x: 0, y: 0 };

  const setZoom = (updater: number | ((current: number) => number)) =>
    setTransform((prev) => {
      const currentZoom = prev.forSource === source ? prev.zoom : 1;
      const currentPan = prev.forSource === source ? prev.pan : { x: 0, y: 0 };
      const nextZoom =
        typeof updater === "function" ? updater(currentZoom) : updater;
      return { forSource: source, zoom: nextZoom, pan: currentPan };
    });

  const setPan = (nextPan: { x: number; y: number }) =>
    setTransform((prev) => ({
      forSource: source,
      zoom: prev.forSource === source ? prev.zoom : 1,
      pan: nextPan,
    }));

  useLayoutEffect(() => {
    const host = stageRef.current;
    if (!host) return;
    if (!rendered) {
      host.replaceChildren();
      return;
    }
    const clone = document.importNode(rendered.svg, true);
    clone.setAttribute("role", "img");
    clone.setAttribute("aria-label", title || "Diagram");
    clone.style.setProperty("--mermaid-width", `${rendered.width}px`);
    host.replaceChildren(clone);
  }, [rendered, title]);

  const fitToViewport = () => {
    const viewport = viewportRef.current;
    if (!viewport || !rendered) {
      setZoom(1);
      setPan({ x: 0, y: 0 });
      return;
    }
    const availW = Math.max(120, viewport.clientWidth - 24);
    const availH = Math.max(120, viewport.clientHeight - 24);
    const ratio = Math.min(
      availW / rendered.width,
      availH / rendered.height,
      1,
    );
    setZoom(Math.max(MIN_ZOOM, Math.round(ratio * 100) / 100));
    setPan({ x: 0, y: 0 });
  };

  const copySvg = async () => {
    if (!rendered) return;
    try {
      await navigator.clipboard.writeText(rendered.svgMarkup);
      setStatus("SVG copied");
    } catch {
      setStatus("Copy failed");
    }
  };

  const exportPng = async () => {
    if (!rendered) return;
    try {
      const base =
        title
          .toLowerCase()
          .replace(/[^a-z0-9_-]+/g, "-")
          .replace(/^-|-$/g, "") || "diagram";
      await exportSvgToPng(
        rendered.svgMarkup,
        rendered.width,
        rendered.height,
        `${base}.png`,
      );
      setStatus("PNG exported");
    } catch {
      setStatus("PNG export failed");
    }
  };

  return (
    <div className="artifact-diagram">
      <div
        className="artifact-diagram__toolbar"
        role="toolbar"
        aria-label="Diagram controls"
      >
        <button
          type="button"
          className="artifact-surface__btn"
          aria-label="Zoom out"
          onClick={() =>
            setZoom((z) => Math.max(MIN_ZOOM, +(z - ZOOM_STEP).toFixed(2)))
          }
        >
          -
        </button>
        <button
          type="button"
          className="artifact-surface__btn artifact-diagram__zoom-label"
          aria-label="Reset zoom to 100%"
          title="Reset zoom to 100%"
          aria-live="polite"
          onClick={() => {
            setZoom(1);
            setPan({ x: 0, y: 0 });
          }}
        >
          {Math.round(zoom * 100)}%
        </button>
        <button
          type="button"
          className="artifact-surface__btn"
          aria-label="Zoom in"
          onClick={() =>
            setZoom((z) => Math.min(MAX_ZOOM, +(z + ZOOM_STEP).toFixed(2)))
          }
        >
          +
        </button>
        <button
          type="button"
          className="artifact-surface__btn"
          onClick={fitToViewport}
        >
          Fit
        </button>
        <button
          type="button"
          className="artifact-surface__btn"
          disabled={!rendered}
          onClick={() => void copySvg()}
        >
          <Copy size={13} aria-hidden="true" />
          Copy SVG
        </button>
        <button
          type="button"
          className="artifact-surface__btn"
          disabled={!rendered}
          onClick={() => void exportPng()}
        >
          <Download size={13} aria-hidden="true" />
          Export PNG
        </button>
        {status ? (
          <span role="status" className="artifact-surface__status">
            {status}
          </span>
        ) : null}
      </div>
      {error ? (
        <div className="artifact-diagram__error" role="alert">
          <p>{error}</p>
          <pre className="artifact-diagram__source">{source}</pre>
        </div>
      ) : (
        <div
          ref={viewportRef}
          className="artifact-diagram__viewport"
          onPointerDown={(event) => {
            if (event.button !== 0) return;
            event.currentTarget.setPointerCapture?.(event.pointerId);
            dragging.current = {
              startX: event.clientX,
              startY: event.clientY,
              originX: pan.x,
              originY: pan.y,
            };
          }}
          onPointerMove={(event) => {
            if (!dragging.current) return;
            setPan({
              x:
                dragging.current.originX +
                (event.clientX - dragging.current.startX),
              y:
                dragging.current.originY +
                (event.clientY - dragging.current.startY),
            });
          }}
          onPointerUp={() => {
            dragging.current = null;
          }}
          onPointerCancel={() => {
            dragging.current = null;
          }}
        >
          <div
            ref={stageRef}
            className="artifact-diagram__stage"
            style={
              {
                "--diagram-pan-x": `${pan.x}px`,
                "--diagram-pan-y": `${pan.y}px`,
                "--diagram-zoom": String(zoom),
              } as CSSProperties
            }
          />
          {!rendered && !error ? (
            <p role="status" className="artifact-surface__loading">
              Rendering diagram…
            </p>
          ) : null}
        </div>
      )}
    </div>
  );
}

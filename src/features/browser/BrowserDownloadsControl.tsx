import { Download } from "../../ui/leanIconNodesLazy";

import {
  lazy,
  Suspense,
  useEffect,
  useRef,
  type CSSProperties,
  type KeyboardEvent,
} from "react";
import { consumeEscape, useDismissOnOutsidePointer } from "./browserPopover";
import { useNativePageLayer } from "../../ui/nativePageLayers";
import { TracedFallback } from "../../ui/LazyModuleBoundary";
import {
  activeDownloadProgress,
  isActiveDownload,
  useBrowserDownloads,
} from "./useBrowserDownloads";

const BrowserDownloadsPanel = lazy(() => import("./BrowserDownloadsPanel"));

export function BrowserDownloadsControl({
  tabId,
  open,
  onOpenChange,
}: {
  tabId: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const downloads = useBrowserDownloads(tabId);
  const root = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const popover = useRef<HTMLDivElement>(null);
  const returnFocus = useRef<HTMLElement | null>(null);
  useNativePageLayer(popover, { open });
  const active = downloads.filter(isActiveDownload).length;
  const progress = activeDownloadProgress(downloads);
  useDismissOnOutsidePointer(open, [root], onOpenChange);
  useEffect(() => {
    if (open) {
      const active = document.activeElement;
      returnFocus.current =
        active instanceof HTMLElement && active !== document.body
          ? active
          : trigger.current;
      popover.current?.focus();
    }
  }, [open]);
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (!open || !consumeEscape(event)) return;
    onOpenChange(false);
    returnFocus.current?.focus();
  };
  return (
    <div
      ref={root}
      className="browser-downloads"
      data-active={active > 0 || undefined}
      data-indeterminate={(active > 0 && progress === null) || undefined}
      onKeyDown={onKeyDown}
    >
      <button
        ref={trigger}
        type="button"
        className="browser-downloads__trigger"
        data-overflow-control="downloads"
        aria-label={active ? `Downloads, ${active} active` : "Downloads"}
        aria-haspopup="dialog"
        aria-expanded={open}
        style={
          progress === null
            ? undefined
            : ({
                "--browser-download-progress": `${Math.round(progress * 100)}%`,
              } as CSSProperties)
        }
        onClick={() => onOpenChange(!open)}
      >
        <Download size={16} aria-hidden="true" />
      </button>
      {open ? (
        <div
          ref={popover}
          className="browser-downloads__popover"
          role="dialog"
          aria-label="Downloads"
          tabIndex={-1}
        >
          <Suspense fallback={<TracedFallback surface="downloads" />}>
            <BrowserDownloadsPanel tabId={tabId} downloads={downloads} />
          </Suspense>
        </div>
      ) : null}
    </div>
  );
}

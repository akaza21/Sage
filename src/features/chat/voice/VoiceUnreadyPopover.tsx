import { useEffect, useRef } from "react";
import { useVoiceStatusStore } from "./voiceStatusStore";
import {
  cancelVoiceModelDownload,
  ensureVoiceDownloadListener,
  formatBytesCompact,
  openVoiceSettings,
  startVoiceModelDownload,
} from "./voiceDownloadActions";
import "./voice-unready-popover.css";

export default function VoiceUnreadyPopover({
  onClose,
}: {
  onClose: () => void;
}) {
  const ready = useVoiceStatusStore((s) => s.ready);
  const downloading = useVoiceStatusStore((s) => s.downloading);
  const progress = useVoiceStatusStore((s) => s.downloadProgress);
  const snapshot = useVoiceStatusStore((s) => s.snapshot);
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    void ensureVoiceDownloadListener();
  }, []);

  useEffect(() => {
    if (ready) onClose();
  }, [ready, onClose]);

  useEffect(() => {
    const onPointerDown = (event: PointerEvent) => {
      if (ref.current && !ref.current.contains(event.target as Node)) {
        onClose();
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown, true);
    };
  }, [onClose]);

  const totalBytes =
    progress?.totalBytes || snapshot?.downloadBytes || 676_000_000;
  const doneBytes = progress?.bytesDownloaded ?? 0;
  const pct =
    totalBytes > 0
      ? Math.min(100, Math.round((doneBytes / totalBytes) * 100))
      : 0;

  return (
    <div
      ref={ref}
      className="voice-unready-popover"
      role="dialog"
      aria-label="Offline voice model required"
    >
      <div className="voice-unready-popover__title">
        Offline voice model required
      </div>
      <p className="voice-unready-popover__copy">
        Voice dictation runs 100% locally with NVIDIA Parakeet TDT (no audio is
        sent to the cloud). Download the ~{formatBytesCompact(totalBytes)} model
        once to start dictating.
      </p>
      {downloading && progress ? (
        <div className="voice-unready-popover__progress">
          <div className="voice-unready-popover__bar" aria-hidden="true">
            <div style={{ width: `${pct}%` }} />
          </div>
          <div className="voice-unready-popover__meta">
            <span>
              {progress.stage === "verifying"
                ? (progress.message ?? "Verifying SHA-256…")
                : `${formatBytesCompact(doneBytes)} / ${formatBytesCompact(totalBytes)} (${pct}%)`}
            </span>
          </div>
        </div>
      ) : null}
      {!downloading && progress?.stage === "error" && progress.message ? (
        <p className="voice-unready-popover__error" role="alert">
          {progress.message}
        </p>
      ) : null}
      <div className="voice-unready-popover__actions">
        {downloading ? (
          <button
            type="button"
            className="button button--compact"
            onClick={() => void cancelVoiceModelDownload()}
          >
            Cancel download
          </button>
        ) : (
          <button
            type="button"
            className="button button--compact button--primary"
            onClick={() => void startVoiceModelDownload()}
          >
            Download offline model (~{formatBytesCompact(totalBytes)})
          </button>
        )}
        <button
          type="button"
          className="button button--compact"
          onClick={() => {
            onClose();
            openVoiceSettings();
          }}
        >
          Voice settings
        </button>
      </div>
    </div>
  );
}

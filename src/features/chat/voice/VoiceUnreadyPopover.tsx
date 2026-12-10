import {
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type RefObject,
} from "react";
import { MenuPopover } from "../../../ui/MenuPopover";
import {
  useVoiceStatusStore,
  type VoiceStatusSnapshot,
} from "./voiceStatusStore";
import {
  cancelVoiceModelDownload,
  ensureVoiceDownloadListener,
  formatBytesCompact,
  startVoiceModelDownload,
} from "./voiceDownloadActions";

const openVoiceSettings = () =>
  void import("../../../shared/state/agentSettingsState").then((m) =>
    m.useAgentSettingsState.getState().open("Voice"),
  );
import { isTauriRuntime } from "../../../ports/nativeInvoke";
import { voiceNativeInvoke, type VoiceNativeInvoke } from "../api/chatApi";
import "./voice-unready-popover.css";

export async function refreshVoiceStatus(
  invoke: VoiceNativeInvoke = voiceNativeInvoke,
) {
  if (!isTauriRuntime()) {
    useVoiceStatusStore.setState({
      loaded: true,
      supported: false,
      ready: false,
      downloading: false,
    });
    return null;
  }
  try {
    const s = await invoke<VoiceStatusSnapshot>("get_voice_status");
    useVoiceStatusStore.setState({
      loaded: true,
      supported: s.supported,
      ready: s.ready,
      downloading: s.downloading,
      downloadProgress: s.downloadProgress,
      snapshot: s,
    });
    return s;
  } catch {
    useVoiceStatusStore.setState({ loaded: true });
    return null;
  }
}

const refreshAfterDownload = () => refreshVoiceStatus();

export interface DictationTextMirrorProps {
  inputRef: RefObject<HTMLTextAreaElement | null>;
  text: string;
  span: { start: number; end: number };
}

export function DictationTextMirror({
  inputRef,
  text,
  span,
}: DictationTextMirrorProps) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = inputRef.current;
    if (!el || !ref.current) return;
    const sync = () => {
      if (ref.current) ref.current.scrollTop = el.scrollTop;
    };
    sync();
    el.addEventListener("scroll", sync, { passive: true });
    return () => el.removeEventListener("scroll", sync);
  }, [inputRef, span, text]);
  return (
    <div ref={ref} className="composer__dictation-mirror" aria-hidden="true">
      {text.slice(0, span.start)}
      <span className="composer__dictation-interim">
        {text.slice(span.start, span.end)}
      </span>
      {text.slice(span.end)}
      {text.endsWith("\n") ? "\u200b" : null}
    </div>
  );
}

export default function VoiceUnreadyPopover({
  id,
  triggerRef,
  onClose,
}: {
  id?: string;
  triggerRef: RefObject<HTMLElement | null>;
  onClose: () => void;
}) {
  const fallbackId = useId();
  const [portalTarget, setPortalTarget] = useState<
    "document" | "closest-dialog"
  >("document");
  const ready = useVoiceStatusStore((s) => s.ready);
  const downloading = useVoiceStatusStore((s) => s.downloading);
  const progress = useVoiceStatusStore((s) => s.downloadProgress);
  const snapshot = useVoiceStatusStore((s) => s.snapshot);

  useLayoutEffect(() => {
    setPortalTarget(
      triggerRef.current?.closest("dialog") ? "closest-dialog" : "document",
    );
  }, [triggerRef]);

  useEffect(() => {
    void ensureVoiceDownloadListener(refreshAfterDownload);
  }, []);

  useEffect(() => {
    if (ready) onClose();
  }, [ready, onClose]);

  const totalBytes =
    progress?.totalBytes || snapshot?.downloadBytes || 676_000_000;
  const doneBytes = progress?.bytesDownloaded ?? 0;
  const pct =
    totalBytes > 0
      ? Math.min(100, Math.round((doneBytes / totalBytes) * 100))
      : 0;

  return (
    <MenuPopover
      id={id ?? fallbackId}
      open
      role="dialog"
      ariaLabel="Offline voice model required"
      className="composer__popover voice-unready-popover"
      placement="above-end"
      gap={8}
      portalTarget={portalTarget}
      triggerRef={triggerRef}
      onDismiss={onClose}
    >
      <div
        className="voice-unready-popover__body"
        onMouseDown={(event) => event.stopPropagation()}
      >
        <div className="voice-unready-popover__title">
          Offline voice model required
        </div>
        <p className="voice-unready-popover__copy">
          Voice dictation runs 100% locally with NVIDIA Parakeet TDT (no audio
          is sent to the cloud). Download the ~{formatBytesCompact(totalBytes)}{" "}
          model once to start dictating.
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
              onClick={() => void startVoiceModelDownload(refreshAfterDownload)}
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
    </MenuPopover>
  );
}

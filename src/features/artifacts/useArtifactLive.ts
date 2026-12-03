import { useEffect, useRef, useState } from "react";
import type {
  ArtifactLiveQueryDetail,
  ArtifactLiveState,
} from "./artifactLiveTypes";

const LIVE_EVENT = "sage:artifact-live";
const LIVE_QUERY_EVENT = "sage:artifact-live-query";
const MIN_FRAME_MS = 80;

function queryInitialLive(
  chatId: string,
  artifactId: string,
): ArtifactLiveState | null {
  if (typeof window === "undefined") return null;
  const detail: ArtifactLiveQueryDetail = {
    chatId,
    artifactId,
    snapshot: null,
  };
  window.dispatchEvent(new CustomEvent(LIVE_QUERY_EVENT, { detail }));
  return detail.snapshot;
}

/**
 * Tracks disposable live-writing stream & patch metadata for an artifact,
 * throttling rapid streaming frames to >= 80ms via requestAnimationFrame.
 */
export function useArtifactLive(
  chatId: string,
  artifactId: string,
): ArtifactLiveState | null {
  const [state, setState] = useState<{
    key: string;
    value: ArtifactLiveState | null;
  }>(() => ({
    key: `${chatId}\u0000${artifactId}`,
    value: queryInitialLive(chatId, artifactId),
  }));
  const targetKey = `${chatId}\u0000${artifactId}`;
  const pendingRef = useRef<ArtifactLiveState | null>(null);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const rafRef = useRef<number | null>(null);
  const lastPaintRef = useRef(0);

  useEffect(() => {
    const flush = () => {
      timerRef.current = null;
      rafRef.current = null;
      const next = pendingRef.current;
      pendingRef.current = null;
      if (!next) return;
      lastPaintRef.current = performance.now();
      setState({
        key: targetKey,
        value: next.streaming || next.activeBlockText ? next : null,
      });
    };

    const onLive = (event: Event) => {
      const detail = (event as CustomEvent<ArtifactLiveState>).detail;
      if (
        !detail ||
        detail.chatId !== chatId ||
        detail.artifactId !== artifactId
      ) {
        return;
      }
      pendingRef.current = detail;
      const elapsed = performance.now() - lastPaintRef.current;
      if (!detail.streaming || elapsed >= MIN_FRAME_MS) {
        if (timerRef.current !== null) {
          clearTimeout(timerRef.current);
          timerRef.current = null;
        }
        if (rafRef.current === null) {
          rafRef.current =
            typeof requestAnimationFrame === "function"
              ? requestAnimationFrame(flush)
              : ((setTimeout(flush, 0) as unknown as number) ?? null);
        }
        return;
      }
      if (timerRef.current === null) {
        timerRef.current = setTimeout(() => {
          timerRef.current = null;
          if (rafRef.current === null) {
            rafRef.current =
              typeof requestAnimationFrame === "function"
                ? requestAnimationFrame(flush)
                : ((setTimeout(flush, 0) as unknown as number) ?? null);
          }
        }, MIN_FRAME_MS - elapsed);
      }
    };

    window.addEventListener(LIVE_EVENT, onLive);
    return () => {
      window.removeEventListener(LIVE_EVENT, onLive);
      if (timerRef.current !== null) clearTimeout(timerRef.current);
      if (
        rafRef.current !== null &&
        typeof cancelAnimationFrame === "function"
      ) {
        cancelAnimationFrame(rafRef.current);
      }
      timerRef.current = null;
      rafRef.current = null;
      pendingRef.current = null;
    };
  }, [artifactId, chatId, targetKey]);

  return state.key === targetKey
    ? state.value
    : queryInitialLive(chatId, artifactId);
}

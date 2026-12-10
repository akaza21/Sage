import { useCallback, useEffect, useRef, useState } from "react";
import type {
  FieldDictationHandle,
  FieldDictationOpts,
  FieldDictationUiState,
} from "../composer/composerDictationRuntime";
import { whenIdle } from "../../../ui/useRetainedElement";
import { useVoiceStatusStore } from "./voiceStatusStore";

export function useFieldDictation(options: FieldDictationOpts) {
  const supported = useVoiceStatusStore((state) => state.supported);
  const ready = useVoiceStatusStore((state) => state.ready);
  const downloading = useVoiceStatusStore((state) => state.downloading);
  const [uiState, setUiState] = useState<Partial<FieldDictationUiState>>({});
  const optionsRef = useRef(options);
  const handleRef = useRef<FieldDictationHandle | null>(null);
  const levelTargetRef = useRef<HTMLElement | null>(null);
  const disposedRef = useRef(true);
  const suspended = options.suspended;

  useEffect(() => {
    optionsRef.current = options;
    handleRef.current?.sync(options);
  });

  const ensureHandle = useCallback(
    () =>
      loadVoiceRuntime().then((runtime) => {
        if (disposedRef.current) return null;
        if (!handleRef.current) {
          handleRef.current = runtime.mountVoice(
            optionsRef.current,
            setUiState,
          );
          handleRef.current.setLevelTarget(levelTargetRef.current);
        }
        return handleRef.current;
      }),
    [],
  );

  const bindLevelTarget = useCallback((el: HTMLElement | null) => {
    levelTargetRef.current = el;
    handleRef.current?.setLevelTarget(el);
  }, []);

  useEffect(() => {
    if (suspended) return;
    disposedRef.current = false;
    const cancelIdle = whenIdle(ensureHandle);
    return () => {
      disposedRef.current = true;
      cancelIdle();
      handleRef.current?.dispose();
      handleRef.current = null;
    };
  }, [ensureHandle, suspended]);

  const disabled = !supported || suspended;
  const listening = !!uiState.listening && !suspended;
  const rawSpan = listening ? (uiState.activeSpan ?? null) : null;
  const activeSpan =
    rawSpan && rawSpan.end > rawSpan.start && rawSpan.end <= options.text.length
      ? rawSpan
      : null;
  return {
    supported,
    ready,
    downloading,
    ...uiState,
    disabled,
    listening,
    activeSpan,
    bindLevelTarget,
    start: async () => {
      if (!disabled) await (await ensureHandle())?.start();
    },
    stop: () => handleRef.current?.stop(),
    discard: () => handleRef.current?.discard(),
  };
}

export const loadVoiceRuntime = () =>
  import("../composer/composerDictationRuntime");

import { useCallback, useEffect, useRef, useState } from "react";
import type {
  FieldDictationHandle,
  FieldDictationOpts,
  FieldDictationUiState,
} from "../composerDictationRuntime";
import { whenIdle } from "../../../ui/whenIdle";
import { loadVoiceRuntime } from "./voiceRuntimeLoader";
import { useVoiceStatusStore } from "./voiceStatusStore";

export type UseFieldDictationOptions = FieldDictationOpts;

export function useFieldDictation(options: FieldDictationOpts) {
  const supported = useVoiceStatusStore((state) => state.supported);
  const ready = useVoiceStatusStore((state) => state.ready);
  const downloading = useVoiceStatusStore((state) => state.downloading);
  const [uiState, setUiState] = useState<Partial<FieldDictationUiState>>({});
  const optionsRef = useRef(options);
  const handleRef = useRef<FieldDictationHandle | null>(null);
  const disposedRef = useRef(true);
  const suspended = options.suspended;

  useEffect(() => {
    optionsRef.current = options;
    handleRef.current?.sync(options);
  });

  const ensureHandle = useCallback(
    () =>
      loadVoiceRuntime().then((runtime) =>
        disposedRef.current
          ? null
          : (handleRef.current ??= runtime.mountVoice(
              optionsRef.current,
              setUiState,
            )),
      ),
    [],
  );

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
  return {
    supported,
    ready,
    downloading,
    ...uiState,
    disabled,
    listening: !!uiState.listening && !suspended,
    start: async () => {
      if (!disabled) await (await ensureHandle())?.start();
    },
    stop: () => handleRef.current?.stop(),
  };
}

import { useEffect, useRef, useState } from "react";
import type {
  FieldDictationHandle,
  FieldDictationOpts,
  FieldDictationUiState,
} from "../composerDictationRuntime";
import { loadVoiceRuntime, useVoiceStatusStore } from "./voiceStatusStore";

export type UseFieldDictationOptions = FieldDictationOpts;

export function useFieldDictation(opts: FieldDictationOpts) {
  const vs = useVoiceStatusStore();
  const [ui, setUi] = useState<Partial<FieldDictationUiState>>({});
  const r = useRef<{ o: FieldDictationOpts; h?: FieldDictationHandle }>({
    o: opts,
  });
  const off = opts.suspended;

  useEffect(() => {
    r.current.o = opts;
    r.current.h?.sync(opts);
  });

  const init = () =>
    loadVoiceRuntime().then(
      (m) => (r.current.h ??= m.mountVoice(r.current.o, setUi)),
    );

  useEffect(() => {
    if (off) return;
    let live = true;
    window.requestIdleCallback?.(() => live && init());
    return () => {
      live = false;
      r.current.h?.dispose();
      r.current.h = undefined;
    };
  }, [off]);

  const disabled = !vs.supported || off;
  return {
    ...vs,
    ...ui,
    disabled,
    listening: !!ui.listening && !off,
    start: async () => {
      if (!disabled) await (await init()).start();
    },
    stop: () => r.current.h?.stop(),
  };
}

import { isTauriRuntime, type invokeNative } from "../../../ports/nativeInvoke";
import {
  useVoiceStatusStore,
  type VoiceStatusSnapshot,
} from "./voiceStatusStore";

export async function refreshVoiceStatus(invoke: typeof invokeNative) {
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

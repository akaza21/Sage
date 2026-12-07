import type {
  AcpMutationResult,
  SetAcpSessionModeRequest,
  SetAcpSessionConfigOptionRequest,
  QueueAcpSessionConfigChoiceRequest,
} from "../domain/acp";
import { listenNative } from "../ports/desktopRuntime";
import {
  decodeSessionConfigNotice,
  type AcpSessionConfigChangedV1,
} from "../domain/acp/acpSessionConfig";

export function sessionConfigDesktop(
  invokeMutation: <Request extends object>(
    command: string,
    request: Request,
  ) => Promise<AcpMutationResult>,
  isTauriRuntime: () => boolean,
) {
  return {
    setSessionMode(
      request: SetAcpSessionModeRequest,
    ): Promise<AcpMutationResult> {
      return invokeMutation("set_acp_session_mode", request);
    },
    setSessionConfigOption(
      request: SetAcpSessionConfigOptionRequest,
    ): Promise<AcpMutationResult> {
      return invokeMutation("set_acp_session_config_option", request);
    },
    queueSessionConfigChoice(
      request: QueueAcpSessionConfigChoiceRequest,
    ): Promise<AcpMutationResult> {
      return invokeMutation("queue_acp_session_config_choice", request);
    },
    async subscribeSessionConfigChanges(
      onChange: (event: AcpSessionConfigChangedV1) => void,
    ): Promise<() => void> {
      if (!isTauriRuntime()) return () => undefined;
      return listenNative<unknown>("acp-session-config-changed-v1", (event) => {
        const notice = decodeSessionConfigNotice(event.payload);
        if (notice) onChange(notice);
      });
    },
  };
}

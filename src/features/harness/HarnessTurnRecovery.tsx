import { useState } from "react";
import { useWorkbenchStore } from "../../app/store";
import type { AcpChatPage, AcpItem, TurnProjection } from "../../domain/acp";
import { SignInRequiredMessage } from "../chat/HarnessSignInRequiredMessage";
import { HarnessSignInRecovery } from "./HarnessSignInRecovery";

export function HarnessTurnFailureDetails({
  turn,
  page,
  error,
}: {
  turn: TurnProjection;
  page?: AcpChatPage;
  error?: Extract<AcpItem, { kind: "error" }>["payload"];
}) {
  return (
    <>
      <details>
        <summary>Details (redacted)</summary>
        <pre>
          {JSON.stringify(
            { reason: turn.terminalReason, error },
            null,
            2,
          ).replace(/(sk-|Bearer )\S{8,}/g, "[redacted]")}
        </pre>
      </details>
      {turn.terminalReason?.kind === "authRequired" && page ? (
        <HarnessTurnSignInRecovery page={page} turn={turn} />
      ) : null}
    </>
  );
}

// Disposable WebView state: the newest 64 refused turns a later sign-in answered.
const answered: string[] = [];

function HarnessTurnSignInRecovery({
  page,
  turn,
}: {
  page: AcpChatPage;
  turn: TurnProjection;
}) {
  const [done, setDone] = useState(() => answered.includes(turn.id));
  const harness = useWorkbenchStore((s) => {
    if (done || s.chatUiById[page.chatId]?.errorKind === "signInRequired")
      return undefined;
    const id = page.sessions.find((x) => x.id === turn.sessionId)?.bindingId;
    return s.harnesses.find((e) => e.bindingId === id);
  });
  return harness ? (
    <HarnessSignInRecovery
      refusal={
        <p>
          <SignInRequiredMessage harness={harness} />
        </p>
      }
      recovery={{
        harnessId: harness.id,
        scope: `${page.projectId}\0${page.chatId}\0${turn.id}`,
        onSignedIn: () => (
          answered.push(turn.id) > 64 && answered.shift(),
          setDone(true)
        ),
      }}
    />
  ) : null;
}

import { useState } from "react";
import { useHarnessWorkbench } from "./state/selectors";
import type { AcpChatPage, AcpItem, TurnProjection } from "../../domain/acp";
import type { HarnessDefinition } from "../../domain/harness";
import { HarnessSignInRecovery } from "./HarnessSignInRecovery";

export function SignInRequiredMessage({
  harness: { name, signIn },
}: {
  harness: Pick<HarnessDefinition, "name" | "signIn">;
}) {
  const guidance = signIn
    ? `${signIn.command ? `Run ${signIn.command}. ` : ""}${signIn.hint} Then try again.`
    : "Sign in with its CLI, then try again.";
  return `${name} requires sign-in before it can continue. ${guidance}`;
}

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
  const harness = useHarnessWorkbench((s) => {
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

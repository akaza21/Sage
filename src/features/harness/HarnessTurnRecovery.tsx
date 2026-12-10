import { useState } from "react";
import { useTurnRecoveryHarness } from "./state/harnessSignInSelectors";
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

function parseStructuredFailure(
  reason?: TurnProjection["terminalReason"],
  error?: Extract<AcpItem, { kind: "error" }>["payload"],
) {
  const entries: Array<[string, string]> = [];
  if (reason?.kind) entries.push(["Reason", reason.kind]);
  const match = /\(([^()]+)\)\s*$/.exec(reason?.message ?? "");
  if (match) {
    for (const part of match[1].split(",")) {
      const idx = part.indexOf(":");
      if (idx <= 0) continue;
      const key = part.slice(0, idx).trim();
      const value = part.slice(idx + 1).trim();
      if (
        value &&
        (key === "class" ||
          key === "resource" ||
          key === "limit" ||
          key === "itemKind")
      ) {
        entries.push([
          key === "itemKind"
            ? "Item"
            : `${key[0].toUpperCase()}${key.slice(1)}`,
          value,
        ]);
      }
    }
  }
  if (error?.code) entries.push(["Code", error.code]);
  if (reason?.remediation?.trim())
    entries.push(["Next step", reason.remediation.trim()]);
  return entries;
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
  const meta = parseStructuredFailure(turn.terminalReason, error);
  return (
    <>
      <details>
        <summary>Details (redacted)</summary>
        {meta.length > 0 ? (
          <dl className="acp-turn-failure__meta">
            {meta.map(([label, value]) => (
              <div key={`${label}:${value}`}>
                <dt>{label}</dt>
                <dd>{value}</dd>
              </div>
            ))}
          </dl>
        ) : null}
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
  const harness = useTurnRecoveryHarness(page, turn, done);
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

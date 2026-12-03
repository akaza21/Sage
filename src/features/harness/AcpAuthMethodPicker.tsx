import { useState } from "react";
import type { OfferedAuthMethod } from "../../domain/harness";
import { authenticateHarness } from "../../services/acpHarnessAuth";
import {
  harnessSignInEvidence,
  harnessSignInFailures,
} from "../../services/acpHarnessDesktop";
import { hydrateHarnessOnboardingDetails } from "./refreshHarnessDiscovery";

export function AcpAuthMethodPicker({
  bindingId,
  harnessName,
  methods,
  onAuthenticated,
}: {
  bindingId: string;
  harnessName: string;
  methods: readonly OfferedAuthMethod[];
  onAuthenticated: () => void;
}) {
  const [busyId, setBusyId] = useState<string | null>(null);
  const [status, setStatus] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const choose = (method: OfferedAuthMethod) => {
    if (busyId) return;
    setBusyId(method.id);
    setStatus(null);
    setError(null);
    void authenticateHarness({ bindingId, methodId: method.id })
      .then((result) => {
        if (result.status === "authenticated") {
          harnessSignInEvidence.delete(bindingId);
          harnessSignInFailures.changed?.();
          void hydrateHarnessOnboardingDetails().catch(() => {});
          onAuthenticated();
        } else {
          setStatus(
            result.message ??
              `Complete ${method.name} in the terminal window, then try again.`,
          );
        }
      })
      .catch((caught: unknown) => {
        setError(
          caught instanceof Error && caught.message
            ? caught.message
            : `Could not complete ${method.name}. Try again.`,
        );
      })
      .finally(() => setBusyId(null));
  };

  return (
    <div
      className="acp-turn__sign-in"
      role="region"
      aria-label={`Sign in to ${harnessName}`}
    >
      <span>Choose how to sign in to {harnessName}:</span>
      <div>
        {methods.map((method) => {
          const actionable =
            method.kind === "agent" || method.kind === "terminal";
          return (
            <div key={method.id}>
              {actionable ? (
                <button
                  type="button"
                  className="button button--compact"
                  disabled={busyId !== null}
                  onClick={() => choose(method)}
                >
                  {busyId === method.id ? "Signing in…" : method.name}
                </button>
              ) : (
                <span>
                  {method.name}
                  {method.envVar ? ` (${method.envVar})` : ""}
                </span>
              )}
              {method.description ? <p>{method.description}</p> : null}
            </div>
          );
        })}
      </div>
      {status ? <p role="status">{status}</p> : null}
      {error ? <p role="alert">{error}</p> : null}
    </div>
  );
}

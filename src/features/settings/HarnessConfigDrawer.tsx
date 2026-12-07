import "./harness-config-drawer.css";
import { useId, useState, type KeyboardEvent } from "react";
import { errorMessage } from "../../domain/errors";
import type { HarnessDefinition } from "../../domain/harness";
import { Check, RotateCcw } from "../../ui/leanIcons";
import { CodexAccountSettings } from "./CodexAccountSettings";
import {
  setHarnessOverride,
  validateHarnessBinaryPath,
  type BinaryPathValidationResult,
  type HarnessOverride,
} from "./api/harnessOverrides";
import { keepsSettingsEscape } from "./settingsEscapeLayer";

export interface HarnessConfigDrawerProps {
  harness: HarnessDefinition;
  override?: HarnessOverride;
  selected: boolean;
  available: boolean;
  showSignInHint: boolean;
  disabled: boolean;
  onOverridesChange: (next: HarnessOverride[]) => void;
  onClose?: () => void;
}

function cleanField(value: string): string | null {
  const trimmed = value.trim();
  return trimmed ? trimmed : null;
}

export default function HarnessConfigDrawer({
  harness,
  override,
  selected,
  available,
  showSignInHint,
  disabled,
  onOverridesChange,
  onClose,
}: HarnessConfigDrawerProps) {
  const binaryId = useId();
  const configId = useId();
  const supportsOverrides = !harness.id.startsWith("custom-acp:");
  const [binaryDraft, setBinaryDraft] = useState<string | null>(null);
  const [configDraft, setConfigDraft] = useState<string | null>(null);
  const [validating, setValidating] = useState(false);
  const [saving, setSaving] = useState(false);
  const [validation, setValidation] =
    useState<BinaryPathValidationResult | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [saveNotice, setSaveNotice] = useState<string | null>(null);

  const binaryInput = binaryDraft ?? override?.binaryPath ?? "";
  const configInput = configDraft ?? override?.configDir ?? "";

  const dirty =
    (cleanField(binaryInput) ?? undefined) !==
      (override?.binaryPath || undefined) ||
    Boolean(
      harness.configDirEnvVar &&
      (cleanField(configInput) ?? undefined) !==
        (override?.configDir || undefined),
    );

  async function verifyBinaryPath() {
    const trimmed = binaryInput.trim();
    if (!trimmed) return;
    setValidating(true);
    setSaveError(null);
    setSaveNotice(null);
    try {
      const result = await validateHarnessBinaryPath(harness.id, trimmed);
      setValidation(result);
    } catch (cause) {
      setValidation({ valid: false, error: errorMessage(cause) });
    } finally {
      setValidating(false);
    }
  }

  async function persist(nextBinary: string | null, nextConfig: string | null) {
    setSaving(true);
    setSaveError(null);
    setSaveNotice(null);
    try {
      const updated = await setHarnessOverride(
        harness.id,
        nextBinary,
        harness.configDirEnvVar ? nextConfig : null,
      );
      setBinaryDraft(null);
      setConfigDraft(null);
      onOverridesChange(updated);
      setSaveNotice("Configuration saved.");
    } catch (cause) {
      setSaveError(errorMessage(cause));
    } finally {
      setSaving(false);
    }
  }

  const versionTag = validation?.version
    ? /^\d/.test(validation.version)
      ? `v${validation.version}`
      : validation.version
    : null;

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (
      !onClose ||
      event.key !== "Escape" ||
      event.defaultPrevented ||
      keepsSettingsEscape(event.target as Element | null)
    ) {
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    onClose();
  };

  return (
    <div className="harness-drawer" onKeyDown={handleKeyDown}>
      {supportsOverrides ? (
        <>
          <div className="harness-drawer__section">
            <div className="harness-drawer__label-row">
              <label className="harness-drawer__label" htmlFor={binaryId}>
                Binary path override
              </label>
              {override?.binaryPath ? (
                <span className="harness-drawer__env">Custom active</span>
              ) : null}
            </div>
            <div className="harness-drawer__controls">
              <input
                id={binaryId}
                className="harness-drawer__input"
                type="text"
                spellCheck={false}
                autoComplete="off"
                value={binaryInput}
                placeholder={
                  harness.resolvedPath ??
                  "Auto-detected from PATH or install roots"
                }
                onChange={(event) => {
                  setBinaryDraft(event.target.value);
                  setValidation(null);
                  setSaveError(null);
                  setSaveNotice(null);
                }}
              />
              <button
                className="agent-settings__action"
                type="button"
                disabled={!binaryInput.trim() || validating || saving}
                onClick={() => void verifyBinaryPath()}
              >
                {validating ? "Verifying…" : "Verify"}
              </button>
              <button
                className="button button--compact"
                type="button"
                disabled={!dirty || validating || saving}
                onClick={() =>
                  void persist(cleanField(binaryInput), cleanField(configInput))
                }
              >
                {saving ? "Saving…" : "Save"}
              </button>
              {override?.binaryPath || binaryInput.trim() ? (
                <button
                  className="agent-settings__action"
                  type="button"
                  disabled={saving || validating}
                  onClick={() => {
                    setBinaryDraft("");
                    setValidation(null);
                    void persist(null, cleanField(configInput));
                  }}
                >
                  <RotateCcw size={13} aria-hidden="true" />
                  Reset to auto
                </button>
              ) : null}
            </div>
            {validation?.valid ? (
              <p className="harness-drawer__feedback" data-state="valid">
                <Check size={13} aria-hidden="true" />
                Valid{versionTag ? ` · ${versionTag}` : ""}
                {validation.resolvedPath &&
                validation.resolvedPath !== binaryInput.trim()
                  ? ` · ${validation.resolvedPath}`
                  : ""}
              </p>
            ) : validation?.error ? (
              <p
                className="harness-drawer__feedback"
                data-state="invalid"
                role="alert"
              >
                {validation.error}
              </p>
            ) : (
              <p className="harness-drawer__hint">
                Leave blank to auto-detect from PATH and common install
                directories.
              </p>
            )}
          </div>

          {harness.configDirEnvVar ? (
            <div className="harness-drawer__section">
              <div className="harness-drawer__label-row">
                <label className="harness-drawer__label" htmlFor={configId}>
                  Config directory
                </label>
                <code className="harness-drawer__env">
                  {harness.configDirEnvVar}
                </code>
              </div>
              <div className="harness-drawer__controls">
                <input
                  id={configId}
                  className="harness-drawer__input"
                  type="text"
                  spellCheck={false}
                  autoComplete="off"
                  value={configInput}
                  placeholder="Default profile directory"
                  onChange={(event) => {
                    setConfigDraft(event.target.value);
                    setSaveError(null);
                    setSaveNotice(null);
                  }}
                />
                {!dirty && (override?.configDir || configInput.trim()) ? (
                  <button
                    className="agent-settings__action"
                    type="button"
                    disabled={saving}
                    onClick={() => {
                      setConfigDraft("");
                      void persist(cleanField(binaryInput), null);
                    }}
                  >
                    Reset
                  </button>
                ) : null}
              </div>
              <p className="harness-drawer__hint">
                Injected as <code>{harness.configDirEnvVar}</code> on launch to
                isolate auth, profiles, or custom API gateways without
                overriding system HOME.
              </p>
            </div>
          ) : null}

          {saveError ? (
            <p
              className="harness-drawer__feedback"
              data-state="invalid"
              role="alert"
            >
              {saveError}
            </p>
          ) : saveNotice ? (
            <p
              className="harness-drawer__feedback"
              data-state="valid"
              role="status"
            >
              {saveNotice}
            </p>
          ) : null}
        </>
      ) : null}

      <div className="harness-drawer__details">
        {selected && harness.accountModelDiscovery && available ? (
          <CodexAccountSettings disabled={disabled} />
        ) : null}
        <HarnessVersionDetails harness={harness} />
        {harness.signIn && available && showSignInHint ? (
          <p>
            {harness.signIn.command ? (
              <>
                Run <code>{harness.signIn.command}</code> in a terminal.{" "}
              </>
            ) : null}
            {harness.signIn.hint}
          </p>
        ) : null}
      </div>
    </div>
  );
}

/** Installed, Sage runs and Latest, why they differ, and what an update adds. */
export function HarnessVersionDetails({
  harness,
}: {
  harness: HarnessDefinition;
}) {
  const { name, version, update } = harness;
  if (!version) return null;
  const available = harness.installState === "available";
  return (
    <>
      <p>
        Installed {version} · Sage runs {available ? version : "nothing yet"} ·
        Latest {harness.latestVersion ?? "not checked"}
      </p>
      {update ? (
        <>
          <p>
            Update available: {version} → {update.latestVersion}. Run{" "}
            <code>{update.command}</code> in a terminal, then choose Refresh
            discovery.
          </p>
          {update.unlocks?.length ? (
            <>
              <p>Updating adds:</p>
              <ul aria-label={`${name} ${update.latestVersion} adds`}>
                {update.unlocks.slice(0, 16).map((command) => (
                  <li key={command}>
                    <code>/{command}</code>
                  </li>
                ))}
              </ul>
            </>
          ) : null}
        </>
      ) : null}
    </>
  );
}

import { invokeNative, isTauriRuntime } from "../../../ports/nativeInvoke";

export interface HarnessOverride {
  harnessId: string;
  binaryPath?: string;
  configDir?: string;
}

export interface BinaryPathValidationResult {
  valid: boolean;
  resolvedPath?: string;
  version?: string;
  error?: string;
}

const browserOverrides = new Map<string, HarnessOverride>();

function cleanOptional(value?: string | null): string | undefined {
  const trimmed = value?.trim();
  return trimmed ? trimmed : undefined;
}

function listBrowserOverrides(): HarnessOverride[] {
  return [...browserOverrides.values()].sort((a, b) =>
    a.harnessId.localeCompare(b.harnessId),
  );
}

export async function getHarnessOverrides(): Promise<HarnessOverride[]> {
  if (!isTauriRuntime()) {
    return listBrowserOverrides();
  }
  return invokeNative<HarnessOverride[]>("get_harness_overrides");
}

export async function validateHarnessBinaryPath(
  harnessId: string,
  binaryPath: string,
): Promise<BinaryPathValidationResult> {
  if (!isTauriRuntime()) {
    const trimmed = binaryPath.trim();
    if (!trimmed) {
      return { valid: false, error: "Binary path cannot be empty." };
    }
    if (trimmed.startsWith("\\\\") || trimmed.startsWith("//")) {
      return {
        valid: false,
        error: "Binary override must be a local file, not a network path.",
      };
    }
    return { valid: true, resolvedPath: trimmed };
  }
  return invokeNative<BinaryPathValidationResult>(
    "validate_harness_binary_path",
    {
      harnessId,
      binaryPath,
    },
  );
}

export async function setHarnessOverride(
  harnessId: string,
  binaryPath?: string | null,
  configDir?: string | null,
): Promise<HarnessOverride[]> {
  const normalizedBinary = cleanOptional(binaryPath);
  const normalizedConfig = cleanOptional(configDir);
  if (!isTauriRuntime()) {
    if (!normalizedBinary && !normalizedConfig) {
      browserOverrides.delete(harnessId);
    } else {
      browserOverrides.set(harnessId, {
        harnessId,
        binaryPath: normalizedBinary,
        configDir: normalizedConfig,
      });
    }
    return listBrowserOverrides();
  }
  return invokeNative<HarnessOverride[]>("set_harness_override", {
    harnessId,
    binaryPath: normalizedBinary ?? null,
    configDir: normalizedConfig ?? null,
  });
}

import {
  harnessUnavailableReason,
  type HarnessDefinition,
} from "../../domain/harness";

export function harnessAvailability(harness: HarnessDefinition): {
  label: string;
  disabledReason?: string;
} {
  switch (harness.installState) {
    case "detecting":
      return {
        label: "detecting",
        disabledReason: "Sage is still checking which harnesses are installed.",
      };
    case "available":
      return {
        label:
          harness.characterisation === "uncharacterised"
            ? "available — untested version"
            : "available",
      };
    case "notInstalled":
      return {
        label: "not installed",
        disabledReason:
          "Install it, then refresh harness discovery in Settings.",
      };
    case "installing":
      return {
        label: "installing",
        disabledReason: "Wait for the installation to finish.",
      };
    case "unavailable":
      return {
        label: "unavailable",
        disabledReason: harnessUnavailableReason(
          harness.unavailableReason,
          harness.name,
        ),
      };
  }
}

/** One harness's shown status and why it cannot be chosen, if it cannot:
 * the composer's harness menu and the Agent rail's harness panel. */
export function harnessRowStatus(
  harness: HarnessDefinition,
  selected = false,
): { status: string; disabledReason?: string } {
  const availability = harnessAvailability(harness);
  return {
    status: harness.versionChecking
      ? "version checking…"
      : harness.source === "development"
        ? "test only"
        : availability.label,
    disabledReason:
      selected && availability.disabledReason
        ? "Unavailable"
        : availability.disabledReason,
  };
}

/** Harnesses listed as not installed, each with Install; bounded. */
const MAX_MISSING = 16;
export const notInstalledHarnesses = (
  harnesses: readonly HarnessDefinition[],
) =>
  harnesses
    .filter((harness) => harness.installState === "notInstalled")
    .slice(0, MAX_MISSING);

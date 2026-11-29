import type { HarnessDefinition } from "../../domain/harness";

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

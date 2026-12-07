import { afterEach, expect, it } from "vitest";
import type { HarnessDefinition } from "../../../domain/harness";
import {
  harnessSignInEvidence,
  rememberSignInEvidence,
} from "../../../services/acpHarnessDesktop";
import { draftHarness, newChatDefaultHarness } from "./newChatDraftNavigation";
import { harness as makeHarness } from "../../../test/__tests__/factories";

const harness = (
  id: string,
  installState: HarnessDefinition["installState"] = "available",
) =>
  makeHarness({
    id,
    name: id,
    description: "",
    installState,
    bindingId: installState === "available" ? `${id}-binding` : null,
  }) as HarnessDefinition;

const state = (
  harnesses: HarnessDefinition[],
  selectedHarnessId: string | null,
  harnessDiscoveryPhase: "ready" | "signInRequired" = "ready",
) => ({ harnesses, selectedHarnessId, harnessDiscoveryPhase });

afterEach(() => harnessSignInEvidence.clear());

it("starts a new chat on the last-used harness while it can start", () => {
  const harnesses = [harness("first"), harness("last-used")];
  expect(newChatDefaultHarness(state(harnesses, "last-used"))?.id).toBe(
    "last-used",
  );
});

it("starts a new chat on the first available harness when the last-used one cannot start", () => {
  const harnesses = [
    harness("missing", "notInstalled"),
    harness("first"),
    harness("last-used", "unavailable"),
  ];
  expect(newChatDefaultHarness(state(harnesses, "last-used"))?.id).toBe(
    "first",
  );
  expect(newChatDefaultHarness(state(harnesses, null))?.id).toBe("first");
});

it("passes over a harness Sage knows is signed out while another can start", () => {
  const harnesses = [harness("signed-out"), harness("other")];
  rememberSignInEvidence("signed-out-binding", 1, "signedOut");
  expect(newChatDefaultHarness(state(harnesses, "signed-out"))?.id).toBe(
    "other",
  );
  expect(newChatDefaultHarness(state(harnesses, null))?.id).toBe("other");
  // A refused turn counts too, and so does the selected harness's own
  // sign-in phase.
  rememberSignInEvidence("other-binding", 2, "refused");
  expect(
    newChatDefaultHarness(
      state(
        [harness("selected"), ...harnesses, harness("signed-in")],
        "selected",
        "signInRequired",
      ),
    )?.id,
  ).toBe("signed-in");
});

it("keeps the last-used harness when every available one is signed out", () => {
  const harnesses = [harness("first"), harness("last-used")];
  rememberSignInEvidence("first-binding", 1, "signedOut");
  rememberSignInEvidence("last-used-binding", 1, "signedOut");
  expect(newChatDefaultHarness(state(harnesses, "last-used"))?.id).toBe(
    "last-used",
  );
});

it("keeps a draft's own choice even when signed out, and replaces an unavailable one with a signed-in harness", () => {
  rememberSignInEvidence("chosen-binding", 1, "signedOut");
  const harnesses = [harness("chosen"), harness("other")];
  expect(draftHarness(state(harnesses, "chosen"), "chosen")?.id).toBe("chosen");
  expect(
    draftHarness(
      state([harness("gone", "unavailable"), ...harnesses], "gone"),
      "gone",
    )?.id,
  ).toBe("other");
});

it("passes over a harness that needs a Project root for a chat without a Project, but not for a Project chat", () => {
  const rooted = { ...harness("rooted"), requiresProjectRoot: true };
  const harnesses = [rooted, harness("other")];
  expect(newChatDefaultHarness(state(harnesses, "rooted"), true)?.id).toBe(
    "other",
  );
  expect(newChatDefaultHarness(state(harnesses, null), true)?.id).toBe("other");
  expect(newChatDefaultHarness(state(harnesses, "rooted"), false)?.id).toBe(
    "rooted",
  );
  expect(newChatDefaultHarness(state(harnesses, null), false)?.id).toBe(
    "rooted",
  );
  // As with signed-out harnesses: when every harness is passed over, the
  // last-used one is kept, and a lone root-requiring harness stays the
  // fallback.
  rememberSignInEvidence("other-binding", 1, "signedOut");
  expect(newChatDefaultHarness(state(harnesses, "other"), true)?.id).toBe(
    "other",
  );
  expect(newChatDefaultHarness(state([rooted], null), true)?.id).toBe("rooted");
});

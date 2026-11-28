import { mkdirSync } from "node:fs";
import { ensurePrivateDirectory } from "../../../scripts/lib/dev-live-state.mjs";
import { assertBinariesBuilt, paths } from "./backend";

export default function globalSetup() {
  assertBinariesBuilt();
  // The profile's run record holds a pairing code: private to this user.
  mkdirSync(paths.stateBase, { recursive: true });
  ensurePrivateDirectory(paths.stateBase);
  ensurePrivateDirectory(paths.stateParent);
  ensurePrivateDirectory(paths.state);
}

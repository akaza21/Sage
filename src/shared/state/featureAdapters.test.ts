import { describe, expect, it, vi } from "vitest";
import type { FeatureAdapters } from "./featureAdapters";

describe("featureAdapters", () => {
  it("throws FeatureAdapterNotRegisteredError naming the missing key before registration", async () => {
    vi.resetModules();
    const {
      assertFeatureAdaptersRegistered,
      FeatureAdapterNotRegisteredError,
      featureLoaders,
    } = await import("./featureAdapters");

    const keys = Object.keys(featureLoaders) as (keyof FeatureAdapters)[];
    expect(keys.length).toBeGreaterThan(0);
    expect(() => assertFeatureAdaptersRegistered()).toThrow(
      FeatureAdapterNotRegisteredError,
    );

    for (const key of keys) {
      let caught: unknown;
      try {
        featureLoaders[key]();
      } catch (error) {
        caught = error;
      }
      expect(caught).toBeInstanceOf(FeatureAdapterNotRegisteredError);
      expect(
        (caught as InstanceType<typeof FeatureAdapterNotRegisteredError>).key,
      ).toBe(key);
      expect((caught as Error).message).toContain(`"${key}"`);
    }
  });

  it("registers every FeatureAdapters key after store bootstrap and shell slot registration", async () => {
    vi.resetModules();
    const { assertFeatureAdaptersRegistered, featureLoaders } =
      await import("./featureAdapters");

    await import("../../app/store");
    const { registerShellWorkbenchSlots } =
      await import("../../shell/registerShellWorkbenchSlots");
    registerShellWorkbenchSlots();

    expect(() => assertFeatureAdaptersRegistered()).not.toThrow();
    const keys = Object.keys(featureLoaders) as (keyof FeatureAdapters)[];
    expect(keys.length).toBe(12);
  });
});

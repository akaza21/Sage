/** @type {import('dependency-cruiser').IConfiguration} */
module.exports = {
  forbidden: [
    {
      name: "no-circular",
      severity: "error",
      comment:
        "Circular imports inside src/ are forbidden; cut the cycle with a leaf module or an owner-registered seam.",
      from: {
        path: "^src/",
        pathNot: "\\.(?:test|spec|fixture)\\.[cm]?[jt]sx?$",
      },
      to: {
        circular: true,
        pathNot: "\\.(?:test|spec|fixture)\\.[cm]?[jt]sx?$",
      },
    },
    {
      name: "no-features-to-shell",
      severity: "error",
      comment:
        "Features must not import upward into src/shell/. Pass shared state via domain/shared modules or props.",
      from: {
        path: "^src/features/",
        pathNot: "\\.(?:test|spec|fixture)\\.[cm]?[jt]sx?$",
      },
      to: {
        path: "^src/shell/",
        pathNot: "\\.(?:test|spec|fixture)\\.[cm]?[jt]sx?$",
      },
    },
    {
      name: "domain-is-leaf",
      severity: "error",
      comment:
        "src/domain/ is the dependency leaf: it imports only other src/domain/ modules.",
      from: {
        path: "^src/domain/",
        pathNot: "\\.(?:test|spec|fixture)\\.[cm]?[jt]sx?$",
      },
      to: {
        path: "^src/",
        pathNot: "^src/domain/",
      },
    },
    {
      name: "shared-not-to-features",
      severity: "error",
      comment:
        "src/shared/ sits below features; features register into shared seams instead of shared importing them.",
      from: {
        path: "^src/shared/",
        pathNot: "\\.(?:test|spec|fixture)\\.[cm]?[jt]sx?$",
      },
      to: {
        path: "^src/features/",
      },
    },
    {
      name: "shared-not-to-app",
      severity: "error",
      comment:
        "src/shared/ sits below src/app/; app stores bind their reads into shared seams instead of shared importing them.",
      from: {
        path: "^src/shared/",
        pathNot: "\\.(?:test|spec|fixture)\\.[cm]?[jt]sx?$",
      },
      to: {
        path: "^src/app/",
      },
    },
    {
      name: "shared-not-to-shell",
      severity: "error",
      comment:
        "src/shared/ sits below src/shell/; shell registers into shared seams instead of shared importing it.",
      from: {
        path: "^src/shared/",
        pathNot: "\\.(?:test|spec|fixture)\\.[cm]?[jt]sx?$",
      },
      to: {
        path: "^src/shell/",
        pathNot: "\\.(?:test|spec|fixture)\\.[cm]?[jt]sx?$",
      },
    },
    {
      name: "lower-layers-not-up",
      severity: "error",
      comment:
        "Lower layers (src/ui, src/ports, src/services, src/styles) must never import upward into src/features, src/app, or src/shell.",
      from: {
        path: "^src/(?:ui|ports|services|styles)/",
        pathNot: "\\.(?:test|spec|fixture)\\.[cm]?[jt]sx?$",
      },
      to: {
        path: "^src/(?:features|app|shell)/",
        pathNot: "\\.(?:test|spec|fixture)\\.[cm]?[jt]sx?$",
      },
    },
    {
      name: "no-cross-feature-deep",
      severity: "error",
      comment:
        "Cross-feature imports must go through the target feature's public index.ts barrel, never deep internal modules.",
      from: {
        path: "^src/features/([^/]+)/",
        pathNot: "\\.(?:test|spec|fixture)\\.[cm]?[jt]sx?$",
      },
      to: {
        path: "^src/features/[^/]+/",
        pathNot:
          "^src/features/$1/|^src/features/[^/]+/index\\.tsx?$|\\.(?:test|spec|fixture)\\.[cm]?[jt]sx?$",
      },
    },
    {
      name: "no-shell-app-feature-deep",
      severity: "error",
      comment:
        "Static imports from src/shell/ and src/app/ into features must stay at a feature's top-level public surface (src/features/<F>/*.ts(x)), never deep internal subdirectories (root store/style composition and lazy dynamic chunk facades are exempted).",
      from: {
        path: "^src/(?:shell|app)/",
        pathNot:
          "^src/app/(?:store\\.ts|storeTypes\\.ts|mountApp\\.tsx)$|\\.(?:test|spec|fixture)\\.[cm]?[jt]sx?$",
      },
      to: {
        path: "^src/features/[^/]+/.+/",
        pathNot: "\\.(?:test|spec|fixture)\\.[cm]?[jt]sx?$",
        dependencyTypesNot: ["dynamic-import"],
      },
    },
    {
      name: "app-not-to-features",
      severity: "error",
      comment:
        "src/app/ stays feature-agnostic outside root bootstrap and store composition (App.tsx, mountApp.tsx, store.ts, storeTypes.ts).",
      from: {
        path: "^src/app/",
        pathNot:
          "^src/app/(?:App\\.tsx|mountApp\\.tsx|store\\.ts|storeTypes\\.ts)$|\\.(?:test|spec|fixture)\\.[cm]?[jt]sx?$",
      },
      to: {
        path: "^src/features/",
        pathNot: "\\.(?:test|spec|fixture)\\.[cm]?[jt]sx?$",
      },
    },
  ],
  options: {
    doNotFollow: {
      path: "node_modules",
    },
    exclude: {
      path: "\\.(?:test|spec|fixture)\\.[cm]?[jt]sx?$|^src/test/",
    },
    tsPreCompilationDeps: true,
    tsConfig: {
      fileName: "tsconfig.json",
    },
    enhancedResolveOptions: {
      exportsFields: ["exports"],
      conditionNames: ["import", "require", "node", "default", "types"],
      mainFields: ["module", "main", "types", "typings"],
    },
  },
};

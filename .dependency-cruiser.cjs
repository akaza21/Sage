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
      name: "no-features-to-workbench",
      severity: "error",
      comment:
        "Features must not import upward into src/workbench/ (shell). Pass shared state via domain/shared modules or props.",
      from: {
        path: "^src/features/",
        pathNot: "\\.(?:test|spec|fixture)\\.[cm]?[jt]sx?$",
      },
      to: {
        path: "^src/workbench/",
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
      name: "shared-not-to-workbench",
      severity: "error",
      comment:
        "src/shared/ sits below src/workbench/; workbench registers into shared seams instead of shared importing it.",
      from: {
        path: "^src/shared/",
        pathNot: "\\.(?:test|spec|fixture)\\.[cm]?[jt]sx?$",
      },
      to: {
        path: "^src/workbench/",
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

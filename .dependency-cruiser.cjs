/** @type {import('dependency-cruiser').IConfiguration} */
module.exports = {
  forbidden: [
    {
      name: "no-circular",
      severity: "error",
      comment:
        "Circular imports inside src/ are ratcheted to zero via the known-violations baseline.",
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

import eslint from "@eslint/js";
import eslintComments from "@eslint-community/eslint-plugin-eslint-comments";
import reactHooks from "eslint-plugin-react-hooks";
import reactRefresh from "eslint-plugin-react-refresh";
import globals from "globals";
import tseslint from "typescript-eslint";

const reactNamespaceRestrictions = [
  {
    selector:
      "ImportDeclaration[source.value='react'] > ImportNamespaceSpecifier",
    message:
      "React namespace imports are forbidden; use named or default imports so desktop export validation is explicit.",
  },
  {
    selector:
      "ImportDeclaration[source.value='react/jsx-runtime'] > ImportNamespaceSpecifier",
    message:
      "React namespace imports are forbidden; use named JSX runtime imports so desktop export validation is explicit.",
  },
];

const sharedHelperRules = [
  {
    owner: "src/domain/guards.ts",
    selector:
      ":matches(FunctionDeclaration, VariableDeclarator)[id.name='isRecord']",
    message:
      "Import shared isRecord from src/domain/guards.ts instead of redeclaring it.",
  },
  {
    owner: "src/domain/errors.ts",
    selector:
      ":matches(FunctionDeclaration, VariableDeclarator)[id.name='errorMessage']",
    message:
      "Import shared errorMessage from src/domain/errors.ts instead of redeclaring it.",
  },
  {
    owner: "src/domain/errors.ts",
    selector:
      ":matches(FunctionDeclaration, VariableDeclarator)[id.name='boundedError']",
    message:
      "Import shared boundedError from src/domain/errors.ts instead of redeclaring it.",
  },
  {
    owner: "src/domain/text.ts",
    selector:
      ":matches(FunctionDeclaration, VariableDeclarator)[id.name='utf8ByteLength']",
    message:
      "Import shared utf8ByteLength from src/domain/text.ts instead of redeclaring it.",
  },
  {
    owner: "src/domain/text.ts",
    selector: "NewExpression[callee.name='TextEncoder']",
    message:
      "Use shared UTF-8 helpers from src/domain/text.ts instead of creating a new TextEncoder.",
  },
  {
    owner: "src/ports/nativeInvoke.ts",
    selector: "ImportExpression[source.value='@tauri-apps/api/core']",
    message:
      "Use invokeNative from src/ports/nativeInvoke.ts instead of importing @tauri-apps/api/core directly.",
  },
  {
    owner: "src/ports/nativeEvents.ts",
    selector: "ImportExpression[source.value='@tauri-apps/api/event']",
    message:
      "Use listenNative or loadNativeListen from src/ports/nativeEvents.ts instead of importing @tauri-apps/api/event directly.",
  },
  {
    owner: "src/features/chatSearch/chatSearchDomain.ts",
    selector:
      ":matches(FunctionDeclaration, VariableDeclarator)[id.name='isNonArrayRecord']",
    message:
      "Import isNonArrayRecord from src/features/chatSearch/chatSearchDomain.ts instead of redeclaring it.",
  },
];

// Each Tauri API module is imported only by its port; every other production
// module goes through that port.
const tauriImportPorts = [
  {
    name: "@tauri-apps/api/core",
    owner: "src/ports/nativeInvoke.ts",
    message:
      "Use invokeNative from src/ports/nativeInvoke.ts instead of importing @tauri-apps/api/core directly.",
  },
  {
    name: "@tauri-apps/api/event",
    owner: "src/ports/nativeEvents.ts",
    message:
      "Use listenNative or loadNativeListen from src/ports/nativeEvents.ts instead of importing @tauri-apps/api/event directly.",
  },
];

const restrictedTauriImports = (owner) => [
  "error",
  {
    paths: tauriImportPorts
      .filter((port) => port.owner !== owner)
      .map(({ name, message }) => ({ name, message })),
  },
];

const sharedHelperOwners = [
  ...new Set(sharedHelperRules.map((rule) => rule.owner)),
];

export default tseslint.config(
  {
    ignores: [
      ".claude/**",
      "**/dist/**",
      "tools/**",
      "output/**",
      "node_modules/**",
      "coverage/**",
      "local-evidence/**",
      "work/**",
      "**/target/**",
    ],
  },
  eslint.configs.recommended,
  ...tseslint.configs.recommended,
  {
    files: ["src/**/*.{js,jsx,ts,tsx}"],
    ignores: ["src/**/*.test.{ts,tsx}"],
    rules: {
      "no-restricted-globals": [
        "error",
        ...["confirm", "alert", "prompt"].map((name) => ({
          name,
          message:
            "Use Sage's in-app dialogs; native dialog globals are unsafe in Tauri.",
        })),
      ],
      "no-restricted-properties": [
        "error",
        ...["window", "globalThis", "self"].flatMap((object) =>
          ["confirm", "alert", "prompt"].map((property) => ({
            object,
            property,
            message:
              "Use Sage's in-app dialogs; native dialog globals are unsafe in Tauri.",
          })),
        ),
      ],
    },
  },
  {
    plugins: {
      "@eslint-community/eslint-comments": eslintComments,
    },
    rules: {
      "no-restricted-syntax": ["error", ...reactNamespaceRestrictions],
      "@eslint-community/eslint-comments/require-description": [
        "error",
        { ignore: ["eslint-enable", "global"] },
      ],
    },
  },
  {
    files: ["src/**/*.{ts,tsx}"],
    ignores: [
      "src/**/*.{test,spec,fixture}.{ts,tsx}",
      ...tauriImportPorts.map(({ owner }) => owner),
    ],
    rules: {
      "no-restricted-imports": restrictedTauriImports(),
    },
  },
  ...tauriImportPorts.map(({ owner }) => ({
    files: [owner],
    rules: {
      "no-restricted-imports": restrictedTauriImports(owner),
    },
  })),
  {
    files: ["src/**/*.{ts,tsx}"],
    ignores: ["src/**/*.{test,spec,fixture}.{ts,tsx}"],
    rules: {
      "no-restricted-syntax": [
        "error",
        ...reactNamespaceRestrictions,
        ...sharedHelperRules.map(({ selector, message }) => ({
          selector,
          message,
        })),
      ],
    },
  },
  ...sharedHelperOwners.map((owner) => ({
    files: [owner],
    rules: {
      "no-restricted-syntax": [
        "error",
        ...reactNamespaceRestrictions,
        ...sharedHelperRules
          .filter((rule) => rule.owner !== owner)
          .map(({ selector, message }) => ({ selector, message })),
      ],
    },
  })),
  {
    files: ["**/*.{js,mjs,cjs}"],
    languageOptions: {
      globals: globals.node,
    },
  },
  {
    files: ["src/**/*.{ts,tsx}"],
    ignores: [
      "src/**/*.{test,spec,fixture}.{ts,tsx}",
      "src/react-import-policy-fixture.ts",
    ],
    languageOptions: {
      parserOptions: {
        projectService: true,
        tsconfigRootDir: import.meta.dirname,
      },
    },
    rules: {
      "@typescript-eslint/no-floating-promises": "error",
    },
  },
  {
    files: ["**/*.{ts,tsx}"],
    languageOptions: {
      globals: {
        ...globals.browser,
        ...globals.node,
      },
    },
    plugins: {
      "react-hooks": reactHooks,
      "react-refresh": reactRefresh,
    },
    rules: {
      ...reactHooks.configs.recommended.rules,
      "react-refresh/only-export-components": [
        "warn",
        { allowConstantExport: true },
      ],
      "@typescript-eslint/consistent-type-imports": "error",
      "@typescript-eslint/no-unused-vars": [
        "error",
        { argsIgnorePattern: "^_", varsIgnorePattern: "^_" },
      ],
    },
  },
);

# Browser UI verification suite

This Playwright suite verifies Sage's browser-rendered UI against structural,
layout, accessibility, and responsive invariants. It loads the Vite application
in `ui-fixture` mode and installs bounded, deterministic fixture state through
`fixtures/visualScenarios.ts`. The fixture is not imported by production code
and does not replace native desktop acceptance.

## Structure

Specs are organized by surface and composed from shared, mode-neutral browser
primitives:

| Surface      | Playwright specs                                                                                                               | Fixture owner                                |
| ------------ | ------------------------------------------------------------------------------------------------------------------------------ | -------------------------------------------- |
| Agent        | `agent.visual.ts` (single/dual/long Chat, activity, image, child activity, pickers, keyboard focus, forced colors, zoom)       | `fixtures/surfaces/agentVisualFixtures.ts`   |
| Editor shell | `editor.visual.ts` (Explorer, Find, Settings, Source Control, welcome, narrow/forced-colors/zoom)                              | `fixtures/surfaces/editorVisualFixtures.ts`  |
| Editor tools | `editor-tools.visual.ts` (Search, Problems, Outline, control states, focus/selection/resizer styling, row containment at zoom) | `fixtures/surfaces/editorVisualFixtures.ts`  |
| Resources    | `resource.visual.ts` (File, Diff, Preview, right-pane resource shell, follow/pin state, cross-mode parity)                     | `fixtures/surfaces/resourceVisualFixtures.ts` |
| Recovery     | `recovery.visual.ts` (failed/error and waiting/running Turn states, reduced motion)                                            | `fixtures/surfaces/recoveryVisualFixtures.ts` |

Focused feature and geometry specs (composer controls, markdown/code answers,
annotations, side chat, fork/rewind, turn navigator, find-in-chat, browser
preview chrome, terminal dock, and typography/motion invariants) live alongside
those surface suites under `tests/ui/`.

Shared browser helpers live in `shared/visualBrowserPrimitives.ts` (fixed clock,
workbench layout setup, navigation, font/reflow settlement, chat projection and
transcript settlement, viewport-overflow probe, and `expectSurfaceRendered`). It
owns no scenario registry, mode branches, or surface assertions. Surface-specific
landmarks and helpers live in `agentVisualHelpers.ts`, `editorVisualHelpers.ts`,
and `resourceVisualHelpers.ts`.

Fixture truth is layered across:

- `fixtures/visualScenarioTypes.ts` (scenario names, modes, and disjoint surface slices)
- `fixtures/visualScenarioCatalog.ts` (ordered catalogue and `scenarioSurface`)
- `fixtures/visualFixtureIds.ts`, `fixtures/visualItemBuilders.ts`, `fixtures/visualChatPages.ts`, `fixtures/visualDocumentFixtures.ts`, `fixtures/visualWorkbenchState.ts`, and `fixtures/visualScenarioShell.ts`
- `fixtures/visualScenarios.ts` (single dynamically consumed entrypoint exposing `installVisualScenario`)
- `fixtures/visualScenarioOwnership.test.ts` (Vitest proof that scenario slices stay explicit, disjoint, complete, and duplicate-free)

## Commands

```bash
npx playwright install chromium
npm run test:ui
```

Tests run serially with a fixed clock, locale, UTC timezone, font wait, and
explicit transcript settlement. Assertions verify rendered DOM structure,
landmarks, computed styles, geometry/bounding boxes, accessibility roles and
focus behavior, and document-level horizontal overflow rather than OS-specific
pixel snapshots. Failure artifacts and Playwright error context are written
under `output/playwright/`, which is ignored by Git.

## Coverage

| Area          | Browser verification                                                                                                                                                                     |
| ------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Agent         | Single Chat, dual Chat, measured-width focused-Chat fallback, bounded 14-turn transcript, Thought/Plan/tool/usage/error/unknown activity cards, inline images, child-activity hierarchy  |
| Editor        | Explorer and active-file restoration, action menus with keyboard/dialog focus handoff, welcome view, in-file Find/Replace, Settings, Search, Source Control, Problems, Outline, CodeMirror |
| Resources     | Agent File, Agent Diff, safe inline image, loopback Preview, collapsed/expanded resource toggle, loading/error states, cross-mode File/Diff token parity, Follow latest / pinned state   |
| Recovery      | Failed Turn with retry, waiting/running Turn states, reduced motion                                                                                                                      |
| Accessibility | Forced colors, reduced motion, keyboard focus-visible rings, keyboard-opened resources with focus return, announced status/alert notices, accessible labels and disclosure navigation     |
| Responsive    | 720x560 narrow viewport and 1380x880 emulated at 200% zoom (`devicePixelRatio === 2`, 690 CSS-px effective width) with no horizontal overflow                                            |

## Scope and limits

- `@playwright/test` is a dev-only dependency and is not part of the Vite
  production bundle.
- Fixtures exercise real React surfaces and stores, not Tauri IPC commands,
  native dialogs, WebView lifecycle, or signed desktop packages.
- Native desktop verification, macOS packaging, and OS assistive-technology
  checks remain outside this browser suite.

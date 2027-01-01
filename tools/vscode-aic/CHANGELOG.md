# Changelog

All notable changes to the Liyana VS Code extension are documented in this file.

## [0.2.0] - Unreleased

### Changed

- The extension and its file icons now use the gold pen and blue L of the official Liyana icon.
- AICore is now called Liyana. The extension keeps its identifier `keaz.aic-language-tools`, so it updates as before. Files with the ending `.liy` have the language `liyana`, and the settings, the commands and the debugger have this name. The former names still work: `.aic`, `aic.*` in the settings and in key bindings, and `"type": "aic"` in `launch.json`. The README has the list.
- The extension looks for the program `liyana`, and for `aic` when only an older compiler is there.
- The scopes of the grammar end in `.liyana`. Your own color rules for scopes with `.aic` need the new ending.

### Added

- A click next to a line sets a breakpoint. Before, VS Code allowed this only with the setting `debug.allowBreakpointsEverywhere`.

- TextMate grammar coverage for Liyana attributes (`#[...]`), char literals, template strings, and newer language keywords.
- Highlighting and a snippet for effect declarations (`effect db;`).
- Highlighting of strings, chars, comments, braces and other f-strings between the braces of an f-string, also of strings between `\"`; and of raw strings, multiline strings and block comments.
- Snippets for route/extractor/validation attributes and corrected attribute-test function snippets.
- The setting `liyana.hover.ownership`: the hover of a function says what a call can cost.

### Fixed

- The settings `liyana.inlayHints.*` reach the language server. Before, they had no effect.
- The package has the modules that the extension needs. Before, the language server did not start after an install from the file.

## [0.1.3] - 2026-03-01

### Added

- Language-level file icons for `.aic` files in Explorer.
- Integration test coverage that verifies `.aic` file icon contribution assets are packaged.

### Changed

- Extension now auto-restarts the language server when `aic.server.path`, `aic.server.args`, or `aic.trace.server` changes.
- Debug pre-launch build for `.aic` programs now runs asynchronously with a cancellable progress notification to avoid blocking the extension host.

## [0.1.2] - 2026-02-24

### Added

- Auto-import completion edits for unimported module symbols.
- Call hierarchy support in the extension/LSP surface.
- Folding ranges and semantic selection ranges.
- Integration test coverage for extension activation and LSP contracts.
- Marketplace packaging metadata, icon, screenshots, and publish workflow.

## [0.1.1] - 2026-02-24

### Added

- Inlay hints for inferred types/effects/contracts.
- Semantic highlighting scopes and modifiers.
- Status bar diagnostics and inline error lens rendering.

## [0.1.0] - 2026-02-24

### Added

- Initial AICore VS Code extension with language configuration, grammar, and LSP wiring.

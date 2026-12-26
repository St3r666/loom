# Modules and imports

Modules let a Loom project split declarations across `.lm` files, expose selected items with `pub`, and call them through the local import name. `loomc` resolves imports deterministically, rejects cycles, private access, and missing files with `E0601`, `E0602`, and `E0603`, and mangles imported symbols with a path-derived prefix so emitted C11 is identical across machines.

## Sub-features

- `mod-import-project` resolves `import "dir/mod"` against the project root and binds the final segment as the local name.
- `mod-import-relative` resolves `import "./sibling"` and `import "../parent"` against the importing file, rejecting escapes outside the project root.
- `mod-pub-access` exposes `pub fn`, `pub struct`, `pub enum`, `pub interface`, and `pub` methods through `mod.sym` and rejects non-`pub` access with `E0602`.
- `mod-cycle-e0601` rejects direct and indirect import cycles with `E0601` and prints the cycle chain.
- `mod-private-e0602` rejects cross-module calls and type uses of private items with `E0602`.
- `mod-missing-e0603` rejects missing modules, absolute paths, drive prefixes, backslash separators, and explicit `.lm` or other suffixes with `E0603`.
- `mod-mangling-deterministic` emits `loom_mod_<hash12>_` prefixed symbols whose hash depends only on the project-relative module path and produces identical `emit-c` output from two scratch directories.
- `mod-cli-integration` wires modules through `check`, `emit-c`, `build`, `run`, `fmt`, and `test`, including directory roots and deduplicated module tests.

## How to get to it (user POV)

- Write `import "notes"` or `import "./local"` at the top of a `.lm` file.
- Mark declarations `pub` in the imported module and call them as `notes.load()`, `notes.Note { ... }`, or `enummod.Shape.Circle(3)`.
- Run `loomc check`, `loomc emit-c`, `loomc build`, `loomc run`, `loomc fmt`, or `loomc test` on the root file or project directory.
- Watch for `E0601`, `E0602`, or `E0603` in text or `--format json` diagnostics when an import is invalid.

## Driving it with loom_desktop_verify

Preconditions:

- `loomc doctor --json` reports `"milestone": "m5"` (`m5_compiler_ready` is `true` in `doctor`).
- A strict C11 compiler is available through `loomc doctor`.
- The runner creates its multi-file fixtures inside `<scratch>/loom-desktop-verify-<run-id>/` so the repository stays unchanged.

- **Project and relative imports with dot access.** Case `m5_mod_import_basic` runs `loomc check --format json` and `loomc run` on a root file importing a project module and a relative module. Exit code is `0`, stdout matches the expected sum and string, and no diagnostic is emitted.
- **Import cycle.** Case `m5_mod_cycle_e0601` compiles two modules that import each other. Exit code is `1`, JSON diagnostics contain `E0601` with a positive line and column, and `loomc build` creates no output binary.
- **Private access.** Case `m5_mod_private_e0602` calls a non-`pub` function in an imported module. Exit code is `1` and JSON diagnostics contain `E0602`.
- **Missing and malformed imports.** Case `m5_mod_missing_e0603` imports a nonexistent module, then an absolute path and a `..` escape. Each run exits `1` with `E0603`.
- **Deterministic mangling.** Case `m5_mod_emit_c_deterministic` runs `loomc emit-c` from two different working directories over identical relative project layouts. Both outputs have the same SHA-256 digest, contain `loom_mod_<12 hex>_` symbols for imported modules, and root `main` symbols stay unprefixed.
- **CLI integration.** Case `m5_mod_cli_integration` runs `loomc fmt --check`, `loomc fmt`, `loomc test` on a directory with a module test, and `loomc build` plus direct execution of the binary. Each step exits as documented and the built binary runs from a clean directory.
- **Feature driver.** Run `python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py run-feature modules-and-imports --run-id <run-id>`. All six cases record `PASS` in `manifest.json`; while `loomc` reports `m4`, all six record `UNMET_PRECONDITION` and the command exits `1`.

## Gotchas

- Root module symbols keep M0 to M4 names. Only imported modules get `loom_mod_<hash12>_`; asserting a prefix on `main` or root helpers fails the determinism check.
- The mangling hash uses the project-relative module path, not the absolute file path. Moving the checkout to another directory must not change emitted C11.
- Two imports binding the same local name, or a binding colliding with a local top-level item, is `E0103`, not `E0603`. Do not fold that into the missing-module oracle.
- `loomc test` runs a module's `test` blocks once per canonical module and prefixes non-root names with `<module path>::`. Counting duplicate module tests as failures breaks the dedup oracle.
- `import "../x"` can be valid relative syntax yet still escape the project root; that escape is `E0603`.
- A compiler at `m4` reports `E0001` or `E0102` on `import` syntax. That is an `UNMET_PRECONDITION`, not a feature failure; never assert `E0601` against an `m4` binary.

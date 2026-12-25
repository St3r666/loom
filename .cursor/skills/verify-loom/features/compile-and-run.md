# Compile and run

Compile and run let a user check a `.lm` program, emit deterministic C11 source, build a standalone native executable under strict C11 warnings-as-errors, and run the program with faithful stdout, stderr, and exit-code forwarding.

## Sub-features

- `compile-check-valid` validates a correct `.lm` file with `--format json` and exits `0`.
- `compile-emit-c-deterministic` emits byte-identical C11 across two independent scratch runs.
- `compile-build-and-exec` compiles a `.lm` file into a standalone native binary on disk and runs that binary directly.
- `compile-run-direct` builds and executes a `.lm` program in one command and cleans its temporary build directory.
- `compile-run-exit-code` forwards a non-zero exit code returned by `main()` without masking it as `0` or `1`.

## How to get to it (user POV)

- Run `loomc check --format json <file.lm>`.
- Run `loomc emit-c <file.lm> -o <out.c>`.
- Run `loomc build <file.lm> -o <out_bin>` and then execute `<out_bin>`.
- Run `loomc run <file.lm>`.

## Driving it with loom_verify

Preconditions:

- `python .cursor/skills/verify-loom/scripts/loom_verify.py doctor` exits `0` with `"c11_strict": true`.
- Fixtures `fixtures/m0_ok_basic.lm`, `fixtures/m0_ok_borrow_and_move.lm`, and `fixtures/m0_ok_nonzero_exit.lm` exist unchanged.

- **JSON check on valid source.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_ok_basic.lm`. Exit code is `0` and stdout parses to `{"ok":true,"diagnostics":[]}`.
- **Deterministic C11 emission.** Run `loomc emit-c .cursor/skills/verify-loom/fixtures/m0_ok_borrow_and_move.lm -o <scratch>/run1/out.c` and again to `<scratch>/run2/out.c`. Both exit `0`, both files contain `#include <stdint.h>` and `loom_box_int_drop`, and their SHA-256 digests match identically.
- **Native build and independent execution.** Run `loomc build .cursor/skills/verify-loom/fixtures/m0_ok_basic.lm -o <scratch>/basic_bin(.exe)` and then execute `<scratch>/basic_bin(.exe)` directly. Build exits `0`, output binary exists on disk, execution exits `0`, and stdout equals `55`.
- **Direct run with owned heap memory.** Run `loomc run .cursor/skills/verify-loom/fixtures/m0_ok_borrow_and_move.lm`. Exit code is `0` and stdout equals `42`.
- **Non-zero exit forwarding.** Run `loomc run .cursor/skills/verify-loom/fixtures/m0_ok_nonzero_exit.lm`. Exit code is `7` and stdout equals `7`.
- **Suite driver.** Run `python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature compile-and-run --run-id <run-id>`. All five sub-features record `PASS` and preserve `emitted.c` and `emitted.sha256` under `artifacts/verify-loom/<run-id>/`.

## Gotchas

- `loomc check` passing does not prove C11 codegen is valid or warning-free. Always pair `check` with `build` or `run`.
- Windows native binaries require `.exe` extension in `-o <out_bin>` when executed directly by `CreateProcess`.
- `loomc run` returns exit code `1` for Loom compile errors and `2` for toolchain errors. A test that expects a program exit code must use a distinct code (such as `7`) to avoid ambiguity with compiler errors.

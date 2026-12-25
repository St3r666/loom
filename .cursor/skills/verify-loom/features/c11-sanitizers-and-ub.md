# C11 sanitizers and UB

C11 sanitizers and UB verify that generated C11 compiles with zero warnings under strict flags, respects explicit sanitizer requests without silent downgrade, passes runtime memory checks available on the host, survives malformed fuzz inputs without compiler panics, and proves the verifier itself catches broken code.

## Sub-features

- `c11-strict-warnings-as-errors` builds a heap-allocating Loom program through strict C11 flags (`/std:c11 /W4 /WX` on MSVC or `-std=c11 -Wall -Wextra -Werror -pedantic-errors` on Clang/GCC).
- `c11-runtime-check-available` compiles and executes `m0_ok_borrow_and_move.lm` under every sanitizer reported `true` by `loomc doctor --json` (`address`, `undefined`, `rtc`), and explicitly records unavailable sanitizers as `SKIPPED_ENV`.
- `c11-no-silent-sanitizer-downgrade` verifies that forcing an unsupported `--sanitize` mode exits `2` with an explicit error instead of silently compiling with `--sanitize none`.
- `c11-compiler-crash-freedom` runs `loomc check` on deeply nested (`m0_fuzz_deep_nesting.lm`) and invalid-UTF-8 inputs and verifies clean `E0001`/`E0002` exit `1` with zero exit-`101` panics.
- `c11-negative-control-meta` proves via `loom_verify.py self-check-negative` that the verifier fails loudly when an execution oracle or diagnostic expectation breaks.

## How to get to it (user POV)

- Run `loomc build --sanitize <mode> <file.lm> -o <out_bin>` and execute `<out_bin>`.
- Run `loomc check --format json <malformed.lm>`.
- Run `python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature c11-sanitizers-and-ub --run-id <run-id>`.
- Run `python .cursor/skills/verify-loom/scripts/loom_verify.py self-check-negative --run-id <run-id>-neg`.

## Driving it with loom_verify

Preconditions:

- `python .cursor/skills/verify-loom/scripts/loom_verify.py doctor --json` exits `0` with `"c11_strict": true`.
- Fixtures `fixtures/m0_ok_borrow_and_move.lm` and `fixtures/m0_fuzz_deep_nesting.lm` exist.

- **Strict C11 build.** Run `loomc build .cursor/skills/verify-loom/fixtures/m0_ok_borrow_and_move.lm -o <scratch>/strict_bin(.exe)` and run `<scratch>/strict_bin(.exe)`. Build exits `0` with zero warnings and execution outputs `42` with exit `0`.
- **Available runtime checks.** For each mode in `address`, `undefined`, `rtc`: if `doctor.json` reports `true`, run `loomc run --sanitize <mode> .cursor/skills/verify-loom/fixtures/m0_ok_borrow_and_move.lm` and assert exit `0` and stdout `42`; if `false`, record `SKIPPED_ENV` with the missing capability.
- **No silent downgrade.** Pick one sanitizer reported `false` by `doctor.json` (if any exist) and run `loomc build --sanitize <unsupported> .cursor/skills/verify-loom/fixtures/m0_ok_basic.lm -o <scratch>/bad_san(.exe)`. Assert exit code `2` and no binary created.
- **Deep nesting crash freedom.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fuzz_deep_nesting.lm`. Exit code is `1` (never `101`), stderr contains no `panicked at`, and JSON diagnostics contain `E0002`.
- **Invalid UTF-8 crash freedom.** Write raw bytes `0xff 0xfe 0xfd` to `<scratch>/invalid_utf8.lm` and run `loomc check --format json <scratch>/invalid_utf8.lm`. Exit code is `1` (never `101`) and JSON diagnostics contain `E0001`.
- **Negative-control meta-check.** Run `python .cursor/skills/verify-loom/scripts/loom_verify.py self-check-negative --run-id <run-id>-neg`. Exit code is `0` only if every intentionally broken probe caused the verifier to return `FAIL`.

## Gotchas

- Windows MSVC installations without the "C++ AddressSanitizer" optional component report `"address": false, "undefined": false, "thread": false, "rtc": true`. Running `c11-sanitizers-and-ub` on that host executes `/RTC1` and marks ASan/UBSan as `SKIPPED_ENV`. Install LLVM `clang` or Visual Studio ASan to promote `address` and `undefined` to `PASS`.
- Never treat an exit code of `1` on a fuzz input as a pass without also checking that stderr contains no Rust panic text and exit code is not `101`.

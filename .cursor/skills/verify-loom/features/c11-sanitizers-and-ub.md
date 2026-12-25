# C11 sanitizers and UB

C11 sanitizers and UB verify that generated C11 compiles with zero warnings under strict flags, traps deterministically on runtime signed integer overflow and division by zero without invoking C11 undefined behavior, enforces explicit sanitizer flags without silent downgrade, runs every host-supported sanitizer honestly, survives malformed fuzz inputs without compiler crashes, and proves the verifier itself catches injected breaks.

## Sub-features

- `c11-strict-warnings-as-errors` builds a heap-allocating Loom program through strict C11 flags (`/std:c11 /W4 /WX` on MSVC or `-std=c11 -Wall -Wextra -Werror -pedantic-errors` on Clang/GCC).
- `c11-trap-signed-overflow` runs `m0_trap_signed_overflow.lm` (runtime `INT64_MAX + 1` via `BoxInt`) and verifies exit code `102` and `loom: integer overflow` on stderr.
- `c11-trap-div-by-zero` runs `m0_trap_div_by_zero.lm` (runtime `10 / 0` via `BoxInt`) and verifies exit code `102` and `loom: division by zero` on stderr.
- `c11-trap-int-min-neg` runs `m0_trap_int_min_neg.lm` (runtime `-INT64_MIN` via `BoxInt`) and verifies exit code `102` and `loom: integer overflow` on stderr.
- `c11-sanitize-address` compiles and runs `m0_ok_drop_order_and_reinit.lm` under `--sanitize address` when supported by `doctor.json`, else records `SKIPPED_ENV`.
- `c11-sanitize-undefined` compiles and runs `m0_ok_drop_order_and_reinit.lm` and `m0_trap_signed_overflow.lm` under `--sanitize undefined` when supported by `doctor.json`, else records `SKIPPED_ENV`.
- `c11-sanitize-rtc` compiles and runs `m0_ok_drop_order_and_reinit.lm` under MSVC `--sanitize rtc` (`/Od /RTC1`) when supported by `doctor.json`, else records `SKIPPED_ENV`.
- `c11-no-silent-sanitizer-downgrade` verifies that forcing an unsupported `--sanitize` mode exits `2` with no binary created.
- `c11-fuzz-deep-nesting` runs `loomc check` on `m0_fuzz_deep_nesting.lm` and verifies clean `E0002` exit `1` with zero crash/panic.
- `c11-fuzz-invalid-utf8` runs `loomc check` on invalid UTF-8 bytes and verifies clean `E0001` exit `1` with zero crash/panic.
- `c11-negative-control-meta` proves via `loom_verify.py self-check-negative` that the verifier catches 11 injected breaks (wrong stdout, missing error, wrong error code, corrupt evidence, schema-incomplete manifest, artifact path escape, omitted drop sabotage, stale fingerprint with newer mtime, PASS exit-code contradiction, failed doctor in PASS bundle, and unhashable enum value without traceback).

## How to get to it (user POV)

- Run `loomc run <trap-fixture.lm>` to verify runtime safety traps (`exit 102`).
- Run `loomc build --sanitize <mode> <file.lm> -o <out_bin>` and execute `<out_bin>`.
- Run `loomc check --format json <malformed.lm>`.
- Run `python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature c11-sanitizers-and-ub --run-id <run-id>`.
- Run `python .cursor/skills/verify-loom/scripts/loom_verify.py self-check-negative --run-id <run-id>-neg`.

## Driving it with loom_verify

Preconditions:

- `python .cursor/skills/verify-loom/scripts/loom_verify.py doctor --json` exits `0` with `"c11_strict": true` and `"fingerprint_match": true`.
- Fixtures `m0_ok_drop_order_and_reinit.lm`, `m0_trap_signed_overflow.lm`, `m0_trap_div_by_zero.lm`, `m0_trap_int_min_neg.lm`, and `m0_fuzz_deep_nesting.lm` exist.

- **Strict C11 build.** Run `loomc build .cursor/skills/verify-loom/fixtures/m0_ok_drop_order_and_reinit.lm -o <scratch>/strict_bin(.exe)` and run `<scratch>/strict_bin(.exe)`. Build exits `0` with zero warnings and execution outputs `50\n130` with exit `0`.
- **Runtime signed overflow trap.** Run `loomc run .cursor/skills/verify-loom/fixtures/m0_trap_signed_overflow.lm`. Exit code is `102`, stdout is empty, and stderr contains `loom: integer overflow`.
- **Runtime divide-by-zero trap.** Run `loomc run .cursor/skills/verify-loom/fixtures/m0_trap_div_by_zero.lm`. Exit code is `102`, stdout is empty, and stderr contains `loom: division by zero`.
- **Runtime `INT64_MIN` negation trap.** Run `loomc run .cursor/skills/verify-loom/fixtures/m0_trap_int_min_neg.lm`. Exit code is `102`, stdout is empty, and stderr contains `loom: integer overflow`.
- **Available runtime checks.** For each mode in `address`, `undefined`, `rtc`: if `doctor.json` reports `true`, run `loomc run --sanitize <mode> .cursor/skills/verify-loom/fixtures/m0_ok_drop_order_and_reinit.lm` (and for `undefined`, also confirm `m0_trap_signed_overflow.lm` exits `102` cleanly with zero UBSan runtime error); if `false`, record `SKIPPED_ENV` with the missing capability.
- **No silent downgrade.** Pick one sanitizer reported `false` by `doctor.json` (if any exist) and run `loomc build --sanitize <unsupported> .cursor/skills/verify-loom/fixtures/m0_ok_basic.lm -o <scratch>/bad_san(.exe)`. Assert exit code `2` and no binary created.
- **Deep nesting crash freedom.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fuzz_deep_nesting.lm`. Exit code is `1`, no crash/panic code, and JSON diagnostics contain `E0002`.
- **Invalid UTF-8 crash freedom.** Write raw bytes `0xff 0xfe 0xfd` to `<scratch>/invalid_utf8.lm` and run `loomc check --format json <scratch>/invalid_utf8.lm`. Exit code is `1` and JSON diagnostics contain `E0001`.
- **Negative-control meta-check.** Run `python .cursor/skills/verify-loom/scripts/loom_verify.py self-check-negative --run-id <run-id>-neg`. Exit code is `0` only if all 11 injected breaks fail the underlying check cleanly without tracebacks.

## Gotchas

- Windows MSVC installations without the "C++ AddressSanitizer" optional component report `"address": false, "undefined": false, "thread": false, "rtc": true`. On that host, Loom's checked C11 arithmetic helpers still prove runtime overflow and divide-by-zero trapping (exit `102`), while host UBSan and ASan remain honestly recorded as `SKIPPED_ENV` rather than `PASS`.
- Runtime arithmetic trap fixtures intentionally route operands through `BoxInt` loads so a C compiler's constant folder (such as MSVC C4723 on literal `1 / 0`) cannot mask or bypass the runtime trap path.
- Exit code `102` is a defined Loom safety trap; exit code `101`, negative POSIX signals, and Windows NTSTATUS codes (`>= 0xC0000000`) remain compiler crashes and always fail verification.

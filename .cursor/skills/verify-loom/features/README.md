# Loom verification map

This directory is the maintained source for verifying the user-facing behavior and safety guarantees of Loom (`loomc`). Read this index before driving `loomc`, then open the matching feature file as the literal recipe.

## Baseline preconditions

- Build `loomc` from the repository root with `cargo build --bin loomc`.
- Verify `python .cursor/skills/verify-loom/scripts/loom_verify.py doctor --json` exits `0` with `"ok": true`, `"stale_binary": false`, and `"c11_strict": true`.
- Allocate a unique `--run-id` per run so scratch builds under `<temp>/loom-verify-<run-id>` and evidence under `artifacts/verify-loom/<run-id>/` never collide with another run.
- Keep fixtures under `.cursor/skills/verify-loom/fixtures/` read-only during verification runs; copy to scratch if a test mutates a source file.

## Driving conventions

- Start every recipe from a clean scratch directory for the chosen `--run-id`.
- Treat every command and diagnostic code (`E0xxx`) as literal.
- Use `--format json` whenever asserting compile-time diagnostics so assertions bind to error codes and line numbers instead of prose wording.
- Run `loom_verify.py cleanup <run-id>` and `loom_verify.py check-evidence artifacts/verify-loom/<run-id>` at the end of every run, including failed runs.

## Proof and skip reporting

- Every case record includes its feature ID, entry point, exact command, exit code, stdout, stderr, and evidence directory.
- Positive compilation proof requires both C11 emission and native binary execution, not `check` alone.
- Negative safety proof requires exit code `1`, the exact `E0xxx` code, a valid source span, and proof that `loomc build` produced no output binary.
- Report an environment-limited sanitizer check as `SKIPPED_ENV` with the missing capability from `doctor.json`. Never report `SKIPPED_ENV` as `PASS`.
- Report an unimplemented milestone feature as `UNMET_PRECONDITION` with the exact milestone and missing construct. Never weaken a journey to pass. All M0–M4 features are implemented in `loomc 1.0.0-m4`; only a compiler build reporting a lower milestone gates them.

## Feature entry contract

Each feature file starts with an H1 title and one paragraph describing the user-visible behavior. It then uses exactly four H2 sections in this order.

1. `Sub-features` lists short IDs with one line for each behavior.
2. `How to get to it (user POV)` lists every user entry point.
3. `Driving it with loom_verify` starts with `Preconditions:` and uses labeled bullets pairing each user action with an exact command and observable result.
4. `Gotchas` lists traps that can waste or invalidate a verification run.

Keep compiler internals out of the map. Name only CLI commands, flags, fixtures, exit codes, error codes, and observable artifacts.

## Features

- [CLI and doctor](./cli-and-doctor.md) (`M0`, active) covers version reporting, environment doctor probes, help, bad arguments, missing files, and exit code contracts.
- [Compile and run](./compile-and-run.md) (`M0`, active) covers `check`, deterministic `emit-c`, strict C11 `build`, native binary execution, and non-zero exit code forwarding.
- [Memory safety (MVS)](./memory-safety-mvs.md) (`M0` + `M1`, active) covers `in`/`inout`/`sink` modes, use-after-move (`E0201`), path-based Law of Exclusivity (`E0202`), borrow escape (`E0203`), definite initialization (`E0204`), immutability (`E0205`), call-site markers (`E0206`), structs/methods, recursive drops, `defer`, `String`, and `Vec[T]` with bounds traps.
- [Types and errors](./types-and-errors.md) (`M0`–`M3`, active) covers scalar/type diagnostics (`E0101`), honest post-v1 keyword gating (`E0501` via reserved `async`), active `M2` `enum`/`match`/`Option`/`Result`/`?`/`[T]` generics, and active `M3` implicit `interface` static bounds, fat-pointer dispatch, and `E0303`/`E0203` rejections.
- [Concurrency and races](./concurrency-and-races.md) (`M3`, active) covers `scope`, `spawn`, `chan[T]`, `select`, compile-time race rejection (`E0401`), and TSan/ASan stress runs.
- [C11 sanitizers and UB](./c11-sanitizers-and-ub.md) (`M0`, active + env-gated sanitizers) covers strict C11 warnings-as-errors, sanitizer runtime enforcement (no silent downgrade), MSVC `/RTC1` or Clang/GCC ASan/UBSan checks, crash-freedom fuzzing, and negative-control self-verification.
- [Tooling and stdlib](./tooling-and-stdlib.md) (`M4`, active) covers `Map[K, V]` lifecycle, generational `Pool[T]`/`Id[T]` safety, `extern "C"` FFI with `--link-c`, file I/O and CLI args, `loomc fmt [--check]`, `loomc test`, and the checked-in `examples/` showcase programs.

# Concurrency and races

Concurrency and races verify Go-style structured concurrency (`scope`, `spawn`, `chan[T]`, `select`) combined with MVS ownership transfer so channel sends move values without data races and illegal borrow captures across task boundaries fail at compile time.

## Sub-features

- `conc-m3-chan-ownership` (`M3` gated) sends owned values across `chan[T]` between spawned tasks and rejects using the sent value in the sender (`E0201`).
- `conc-m3-scope-read-borrow` (`M3` gated) allows read-only `in` captures inside `scope` and joins all child tasks before the scope exits.
- `conc-m3-reject-race-capture` (`M3` gated) rejects capturing `inout` or non-scoped borrows inside `spawn` with `E0401`.
- `conc-m3-select-and-close` (`M3` gated) verifies `select` dispatch and channel close draining without deadlock under a bounded timeout.
- `conc-m3-tsan-stress` (`M3` gated) runs a multi-producer multi-consumer stress program compiled with `--sanitize thread` and verifies zero ThreadSanitizer warnings.

## How to get to it (user POV)

- Run `loomc check --format json <concurrency-fixture.lm>` for compile-time race rejection (`E0401`).
- Run `loomc run --sanitize thread <concurrency-fixture.lm>` for runtime race verification on hosts with TSan.

## Driving it with loom_verify

Preconditions:

- Compiler milestone `M3` (`scope`, `spawn`, `chan[T]`, `select`) is implemented in `loomc`.
- For `conc-m3-tsan-stress`, `loomc doctor --json` reports `"sanitizers.thread": true` (Clang or GCC with TSan on Linux/macOS/WSL).

- **Gated M3 check.** Run `python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature concurrency-and-races --run-id <run-id>`. On `M0`–`M2` builds, every sub-feature reports `UNMET_PRECONDITION` and the command exits `1`.
- **Post-M3 execution.** Once `M3` lands, replace the gated stubs in `scripts/loom_verify.py` with the `m3_*.lm` fixtures, run under a bounded 15-second timeout per case, and require zero TSan reports on Linux/macOS CI (recording `SKIPPED_ENV` only on hosts where `sanitizers.thread` is `false`).

## Gotchas

- MSVC `cl.exe` does not ship ThreadSanitizer (`sanitizers.thread` is `false` on Windows MSVC). Concurrency PRs must verify TSan on a Linux or WSL Clang/GCC runner before declaring race freedom.
- Always enforce a hard per-process timeout when executing `chan`/`select` fixtures so a deadlock fails fast instead of hanging the verification run.

---
name: verify-loom
description: "Drive and verify the Loom compiler (loomc) and compiled C11 native binaries end to end: toolchain doctor, CLI contract, compile-time MVS memory safety, deterministic C11 emission, strict C11 build, sanitizer gates, crash freedom, and evidence preservation. Use before claiming any Loom compiler, spec, or runtime change works."
---

# Verify Loom

This skill verifies the Loom compiler (`loomc`) and the native binaries it compiles from `.lm` source files through C11. Read `features/README.md` before running a partial verification. Never substitute `cargo test` alone for end-to-end `loomc` verification.

## Coverage and honesty contract

- **Verified surface:** `loomc` CLI (`--version`, `doctor`, `check`, `emit-c`, `build`, `run`), emitted C11 source, and native compiled executables.
- **Covered compiler paths:** `crates/loomc/src/main.rs`, `ast.rs`, `lexer.rs`, `parser.rs`, `checker.rs`, `codegen.rs`, `toolchain.rs`, and `docs/SPEC.md`.
- **Active milestone:** `M0` (bootstrap compiler with `int`, `bool`, owned heap `BoxInt`, `in`/`inout`/`sink`, move tracking, Law of Exclusivity, deterministic `drop`, and strict C11 native compilation).
- **Precondition-gated milestones:** `M1` (structs, field disjointness, borrow-escape in composites, `defer`, `Vec`, `String`), `M2` (`enum`, exhaustive `match`, `Option`, `Result`, `?`, `[T]` generics), `M3` (implicit `interface`, `scope`/`spawn`/`chan`/`select`, TSan), `M4` (`fmt`, `test`, `extern "C"`, `Pool`/`Id`).
- **Sync commit:** `928b085` (update to the verified HEAD SHA immediately after proving a change against the covered compiler paths).

Every verification case ends in one of four explicit statuses:

1. `PASS`: the real `loomc` binary or compiled executable ran and matched its expected oracle.
2. `FAIL`: the observed output, exit code, diagnostic code, determinism hash, or artifact integrity broke the contract, or `loomc` panicked (exit code `101`).
3. `SKIPPED_ENV`: the host lacks an external toolchain capability (for example `ASan`, `UBSan`, or `TSan` runtime libraries). Never report `SKIPPED_ENV` as `PASS`.
4. `UNMET_PRECONDITION`: the mapped feature belongs to a milestone not yet implemented in `loomc`, or lacks a required fixture precondition. Never weaken a journey to turn `UNMET_PRECONDITION` into `PASS`.

## Launch

`loomc` is a short-lived CLI compiler with no long-running daemon. Launch builds the binary once from the repo root and allocates an isolated run ID so concurrent verification runs share no scratch files.

1. Ensure the Rust toolchain is active. On Windows hosts with a custom rustup directory, set `RUSTUP_HOME` and `CARGO_HOME` if `rustc --version` reports no default toolchain (for example `D:\rust\rustup` and `D:\rust\cargo`).
2. Build `loomc` from the repository root:

```powershell
cargo build --bin loomc
```

3. Confirm readiness by running the read-only doctor check before driving any feature:

```powershell
python .cursor/skills/verify-loom/scripts/loom_verify.py doctor
```

A build is ready only when `doctor` exits `0` and reports `"ok": true`, `"stale_binary": false`, and `"c11_strict": true`.

## Doctor

Run this read-only check first whenever a run fails unexpectedly or after rebuilding `loomc`:

```powershell
python .cursor/skills/verify-loom/scripts/loom_verify.py doctor --json
```

`doctor` verifies five conditions without mutating repository files:

- Git HEAD commit and working tree cleanliness.
- `loomc` binary existence, `--version`, and binary freshness against `crates/loomc/src/*.rs`.
- `loomc doctor --json` real C11 probe (`c11_strict`) and per-sanitizer compile-and-run probes (`address`, `undefined`, `thread`, `rtc`).
- Skill structural integrity: every feature linked from `features/README.md`, every fixture under `fixtures/`, and `references/evidence-schema.json` exist and parse cleanly.
- Writable scratch root (`LOOM_VERIFY_SCRATCH_ROOT` or OS temp dir) and evidence root (`artifacts/verify-loom/`).

If `stale_binary` is `true`, rebuild with `cargo build --bin loomc` before trusting any test result.

## Drive

Drive Loom through `scripts/loom_verify.py`, which invokes the real `loomc` subprocess and records every command, stdout, stderr, exit code, and emitted C11 artifact.

Run one mapped feature:

```powershell
python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature cli-and-doctor --run-id <run-id>
python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature compile-and-run --run-id <run-id>
python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature memory-safety-mvs --run-id <run-id>
python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature c11-sanitizers-and-ub --run-id <run-id>
```

Run the full milestone suite (default `--milestone m0`):

```powershell
python .cursor/skills/verify-loom/scripts/loom_verify.py run-suite --milestone m0 --run-id <run-id>
```

Run the negative-control meta-check to prove the verifier fails when an invariant breaks:

```powershell
python .cursor/skills/verify-loom/scripts/loom_verify.py self-check-negative --run-id <run-id>-neg
```

Inspect `features/README.md` for the complete list of mapped features, sub-features, preconditions, and gotchas:

- [CLI and doctor](./features/cli-and-doctor.md)
- [Compile and run](./features/compile-and-run.md)
- [Memory safety (MVS)](./features/memory-safety-mvs.md)
- [Types and errors](./features/types-and-errors.md)
- [Concurrency and races](./features/concurrency-and-races.md)
- [C11 sanitizers and UB](./features/c11-sanitizers-and-ub.md)

## Evidence

Every run writes a self-contained proof bundle to `artifacts/verify-loom/<run-id>/`:

- `manifest.json`: run metadata, git commit, `loomc` version, summary counts (`passed`, `failed`, `skipped_env`, `unmet_precondition`), and per-case records matching `references/evidence-schema.json`.
- `doctor.json`: exact snapshot of `doctor --json` taken at run start.
- `cases/<case-id>/cmd.txt`, `stdout.txt`, `stderr.txt`, `exit_code.txt`: verbatim subprocess transcript for each step.
- `cases/<case-id>/emitted.c` and `emitted.sha256`: deterministic C11 output for compile and determinism cases.

### Proof standards

1. **Real user path only.** Drive the compiled `loomc` binary on real `.lm` files. Do not call internal Rust functions or claim `cargo test` proves CLI or C11 behavior.
2. **Action and resulting state.** For `build`, assert both exit code `0`, output binary creation on disk, and execution of that built binary from a clean working directory.
3. **Negative-path proof.** For every MVS safety rejection (`E0201`, `E0202`, `E0203`, `E0205`, `E0206`), assert exit code `1`, the exact code in `--format json`, non-zero `line`/`column` spans, and confirm `loomc build` creates no output binary.
4. **Determinism proof.** Run `loomc emit-c` twice from two distinct scratch directories and require identical SHA-256 digests.
5. **No silent sanitizer downgrade.** When a sanitizer is unsupported on the host, verify that forcing `--sanitize <mode>` exits `2`, and record the gated sanitizer test as `SKIPPED_ENV`.
6. **Panic-free compiler.** Exit code `101` or `panicked at` in stderr fails the case immediately, even on malformed or deeply nested inputs.
7. **Evidence validation.** After cleanup, validate the proof bundle:

```powershell
python .cursor/skills/verify-loom/scripts/loom_verify.py check-evidence artifacts/verify-loom/<run-id>
```

## Cleanup

Cleanup deletes only the disposable scratch directory created for `<run-id>` (`<temp>/loom-verify-<run-id>`). It never kills processes by name and never deletes `artifacts/verify-loom/<run-id>/`.

```powershell
python .cursor/skills/verify-loom/scripts/loom_verify.py cleanup <run-id>
python .cursor/skills/verify-loom/scripts/loom_verify.py check-evidence artifacts/verify-loom/<run-id>
```

Run `cleanup <run-id>` after failed runs as well so temporary `.c`, `.obj`, and `.exe` binaries do not accumulate. Confirm `check-evidence` still exits `0` after `cleanup`.

## Helpers

`scripts/loom_verify.py` uses Python 3 standard library modules only and runs on Windows, Linux, and macOS.

| Subcommand | Purpose | Exit codes |
| :--- | :--- | :--- |
| `doctor [--json] [--loomc <path>]` | Read-only check of git rev, Rust, `loomc` freshness, C11/sanitizer probes, and skill structure. | `0` healthy, `1` unhealthy or stale binary |
| `run-feature <name> [--run-id <id>] [--loomc <path>]` | Run all cases in one mapped feature and write evidence to `artifacts/verify-loom/<run-id>/`. | `0` all cases PASS or SKIPPED_ENV, `1` any FAIL or UNMET_PRECONDITION |
| `run-suite [--milestone m0\|m1\|m2\|m3\|m4\|all] [--run-id <id>]` | Run doctor plus all mapped features for the selected milestone. | `0` all executed cases PASS or SKIPPED_ENV, `1` any FAIL or UNMET_PRECONDITION |
| `self-check-negative [--run-id <id>]` | Run intentional broken cases to prove the verifier detects regressions and exits non-zero internally. | `0` verifier caught all injected breaks, `1` verifier missed a break |
| `check-evidence <run-dir>` | Validate `manifest.json` structure, referenced case files, and zero compiler panics. | `0` valid evidence bundle, `1` missing or corrupt proof |
| `cleanup <run-id>` | Remove scratch temp directory for `<run-id>` and assert evidence bundle still exists. | `0` cleaned and evidence intact, `1` cleanup error or missing evidence |

## Maintenance

When implementing `M1`–`M4` features or changing `docs/SPEC.md` or `crates/loomc/src/`, run `/maintain-verification-skill` (and `/maintain-formal-verification-skill` for new safety invariants) to promote gated journeys from `UNMET_PRECONDITION` to active fixtures, re-prove end-to-end, and advance `Sync commit` to the verified HEAD SHA.

---
name: verify-loom
description: "Drive and verify the Loom compiler (loomc) and compiled C11 native binaries end to end: toolchain doctor, source-fingerprint freshness, CLI contract, compile-time MVS memory safety, behavioral drop-order tracing, checked arithmetic traps, deterministic C11 emission, strict C11 build, sanitizer gates, crash freedom, and evidence preservation. Use before claiming any Loom compiler, spec, or runtime change works."
---

# Verify Loom

This skill verifies the Loom compiler (`loomc`) and the native binaries it compiles from `.lm` source files through C11. Read `features/README.md` before running a partial verification. Never substitute `cargo test` alone for end-to-end `loomc` verification.

## Coverage and honesty contract

- **Verified surface:** `loomc` CLI (`--version`, `doctor`, `check`, `emit-c`, `build`, `run`, `fmt`, `test`), emitted C11 source, and native compiled executables.
- **Covered compiler paths:** `crates/loomc/build.rs`, `crates/loomc/Cargo.toml`, `crates/loomc/src/main.rs`, `ast.rs`, `lexer.rs`, `parser.rs`, `checker.rs`, `codegen.rs`, `concurrency.rs`, `toolchain.rs`, `specialize.rs`, `stdlib.rs`, `fmt.rs`, `test_runner.rs`, and `docs/SPEC.md`.
- **Active milestone:** `M4` (`loomc 1.0.0-m4` includes `Map[K, V]`, generational `Pool[T]`/`Id[T]`, `extern "C"` FFI with `--link-c`, CLI args (`args_len`/`args_get`), `file_read`/`file_write`, `assert`, `int_to_string`, `loomc fmt [--check]`, and `loomc test` alongside M0 `CLI`/`BoxInt`, M1 structs/methods/drops/`defer`/`String`/`Vec[T]`, M2 `enum`/`match`/`Option`/`Result`/`?`/generics, and M3 implicit interfaces plus structured concurrency, all lowering to strict C11 with source-fingerprint build identity).
- **Precondition-gated milestones:** none (`M0`–`M4` are implemented; a build reporting a lower milestone gates newer cases as `UNMET_PRECONDITION`).
- **Sync commit:** `8a13cf86f37eaf32c25042f74bd83ca158ec83db` (update to the verified compiler commit SHA immediately after proving a change against the covered compiler paths).

Every verification case ends in one of four explicit statuses:

1. `PASS`: the real `loomc` binary or compiled executable ran and matched its expected oracle.
2. `FAIL`: the observed output, exit code, diagnostic code, drop trace, trap message, determinism hash, or artifact integrity broke the contract, or `loomc` crashed/panicked (exit code `101`, negative POSIX signal, or Windows NTSTATUS `>= 0xC0000000`).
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

A build is ready only when `doctor` exits `0` and reports `"ok": true`, `"stale_binary": false`, `"fingerprint_match": true`, and `"c11_strict": true`.

## Doctor

Run this read-only check first whenever a run fails unexpectedly or after rebuilding `loomc`:

```powershell
python .cursor/skills/verify-loom/scripts/loom_verify.py doctor --json
```

`doctor` verifies five conditions without mutating repository files:

- Git HEAD commit and working tree cleanliness.
- `loomc` binary existence, `--version` (including `rev` and short `fp`), and **content-based freshness**: computes the canonical LF-normalized SHA-256 over `crates/loomc/Cargo.toml`, `crates/loomc/build.rs`, and `crates/loomc/src/*.rs` and requires an exact match against `source_fingerprint` embedded in `loomc doctor --json` (an mtime check alone is rejected).
- `loomc doctor --json` real C11 probe (`c11_strict`) and per-sanitizer compile-and-run probes (`address`, `undefined`, `thread`, `rtc`).
- Skill structural integrity: frontmatter in `SKILL.md`, every feature linked from `features/README.md` and `SKILL.md`, exact 4-H2 feature contract, all fixtures under `fixtures/`, and `references/evidence-schema.json`.
- Writable scratch root (`LOOM_VERIFY_SCRATCH_ROOT` or OS temp dir) and evidence root (`artifacts/verify-loom/`).

If `stale_binary` is `true` or `fingerprint_match` is `false`, rebuild with `cargo build --bin loomc` before trusting any test result.

## Drive

Drive Loom through `scripts/loom_verify.py`, which invokes the real `loomc` subprocess and records every command, stdout, stderr, exit code, and emitted C11 artifact.

Run one mapped feature (defaults to the active compiler milestone reported by `doctor`; features with zero cases in the active milestone run their gated cases and exit `1` with `UNMET_PRECONDITION`):

```powershell
python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature cli-and-doctor --run-id <run-id>
python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature compile-and-run --run-id <run-id>
python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature memory-safety-mvs --run-id <run-id>
python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature types-and-errors --run-id <run-id>
python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature c11-sanitizers-and-ub --run-id <run-id>
python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature tooling-and-stdlib --run-id <run-id>
```

Run the full milestone suite (defaults to the active compiler milestone reported by `doctor`, currently `m4`; use `--milestone all` to run every M0–M4 case):

```powershell
python .cursor/skills/verify-loom/scripts/loom_verify.py run-suite --milestone all --run-id <run-id>
```

Run the 11-probe negative-control meta-check to prove the verifier fails on broken oracles, schema-incomplete manifests, path-escaping artifacts, PASS oracle contradictions, failed doctor prerequisites, unhashable enum values, omitted drops, and newer-mtime stale binaries:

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
- [Tooling and stdlib](./features/tooling-and-stdlib.md)

## Evidence

Every run writes a self-contained proof bundle to `artifacts/verify-loom/<run-id>/`:

- `manifest.json`: run metadata, git commit, `loomc` version, summary counts (`passed`, `failed`, `skipped_env`, `unmet_precondition`), and per-case records conforming strictly to `references/evidence-schema.json`.
- `doctor.json`: exact snapshot of `doctor --json` taken at run start.
- `cases/<case-id>/cmd.txt`, `stdout.txt`, `stderr.txt`, `exit_code.txt`: verbatim subprocess transcript for each step.
- `cases/<case-id>/emitted.c` and `emitted.sha256`: deterministic C11 output for compile and determinism cases.

### Proof standards

1. **Real user path only.** Drive the compiled `loomc` binary on real `.lm` files. Do not call internal Rust functions or claim `cargo test` proves CLI or C11 behavior.
2. **Action and resulting state.** For `build`, assert exit code `0`, output binary creation on disk, and execution of that built binary from a clean working directory.
3. **Behavioral drop proof.** Prove deterministic `drop` order, owned return, reassignment drop, struct recursive reverse-field drops, `defer` ordering, per-iteration condition temporaries, `Vec` element/buffer drops, and zero-leak balance (`allocs == drops`, `live == 0`) with `LOOM_TRACE_DROPS=1` and exact ordered drop sequences (for example `m0_ok_drop_order_and_reinit.lm` and the `m1_ok_*` trace fixtures). Do not claim stdout alone proves drop behavior.
4. **Negative-path proof.** For every MVS safety rejection (`E0002` loop control, `E0201`, `E0202`, `E0203`, `E0204`, `E0205`, `E0206`, `E0303`, `E0401`), assert exit code `1`, the exact code in `--format json`, positive `line`/`column` spans, and confirm `loomc build` creates no output binary on reject.
5. **Runtime arithmetic and bounds safety proof.** Prove signed overflow (`INT64_MAX + 1`, `-INT64_MIN`), division by zero, and out-of-bounds `Vec` reads/writes trap deterministically with exit code `102` and the expected diagnostic on stderr (`loom: integer overflow`, `loom: division by zero`, `loom: index out of bounds`).
6. **Determinism proof.** Run `loomc emit-c` twice from two distinct scratch directories and require identical SHA-256 digests.
7. **No silent sanitizer downgrade.** When a sanitizer is unsupported on the host, verify that forcing `--sanitize <mode>` exits `2`, and record the gated sanitizer test as `SKIPPED_ENV`.
8. **Crash-free compiler.** Exit code `101`, negative POSIX signals, Windows NTSTATUS crash codes (`>= 0xC0000000`), or `panicked at` in stderr fail immediately.
9. **Schema, prerequisite, and confinement validation.** After cleanup, validate the proof bundle strictly against `references/evidence-schema.json`, requiring every artifact path to be relative and confined inside `artifacts/verify-loom/<run-id>/`, every `PASS` case to match its declared `expected_exit_code` and `expected_error_code`, and every `PASS` run's `doctor.json` to report `ok: true`, `stale_binary: false`, `fingerprint_match: true`, and `c11_strict: true`:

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
| `doctor [--json] [--loomc <path>]` | Read-only check of git rev, source-fingerprint binary freshness, C11/sanitizer probes, and skill structure. | `0` healthy, `1` unhealthy or stale binary |
| `run-feature <name> [--milestone ...] [--run-id <id>] [--loomc <path>]` | Run all cases in one mapped feature and write evidence to `artifacts/verify-loom/<run-id>/`. | `0` all cases PASS or SKIPPED_ENV, `1` any FAIL or UNMET_PRECONDITION |
| `run-suite [--milestone m0\|m1\|m2\|m3\|m4\|all] [--run-id <id>]` | Run doctor plus all mapped features for the selected milestone. | `0` all executed cases PASS or SKIPPED_ENV, `1` any FAIL or UNMET_PRECONDITION |
| `self-check-negative [--run-id <id>]` | Run 11 broken/sabotaged probes (oracle mismatch, schema tampering, path escape, PASS exit contradiction, stale doctor in PASS bundle, unhashable enum type, stripped drop call, stale fingerprint with newer mtime) to prove the verifier fails loudly. | `0` verifier caught all 11 injected breaks, `1` verifier missed any break |
| `check-evidence <run-dir>` | Validate `manifest.json` against the full `evidence-schema.json` contract, `PASS` oracle and doctor prerequisites, path confinement, referenced files, and zero compiler crashes. | `0` valid evidence bundle, `1` missing, contradictory, escaping, or corrupt proof |
| `cleanup <run-id>` | Remove scratch temp directory for `<run-id>` and assert evidence bundle still exists. | `0` cleaned and evidence intact, `1` cleanup error or missing evidence |

## Maintenance

When changing `docs/SPEC.md`, `crates/loomc/`, or `examples/`, update the feature map and `scripts/loom_verify.py` fixtures/cases, re-prove end-to-end with `run-suite --milestone all` and `self-check-negative`, keep gated journeys honest without weakening any journey, and advance `Sync commit` to the verified compiler commit SHA.

# Memory safety (MVS)

Memory safety enforces Loom's Mutable Value Semantics and non-escaping borrow rules at compile time and verifies deterministic LIFO drop ordering, owned returns, reassignment drops, and zero-leak balance at runtime through `LOOM_TRACE_DROPS=1`, while rejecting use-after-move, branch/loop move hazards, aliasing violations, borrow escapes, immutable mutations, and missing call-site markers before any binary is produced.

## Sub-features

- `mvs-valid-lifecycle` compiles and runs default `in` borrow reuse, `inout` mutation, `move` into `sink`, re-initialization after move, and verifies zero leaked `BoxInt` allocations (`live=0`) via `LOOM_TRACE_DROPS=1`.
- `mvs-drop-order-and-leak-balance` proves exact behavioral drop order across callee `sink` consumption, reassignment overwrite drop, nested block exit, owned return transfer, reverse-declaration LIFO scope exit (`#2 -> #1 -> #5 -> #6 -> #3 -> #4`), and `allocs=6 drops=6 live=0`.
- `mvs-reject-use-after-move` rejects reading or borrowing an owned value after `move` with `E0201`.
- `mvs-reject-branch-partial-move` rejects using an owned value after an `if` branch that moved it on one path without re-initialization (`E0201`).
- `mvs-reject-loop-move` rejects moving an outer owned value inside a `while` loop without re-initialization (`E0201`).
- `mvs-reject-exclusivity-inout-inout` rejects aliasing two `inout` arguments to the same binding with `E0202`.
- `mvs-reject-exclusivity-in-inout` rejects aliasing an `in` argument and an `inout` argument to the same binding with `E0202`.
- `mvs-reject-borrow-escape-move` rejects moving out of a borrowed parameter with `E0203`.
- `mvs-reject-immutable-inout` rejects passing an immutable `let` binding as `inout` with `E0205`.
- `mvs-reject-missing-marker` rejects passing an owned variable to a `sink` parameter without `move` with `E0206`.
- `mvs-no-binary-on-reject` proves `loomc build` emits no executable file when an MVS error occurs.
- `mvs-m1-struct-disjoint-and-escape` (`M1` gated) proves disjoint `inout p.x`/`inout p.y` passes while storing a borrow in a `struct` fails with `E0203` and `defer`/`drop` execute in LIFO order.

## How to get to it (user POV)

- Run `LOOM_TRACE_DROPS=1 loomc run <positive-fixture.lm>` to inspect exact allocation, LIFO drop order, and live-balance summary on stderr while stdout stays clean.
- Run `loomc check --format json <negative-fixture.lm>` on each compile-time safety fixture.
- Run `loomc build --format json <negative-fixture.lm> -o <scratch>/should_not_exist(.exe)` to confirm build aborts before codegen.

## Driving it with loom_verify

Preconditions:

- `python .cursor/skills/verify-loom/scripts/loom_verify.py doctor` exits `0` with `"fingerprint_match": true`.
- All M0 fixtures under `.cursor/skills/verify-loom/fixtures/m0_*` exist.
- For `mvs-m1-struct-disjoint-and-escape`, `loomc` must implement milestone `M1` (`struct` and `defer`). On `M0` builds, this sub-feature reports `UNMET_PRECONDITION`.

- **Valid MVS lifecycle with balance check.** Run `loomc run .cursor/skills/verify-loom/fixtures/m0_ok_borrow_and_move.lm` with `LOOM_TRACE_DROPS=1`. Exit code is `0`, stdout equals `42`, and stderr ends with `[loom-trace] summary allocs=2 drops=2 live=0` with no duplicate drop IDs.
- **Exact behavioral drop ordering.** Run `loomc run .cursor/skills/verify-loom/fixtures/m0_ok_drop_order_and_reinit.lm` with `LOOM_TRACE_DROPS=1`. Exit code is `0`, stdout equals `50\n130`, stderr records drop IDs in exact order `[2, 1, 5, 6, 3, 4]`, and summary reports `allocs=6 drops=6 live=0`.
- **Use-after-move.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fail_use_after_move.lm`. Exit code is `1` and JSON diagnostics contain code `E0201` with positive `line`/`column`.
- **Branch partial move.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fail_branch_partial_move.lm`. Exit code is `1` and JSON diagnostics contain code `E0201`.
- **Loop move safety.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fail_loop_move.lm`. Exit code is `1` and JSON diagnostics contain code `E0201`.
- **Exclusivity (`inout` + `inout`).** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fail_exclusivity_inout_inout.lm`. Exit code is `1` and JSON diagnostics contain code `E0202`.
- **Exclusivity (`in` + `inout`).** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fail_exclusivity_in_inout.lm`. Exit code is `1` and JSON diagnostics contain code `E0202`.
- **Borrow escape via param move.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fail_borrow_escape_move.lm`. Exit code is `1` and JSON diagnostics contain code `E0203`.
- **Immutable `inout`.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fail_immutable_inout.lm`. Exit code is `1` and JSON diagnostics contain code `E0205`.
- **Missing `move` marker.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fail_missing_call_marker.lm`. Exit code is `1` and JSON diagnostics contain code `E0206`.
- **No binary emitted on safety reject.** Run `loomc build --format json .cursor/skills/verify-loom/fixtures/m0_fail_use_after_move.lm -o <scratch>/rejected_bin(.exe)`. Exit code is `1` and `<scratch>/rejected_bin(.exe)` does not exist on disk.
- **Suite driver.** Run `python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature memory-safety-mvs --run-id <run-id>`. All eleven M0 sub-features record `PASS`.

## Gotchas

- Stdout and exit code alone do not prove `drop` ran or ran in LIFO order. Always assert the `LOOM_TRACE_DROPS=1` drop sequence and `live=0` summary (and run `self-check-negative`, which strips a drop from emitted C to prove this oracle catches leaked drops).
- `LOOM_TRACE_DROPS=1` proves `BoxInt` allocation/drop balance and order in Loom's C11 runtime, whereas heap corruption or arbitrary C-level memory errors still require ASan/LSan (gated under `c11-sanitizers-and-ub` as `SKIPPED_ENV` on hosts without ASan).
- Asserting only non-zero exit code on a negative fixture is insufficient. A syntax error (`E0002`) also exits `1` and would mask a broken MVS rule. Always assert the exact `E02xx` diagnostic code.
- A pre-existing output file at `-o <out_bin>` from an earlier run can falsify `mvs-no-binary-on-reject`. Always target a fresh path inside `<scratch>`.

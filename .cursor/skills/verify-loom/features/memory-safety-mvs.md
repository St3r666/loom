# Memory safety (MVS)

Memory safety enforces Loom's Mutable Value Semantics and non-escaping borrow rules at compile time so valid `in`/`inout`/`sink` code compiles cleanly while use-after-move, aliasing violations, borrow escapes, immutable mutations, and missing call-site markers are rejected before any binary is produced.

## Sub-features

- `mvs-valid-lifecycle` compiles and runs default `in` borrow reuse, `inout` mutation, `move` into `sink`, re-initialization after move, and deterministic `drop` on scope exit.
- `mvs-reject-use-after-move` rejects reading or borrowing an owned value after `move` with `E0201`.
- `mvs-reject-loop-move` rejects moving an outer owned value inside a `while` loop without re-initialization with `E0201`.
- `mvs-reject-exclusivity-inout-inout` rejects aliasing two `inout` arguments to the same binding with `E0202`.
- `mvs-reject-exclusivity-in-inout` rejects aliasing an `in` argument and an `inout` argument to the same binding with `E0202`.
- `mvs-reject-borrow-escape-move` rejects moving out of a borrowed parameter with `E0203`.
- `mvs-reject-immutable-inout` rejects passing an immutable `let` binding as `inout` with `E0205`.
- `mvs-reject-missing-marker` rejects passing an owned variable to a `sink` parameter without `move` with `E0206`.
- `mvs-no-binary-on-reject` proves `loomc build` emits no executable file when an MVS error occurs.
- `mvs-m1-struct-disjoint-and-escape` (`M1` gated) proves disjoint `inout p.x`/`inout p.y` passes while storing a borrow in a `struct` fails with `E0203` and `defer`/`drop` execute in LIFO order.

## How to get to it (user POV)

- Run `loomc check --format json <fixture.lm>` on each positive and negative MVS fixture.
- Run `loomc build --format json <negative-fixture.lm> -o <scratch>/should_not_exist(.exe)` to confirm build aborts before codegen.
- Run `loomc run <positive-fixture.lm>` to prove valid MVS code executes cleanly.

## Driving it with loom_verify

Preconditions:

- `python .cursor/skills/verify-loom/scripts/loom_verify.py doctor` exits `0`.
- All M0 fixtures under `.cursor/skills/verify-loom/fixtures/m0_*` exist.
- For `mvs-m1-struct-disjoint-and-escape`, `loomc` must implement milestone `M1` (`struct` and `defer`). On `M0` builds, this sub-feature reports `UNMET_PRECONDITION`.

- **Valid MVS lifecycle.** Run `loomc run .cursor/skills/verify-loom/fixtures/m0_ok_borrow_and_move.lm`. Exit code is `0` and stdout equals `42`.
- **Use-after-move.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fail_use_after_move.lm`. Exit code is `1` and JSON diagnostics contain code `E0201` with `line > 0`.
- **Loop move safety.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fail_loop_move.lm`. Exit code is `1` and JSON diagnostics contain code `E0201`.
- **Exclusivity (`inout` + `inout`).** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fail_exclusivity_inout_inout.lm`. Exit code is `1` and JSON diagnostics contain code `E0202`.
- **Exclusivity (`in` + `inout`).** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fail_exclusivity_in_inout.lm`. Exit code is `1` and JSON diagnostics contain code `E0202`.
- **Borrow escape via param move.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fail_borrow_escape_move.lm`. Exit code is `1` and JSON diagnostics contain code `E0203`.
- **Immutable `inout`.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fail_immutable_inout.lm`. Exit code is `1` and JSON diagnostics contain code `E0205`.
- **Missing `move` marker.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fail_missing_call_marker.lm`. Exit code is `1` and JSON diagnostics contain code `E0206`.
- **No binary emitted on safety reject.** Run `loomc build --format json .cursor/skills/verify-loom/fixtures/m0_fail_use_after_move.lm -o <scratch>/rejected_bin(.exe)`. Exit code is `1` and `<scratch>/rejected_bin(.exe)` does not exist on disk.
- **Suite driver.** Run `python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature memory-safety-mvs --run-id <run-id>`. All nine M0 sub-features record `PASS`.

## Gotchas

- Asserting only non-zero exit code on a negative fixture is insufficient. A syntax error (`E0002`) also exits `1` and would mask a broken MVS rule. Always assert the exact `E02xx` diagnostic code.
- A pre-existing output file at `-o <out_bin>` from an earlier run can falsify `mvs-no-binary-on-reject`. Always target a fresh path inside `<scratch>`.
- Do not remove or skip `mvs-m1-struct-disjoint-and-escape` when verifying `M1`. Keep it gated as `UNMET_PRECONDITION` only during `M0`.

# Memory safety (MVS)

Memory safety enforces Loom's Mutable Value Semantics and non-escaping borrow rules at compile time and verifies deterministic LIFO drop ordering, owned returns, reassignment drops, struct recursive drops, defer execution order, and zero-leak balance at runtime through `LOOM_TRACE_DROPS=1`, while rejecting use-after-move, branch/loop move hazards, overlapping path aliasing, borrow escapes, uninitialized uses, immutable mutations, missing call-site markers, and loop-body iterator mutations before any binary is produced.

## Sub-features

- `m1_fail_defer_move.lm` checks a deferred read after a move (`E0201`). `m1_fail_defer_init.lm` checks that deferred initialization cannot satisfy an earlier read (`E0204`).
- `m1_fail_loop_move.lm`, `m1_fail_continue_move.lm` and `m1_fail_cond_move.lm` reject unrepaired moves on break, continue and repeated condition evaluation (`E0201`).
- `mvs-m1-reject-nested-*` checks index reads (`m1_fail_nested_index.lm`), shared receivers (`m1_fail_nested_receiver.lm`), nested mutable receivers (`m1_fail_nested_method.lm`) and nested moves (`m1_fail_nested_move.lm`) against sibling accesses (`E0202`). The disjoint struct case also reads `p.x` while a nested call mutates `p.y`.
- `mvs-m1-trap-vec-box-negative` runs a literal negative `Vec[BoxInt]` read under strict C11 and requires a runtime bounds trap (exit `102`).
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
- `mvs-m1-struct-disjoint-and-escape` compiles and runs struct literals, `self`/`inout self`/`sink self` methods, field reads/mutations, disjoint path borrows `swap_boxes(inout pair.a, inout pair.b)`, `mix(pair.a, inout pair.b)`, and `take_box(move p2.a)`, with exact recursive reverse-field drops (`allocs=4 drops=4 live=0`, order `[2, 1, 3, 4]`).
- `mvs-m1-nested-drop-order` proves recursive drop across nested owned struct fields (`Outer` containing `Inner { BoxInt, String }` and `Vec[int]`) in reverse field order (`[1, 3, 2]`, `allocs=3 drops=3 live=0`).
- `mvs-m1-definite-init` proves uninitialized typed declarations initialized in both `if`/`else` branches plus deferred assignment to `let y: int`, with exact `BoxInt` drop (`allocs=1 drops=1 live=0`).
- `mvs-m1-defer-lifo`, `mvs-m1-defer-return`, and `mvs-m1-defer-break-continue` prove `defer stmt` and `defer { ... }` run strict LIFO before scope-owned drops on normal block exit, early `return`, `break`, and `continue`, with a live `BoxInt` still readable inside a deferred block (`live=0` each).
- `mvs-m1-while-cond-temp` proves `while box_get(box_new(i)) < 3` evaluates and drops its condition temporary on every iteration (`allocs=4 drops=4 live=0`, order `[1, 2, 3, 4]`).
- `mvs-m1-string-ops` proves `String` literals with `\n`, `\t`, `\"`, `\\` escapes, `+`, `==`, `!=`, `len`, `is_empty`, `clone`, `concat`, `println`, empty strings, and reverse-declaration drops (`allocs=11 drops=11 live=0`).
- `mvs-m1-vec-int`, `mvs-m1-vec-bool`, `mvs-m1-vec-string`, `mvs-m1-vec-box`, and `mvs-m1-vec-struct` prove `Vec[T]` construction, `push` (including ownership moves), `len`, `is_empty`, `v[i]` read, `v[i] = val` drop-old-element set, `for x in v` read-only iteration, and deterministic drop of live elements in reverse index order followed by buffer release.
- `mvs-m1-trap-vec-oob-index` and `mvs-m1-trap-vec-oob-negative` prove out-of-bounds read and negative-index assignment trap with `loom: index out of bounds` on stderr and exit code `102`.
- `mvs-m1-reject-excl-*`, `mvs-m1-reject-method-inout-excl`, and `mvs-m1-reject-for-*` reject overlapping whole/field paths, duplicate field paths, receiver/argument overlap on `inout self`, and `push`/assignment/`move` of a `for`-iterated `Vec` with `E0202`.
- `mvs-m1-reject-escape-*` reject borrow fields in structs, `-> in T`/`-> inout T` returns, and moving fields out of borrowed `in`/`inout` parameters with `E0203`.
- `mvs-m1-reject-immutable-field-assign` and `mvs-m1-reject-immutable-inout-self` reject mutating an immutable struct field and calling an `inout self` method on a `let` binding with `E0205`.
- `mvs-m1-reject-init-read`, `mvs-m1-reject-init-borrow`, `mvs-m1-reject-init-move`, and `mvs-m1-reject-init-one-branch` reject read, borrow, move, and one-branch initialization of possibly uninitialized bindings with `E0204`.
- `mvs-m1-reject-break-outside-loop` and `mvs-m1-reject-continue-outside-loop` reject loop control outside loops with `E0002`.

## How to get to it (user POV)

- Run `LOOM_TRACE_DROPS=1 loomc run <positive-fixture.lm>` to inspect exact allocation, LIFO drop order, and live-balance summary on stderr while stdout stays clean.
- Run `loomc check --format json <negative-fixture.lm>` on each compile-time safety fixture.
- Run `loomc build --format json <negative-fixture.lm> -o <scratch>/should_not_exist(.exe)` to confirm build aborts before codegen.
- Run `loomc run <m1_trap_vec_*.lm>` to observe the deterministic `102` bounds trap.

## Driving it with loom_verify

Preconditions:

- `python .cursor/skills/verify-loom/scripts/loom_verify.py doctor` exits `0` with `"fingerprint_match": true` and `active_milestone` equal to `m1`.
- All `m0_*` and `m1_*` fixtures under `.cursor/skills/verify-loom/fixtures/` exist.
- M1 sub-features require compiler milestone `M1`; on `M0` builds they would be reported as `UNMET_PRECONDITION`.

- **Valid MVS lifecycle with balance check.** Run `loomc run .cursor/skills/verify-loom/fixtures/m0_ok_borrow_and_move.lm` with `LOOM_TRACE_DROPS=1`. Exit code is `0`, stdout equals `42`, and stderr ends with `[loom-trace] summary allocs=2 drops=2 live=0` with no duplicate drop IDs.
- **Exact behavioral drop ordering (M0).** Run `loomc run .cursor/skills/verify-loom/fixtures/m0_ok_drop_order_and_reinit.lm` with `LOOM_TRACE_DROPS=1`. Exit code is `0`, stdout equals `50\n130`, stderr records drop IDs in exact order `[2, 1, 5, 6, 3, 4]`, and summary reports `allocs=6 drops=6 live=0`.
- **M0 negative fixtures.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/<fixture>.lm` for `m0_fail_use_after_move.lm` (`E0201`), `m0_fail_branch_partial_move.lm` (`E0201`), `m0_fail_loop_move.lm` (`E0201`), `m0_fail_exclusivity_inout_inout.lm` (`E0202`), `m0_fail_exclusivity_in_inout.lm` (`E0202`), `m0_fail_borrow_escape_move.lm` (`E0203`), `m0_fail_immutable_inout.lm` (`E0205`), and `m0_fail_missing_call_marker.lm` (`E0206`). Each exits `1` with the exact code and positive line/column spans.
- **Structs, methods, and disjoint fields.** Run `LOOM_TRACE_DROPS=1 loomc run .cursor/skills/verify-loom/fixtures/m1_ok_struct_disjoint.lm`. Exit code is `0`, stdout equals `9\n16\n25\n2\n2\n4\n2\n30\n40\n26`, drop order is `[2, 1, 3, 4]`, and summary reports `allocs=4 drops=4 live=0`.
- **Recursive struct drop.** Run `LOOM_TRACE_DROPS=1 loomc run .cursor/skills/verify-loom/fixtures/m1_ok_nested_drop.lm`. Exit code is `0`, stdout equals `7\n3\ndeep\n5`, drop order is `[1, 3, 2]`, and summary reports `allocs=3 drops=3 live=0`.
- **Definite initialization.** Run `LOOM_TRACE_DROPS=1 loomc run .cursor/skills/verify-loom/fixtures/m1_ok_definite_init.lm`. Exit code is `0`, stdout equals `11\n7\n9`, and summary reports `allocs=1 drops=1 live=0`.
- **Defer ordering and control flow.** Run `LOOM_TRACE_DROPS=1 loomc run` on `m1_ok_defer_lifo.lm` (stdout `101\n101\n202\n99\n3`), `m1_ok_defer_return.lm` (stdout `55\n5\n7`), and `m1_ok_defer_break_continue.lm` (stdout `11\n22\n0`); each exits `0` with `live=0` and all allocations dropped once.
- **While-condition temporary.** Run `LOOM_TRACE_DROPS=1 loomc run .cursor/skills/verify-loom/fixtures/m1_ok_while_cond_temp.lm`. Exit code is `0`, stdout equals `0\n1\n2\n9`, drop order is `[1, 2, 3, 4]`, and summary reports `allocs=4 drops=4 live=0`.
- **String operations.** Run `LOOM_TRACE_DROPS=1 loomc run .cursor/skills/verify-loom/fixtures/m1_ok_string_ops.lm`. Exit code is `0`, stdout matches the escaped literal output, drop order is `[5, 7, 9, 10, 11, 8, 6, 4, 3, 2, 1]`, and summary reports `allocs=11 drops=11 live=0`.
- **Vec element types and drops.** Run `LOOM_TRACE_DROPS=1 loomc run` on `m1_ok_vec_int.lm`, `m1_ok_vec_bool.lm`, `m1_ok_vec_string.lm`, `m1_ok_vec_box.lm`, and `m1_ok_vec_struct.lm`. Each exits `0` with matching stdout, exact element/buffer drop order (`[1]`, `[1]`, `[3, 2, 1]`, `[2, 3, 4, 1]`, `[3, 2, 1]`), and `live=0`.
- **Vec bounds traps.** Run `loomc run .cursor/skills/verify-loom/fixtures/m1_trap_vec_oob_index.lm`, `m1_trap_vec_oob_negative.lm` and `m1_trap_vec_box_negative.lm`. Each exits `102` with empty stdout and stderr containing `loom: index out of bounds`.
- **M1 negative fixtures.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/<fixture>.lm` for every `m1_fail_*.lm` fixture: `E0201` (defer and loop moves), `E0202` (exclusivity/for-loop cases), `E0203` (field/return/borrowed-field escape), `E0205` (immutable field/inout self), `E0204` (uninitialized read/borrow/move/one-branch/deferred assignment), and `E0002` (`break`/`continue` outside loop). Each exits `1` with the exact code and positive spans.
- **No binary emitted on safety reject.** Run `loomc build --format json .cursor/skills/verify-loom/fixtures/m0_fail_use_after_move.lm -o <scratch>/rejected_bin(.exe)`. Exit code is `1` and `<scratch>/rejected_bin(.exe)` does not exist on disk.
- **Suite driver.** Run `python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature memory-safety-mvs --run-id <run-id>`. All M0 and M1 sub-features record `PASS`.

## Gotchas

- Stdout and exit code alone do not prove `drop` ran or ran in LIFO order. Always assert the `LOOM_TRACE_DROPS=1` drop sequence and `live=0` summary (and run `self-check-negative`, which strips a drop from emitted C to prove this oracle catches leaked drops).
- `LOOM_TRACE_DROPS=1` proves `BoxInt`/`String`/`Vec` allocation-drop balance and order in Loom's C11 runtime, whereas heap corruption or arbitrary C-level memory errors still require ASan/LSan (gated under `c11-sanitizers-and-ub` as `SKIPPED_ENV` on hosts without ASan).
- Asserting only non-zero exit code on a negative fixture is insufficient. A syntax error (`E0002`) also exits `1` and would mask a broken MVS rule. Always assert the exact `E02xx` diagnostic code.
- A `while` condition that creates an owned temporary must prove one allocation/drop pair per iteration; a hoisted condition would show only one allocation or a leaked `live>0` summary.
- `defer` must execute before scope-owned drops and on early `return`/`break`/`continue`; test deferred blocks that still read a live owned local to catch drop-before-defer mistakes.
- A pre-existing output file at `-o <out_bin>` from an earlier run can falsify `mvs-no-binary-on-reject`. Always target a fresh path inside `<scratch>`.

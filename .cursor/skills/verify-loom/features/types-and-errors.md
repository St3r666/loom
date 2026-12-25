# Types and errors

Types and errors enforce static type checking, honest milestone gating for unimplemented constructs, and M2 algebraic data types (`enum`, exhaustive `match`, `Option`, `Result`, `?`) and `[T]` generic monomorphization.

## Sub-features

- `types-reject-mismatch` rejects assigning a `bool` to an `int` binding with `E0101`.
- `types-honest-milestone-gate` rejects still-unimplemented `M3`–`M4` keywords (such as `interface`) with `E0501` instead of panicking or miscompiling; M1 `struct`/`impl`/`defer`/`String`/`Vec` constructs are implemented.
- `types-m2-adt-and-match` (`M2` active) verifies `enum` variants, exhaustive `match` (`E0301`), and unreachable arm detection (`E0302`).
- `types-m2-result-and-try` (`M2` active) verifies `Option[T]`, `Result[T, E]`, `?` error propagation, and cleanup of owned values on early `?` return.
- `types-m2-generics` (`M2` active) verifies `[T]` generic monomorphization to strict C11 with zero runtime type erasure overhead.

## How to get to it (user POV)

- Run `loomc check --format json <fixture.lm>` to verify static type diagnostics and milestone gates.
- Run `loomc run <fixture.lm>` for positive ADT, `Result`, and generic programs.

## Driving it with loom_verify

Preconditions:

- `python .cursor/skills/verify-loom/scripts/loom_verify.py doctor` exits `0`.
- Fixtures `fixtures/m0_fail_type_mismatch.lm` and `fixtures/m0_fail_future_milestone_interface.lm` exist.
- Sub-features `types-m2-*` require compiler milestone `M2`. On `M0` or `M1` builds, they report `UNMET_PRECONDITION` when explicitly requested with `--milestone m2` or `all`.

- **Type mismatch rejection.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fail_type_mismatch.lm`. Exit code is `1` and JSON diagnostics contain code `E0101`.
- **Honest milestone gate.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fail_future_milestone_interface.lm`. Exit code is `1` and JSON diagnostics contain code `E0501` for the `interface` construct.
- **ADT and match.** Run `loomc run .cursor/skills/verify-loom/fixtures/m2_ok_adt.lm`. Expect 0, 25, 7 and 12 on separate lines. Check missing, duplicate and post-wildcard patterns with the negative fixtures. Expect E0301, E0302 and E0302 respectively.
- **Owned enum.** With `LOOM_TRACE_DROPS=1`, run `loomc run .cursor/skills/verify-loom/fixtures/m2_ok_owned_enum.lm`. Require drops 4,1,3,2,8,5,7,6 and live=0. Reject reuse of scrutinees and bindings, borrowed moves and overlapping arguments.
- **Propagation.** With tracing enabled, run `loomc run .cursor/skills/verify-loom/fixtures/m2_ok_try.lm`. Require LIFO output 3,2,1 on both Result paths, cleanup on None and drops 2,1,3,6,5,4,7 with live=0. The nested fixture also checks partially built payloads and sink arguments. Incompatible error types give E0101.
- **Generics.** Run `loomc run .cursor/skills/verify-loom/fixtures/m2_ok_generics.lm`. Expect 12, 5, 23 and 34 on separate lines. Check explicit and inferred instances including impl methods and two Choice specializations.
- **Suite driver.** Run `python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature types-and-errors --milestone m2 --run-id <run-id>`. Require all cases to pass. The driver compares two emissions, checks concrete C signatures, and verifies that rejected M2 builds produce no binary.

## Gotchas

- Use an explicit type when a constructor like None leaves a parameter unknown.
- Check both stdout and stderr for early returns. A correct return value alone cannot prove cleanup.
- Keep the E0501 fixture on a future keyword. Concurrency remains gated until M3.

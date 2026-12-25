# Types and errors

Types and errors enforce static type checking, honest milestone gating for unimplemented constructs, and planned Rust-style algebraic data types (`enum`, exhaustive `match`, `Option`, `Result`, `?`) and `[T]` generic monomorphization.

## Sub-features

- `types-reject-mismatch` rejects assigning a `bool` to an `int` binding with `E0101`.
- `types-honest-milestone-gate` rejects still-unimplemented `M2`–`M4` keywords (such as `enum`) with `E0501` instead of panicking or miscompiling; M1 `struct`/`impl`/`defer`/`String`/`Vec` constructs are implemented.
- `types-m2-adt-and-match` (`M2` gated) verifies `enum` variants, exhaustive `match` (`E0301`), and unreachable arm detection (`E0302`).
- `types-m2-result-and-try` (`M2` gated) verifies `Option[T]`, `Result[T, E]`, `?` error propagation, and cleanup of owned values on early `?` return.
- `types-m2-generics` (`M2` gated) verifies `[T]` generic monomorphization to strict C11 with zero runtime type erasure overhead.

## How to get to it (user POV)

- Run `loomc check --format json <fixture.lm>` to verify static type diagnostics and milestone gates.
- Run `loomc run <fixture.lm>` for positive ADT, `Result`, and generic programs once `M2` is implemented.

## Driving it with loom_verify

Preconditions:

- `python .cursor/skills/verify-loom/scripts/loom_verify.py doctor` exits `0`.
- Fixtures `fixtures/m0_fail_type_mismatch.lm` and `fixtures/m0_fail_future_milestone_enum.lm` exist.
- Sub-features `types-m2-*` require compiler milestone `M2`. On `M0` or `M1` builds, they report `UNMET_PRECONDITION` when explicitly requested with `--milestone m2` or `all`.

- **Type mismatch rejection.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fail_type_mismatch.lm`. Exit code is `1` and JSON diagnostics contain code `E0101`.
- **Honest milestone gate.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fail_future_milestone_enum.lm`. Exit code is `1` and JSON diagnostics contain code `E0501` for the `enum` construct.
- **Gated M2 journeys.** When running `--milestone m2` or `--milestone all` against this `M1` compiler, `loom_verify.py` reports `UNMET_PRECONDITION` for `types-m2-adt-and-match`, `types-m2-result-and-try`, and `types-m2-generics`, and exits `1`.
- **Suite driver (M0/M1 active checks).** Run `python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature types-and-errors --milestone m1 --run-id <run-id>`. Both active type/error sub-features record `PASS` and M2 remains gated.

## Gotchas

- Never claim `enum`, `match`, `Option`, `Result`, `?`, or `[T]` generics work until `loomc doctor --json` reports milestone `m2` or higher and all `types-m2-*` cases transition from `UNMET_PRECONDITION` to `PASS`. `struct` is no longer a future keyword in M1; use `enum` for the E0501 gate fixture.
- Future milestone keywords must produce `E0501` rather than generic `E0002` syntax errors so tests distinguish unimplemented roadmap features from broken parser rules.

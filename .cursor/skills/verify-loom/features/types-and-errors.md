# Types and errors

Types and errors enforce static type checking, honest milestone gating for post-v1 keywords, M2 algebraic data types (`enum`, exhaustive `match`, `Option`, `Result`, `?`) with `[T]` generic monomorphization, and M3 Go-style implicit interfaces (`interface`, static `[T: Iface]` bounds, non-escaping fat pointers, `E0303`).

## Sub-features

- `types-reject-mismatch` rejects assigning a `bool` to an `int` binding with `E0101`.
- `types-honest-milestone-gate` rejects the reserved post-v1 keyword `async` with `E0501` instead of panicking, miscompiling, or silently treating it as an identifier; all M0–M4 constructs including `extern "C"` and `interface` are implemented.
- `types-m2-adt-and-match` (`M2` active) verifies `enum` variants, exhaustive `match` (`E0301`), and unreachable arm detection (`E0302`).
- `types-m2-result-and-try` (`M2` active) verifies `Option[T]`, `Result[T, E]`, `?` error propagation, and cleanup of owned values on early `?` return.
- `types-m2-generics` (`M2` active) verifies `[T]` generic monomorphization to strict C11 with zero runtime type erasure overhead.
- `types-m3-static-bound` (`M3` active) runs `[T: Read]` static bounds via direct monomorphized calls and prints `42` twice.
- `types-m3-fat-pointer` (`M3` active) dispatches through `in Counter` and `inout Counter` fat pointers with allocation-free output `40`, `42`, `42`.
- `types-m3-reject-missing` / `types-m3-reject-mode` reject a struct missing an interface method or exposing the wrong receiver mode with `E0303`.
- `types-m3-reject-escape` rejects storing an interface borrow in a struct field with `E0203`.

## How to get to it (user POV)

- Run `loomc check --format json <fixture.lm>` to verify static type diagnostics and milestone gates.
- Run `loomc run <fixture.lm>` for positive ADT, `Result`, generic, and interface programs.

## Driving it with loom_verify

Preconditions:

- `python .cursor/skills/verify-loom/scripts/loom_verify.py doctor` exits `0`.
- Fixtures `fixtures/m0_fail_type_mismatch.lm` and `fixtures/m0_fail_future_milestone_async.lm` exist.
- Sub-features `types-m2-*` require compiler milestone `M2` and `types-m3-*` require `M3`.

- **Type mismatch rejection.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fail_type_mismatch.lm`. Exit code is `1` and JSON diagnostics contain code `E0101`.
- **Honest milestone gate.** Run `loomc check --format json .cursor/skills/verify-loom/fixtures/m0_fail_future_milestone_async.lm`. Exit code is `1` and JSON diagnostics contain code `E0501` for the reserved `async` keyword.
- **ADT and match.** Run `loomc run .cursor/skills/verify-loom/fixtures/m2_ok_adt.lm`. Expect 0, 25, 7 and 12 on separate lines. Check missing, duplicate and post-wildcard patterns with the negative fixtures. Expect E0301, E0302 and E0302 respectively.
- **Owned enum.** With `LOOM_TRACE_DROPS=1`, run `loomc run .cursor/skills/verify-loom/fixtures/m2_ok_owned_enum.lm`. Require drops 4,1,3,2,8,5,7,6 and live=0. Reject reuse of scrutinees and bindings, borrowed moves and overlapping arguments.
- **Propagation.** With tracing enabled, run `loomc run .cursor/skills/verify-loom/fixtures/m2_ok_try.lm`. Require LIFO output 3,2,1 on both Result paths, cleanup on None and drops 2,1,3,6,5,4,7 with live=0. The nested fixture also checks partially built payloads and sink arguments. Incompatible error types give E0101.
- **Generics.** Run `loomc run .cursor/skills/verify-loom/fixtures/m2_ok_generics.lm`. Expect 12, 5, 23 and 34 on separate lines. Check explicit and inferred instances including impl methods and two Choice specializations.
- **Static interface bound.** Run `loomc run .cursor/skills/verify-loom/fixtures/m3_static.lm`. Expect `42` twice on separate lines and a direct monomorphized call in emitted C (no vtable dispatch).
- **Dynamic interface dispatch.** Run `loomc run .cursor/skills/verify-loom/fixtures/m3_dynamic.lm`. Expect `40`, `42`, `42` on separate lines; emitted C must use `data`/`vtable` fields and `->vtable->m_add(` / `->vtable->m_get(` with no heap allocation.
- **Interface rejections.** Check `m3_fail_missing.lm` and `m3_fail_mode.lm` (expect `E0303`) and `m3_fail_escape.lm` (expect `E0203`); each `loomc build` must exit `1` and create no binary.
- **Suite driver.** Run `python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature types-and-errors --milestone m3 --run-id <run-id>`. Require all cases to pass. The driver compares two emissions, checks concrete C signatures, and verifies that rejected M3 builds produce no binary.

## Gotchas

- Use an explicit type when a constructor like None leaves a parameter unknown.
- Check both stdout and stderr for early returns. A correct return value alone cannot prove cleanup.
- Keep the E0501 fixture on the reserved post-v1 keyword (`async`). Implemented constructs (`extern`, `interface`, `scope`, `spawn`, `chan`, `select`) must not be used as the gate fixture.

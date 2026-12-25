# Loom diagnostic code registry

Every compiler diagnostic carries one stable code from this table. Verification suites assert exact codes through `loomc --format json`, never brittle prose substrings.

| Code | Stage | Meaning | Milestone |
| :--- | :--- | :--- | :--- |
| `E0001` | Lexer | Invalid UTF-8, unexpected character, integer overflow, unterminated comment, or invalid/unterminated string literal or escape. | M0 |
| `E0002` | Parser | Syntax error, exceeded nesting depth guard, `break`/`continue` outside a loop, or `return` inside `defer`. | M0 |
| `E0101` | Typecheck | Type mismatch, missing return value, call arity mismatch, unknown struct field, or invalid struct literal. | M0 |
| `E0102` | Resolve | Undefined variable, function, struct, field, or method identifier. | M0 |
| `E0103` | Resolve | Duplicate function, struct, method, field, parameter, or binding definition in the same scope. | M0 |
| `E0104` | Entry | Missing `main` function or invalid `main` signature. | M0 |
| `E0201` | MVS / Ownership | Use of moved value, including branch-merged moves, un-reinitialized loop moves, and use of a moved struct field. | M0 |
| `E0202` | MVS / Exclusivity | Law of Exclusivity violation: overlapping whole/field path accesses (`inout`/`inout`, `in`/`inout`, `move`/`in`, `inout self` receiver/arg) or mutation/move of an active `for`-loop iterator. | M0 |
| `E0203` | MVS / Borrow Escape | Moving out of a borrowed `in`/`inout` parameter or its field, storing a borrow in a struct field, or returning an `in`/`inout` borrow. | M0 (param move), M1 (field/return/borrowed-field escape) |
| `E0204` | MVS / Init | Read, borrow, move, or field assignment of a possibly uninitialized binding (including after one-branch `if`). | M1 |
| `E0205` | Mutability | Reassigning, mutating a field of, or passing an immutable `let` binding or `in` parameter as `inout`. | M0 |
| `E0206` | Call Markers | Missing or mismatched `inout` or `move` call-site marker, non-variable `inout` target, or non-mutable receiver for `push`/`inout self`. | M0 |
| `E0301` | ADTs | Non-exhaustive `match` expression. | M2 |
| `E0302` | ADTs | Unreachable `match` arm. | M2 |
| `E0303` | Interfaces | Type does not satisfy required implicit `interface`. | M3 |
| `E0401` | Concurrency | Illegal borrow capture in `spawn` or non-owned send across `chan`. | M3 |
| `E0501` | Milestone Gate | Recognized syntax from a planned milestone not implemented in the active compiler build (M1 implements `struct`/`impl`/`defer`/`for`/`String`/`Vec`; `enum`, `match`, `interface`, `scope`, `spawn`, `chan`, `select`, `extern` remain gated). | M0 |

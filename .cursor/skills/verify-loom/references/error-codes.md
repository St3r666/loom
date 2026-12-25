# Loom diagnostic code registry

Every compiler diagnostic carries one stable code from this table. Verification suites assert exact codes through `loomc --format json`, never brittle prose substrings.

| Code | Stage | Meaning | Milestone |
| :--- | :--- | :--- | :--- |
| `E0001` | Lexer | Invalid UTF-8, unexpected character, integer overflow, or unterminated block comment. | M0 |
| `E0002` | Parser | Syntax error or exceeded nesting depth guard. | M0 |
| `E0101` | Typecheck | Type mismatch, missing return value, or call arity mismatch. | M0 |
| `E0102` | Resolve | Undefined variable or function identifier. | M0 |
| `E0103` | Resolve | Duplicate function, parameter, or binding definition in the same scope. | M0 |
| `E0104` | Entry | Missing `main` function or invalid `main` signature. | M0 |
| `E0201` | MVS / Ownership | Use of moved value, including branch-merged moves and un-reinitialized loop moves. | M0 |
| `E0202` | MVS / Exclusivity | Law of Exclusivity violation: overlapping `inout`/`inout`, `in`/`inout`, or `move`/`in` arguments at a call site. | M0 |
| `E0203` | MVS / Borrow Escape | Moving out of a borrowed `in`/`inout` parameter, or storing/returning a non-escaping borrow. | M0 (param move), M1 (struct/return escape) |
| `E0204` | MVS / Init | Read of a possibly uninitialized variable. | M1 |
| `E0205` | Mutability | Reassigning or passing an immutable `let` binding or `in` parameter as `inout`. | M0 |
| `E0206` | Call Markers | Missing or mismatched `inout` or `move` call-site marker, or non-variable `inout` target. | M0 |
| `E0301` | ADTs | Non-exhaustive `match` expression. | M2 |
| `E0302` | ADTs | Unreachable `match` arm. | M2 |
| `E0303` | Interfaces | Type does not satisfy required implicit `interface`. | M3 |
| `E0401` | Concurrency | Illegal borrow capture in `spawn` or non-owned send across `chan`. | M3 |
| `E0501` | Milestone Gate | Recognized syntax from a planned milestone not implemented in the active compiler build. | M0 |

# Loom Language and Compiler Specification

This document is the authoritative contract for the Loom language, the `loomc` CLI, diagnostic codes, and staged implementation milestones.

## 1. Design goals

Loom targets CLI tools, backend services, concurrent network programs, and general native utilities.

1. Guarantee memory safety without garbage collection and without lifetime annotations (`'a`).
2. Keep daily syntax low-ceremony, with `.` member and variant access and `[T]` generic syntax.
3. Compile to readable, deterministic, strict C11 (`-std=c11 -Wall -Wextra -Werror` or MSVC `/std:c11 /W4 /WX`).
4. Enforce fail-closed verification: every memory-safety rule has explicit negative compile-time or runtime tests.

## 2. Memory model (MVS and non-escaping borrows)

Every value has a single owner. Values are either `Copy` (`int`, `bool`, fixed-width scalars) or linear owned values (`BoxInt`, `String`, `Vec[T]`, `Map[K, V]`, user `struct` containing owned fields).

### Parameter passing modes

| Mode | Syntax (signature) | Call-site syntax | Semantics |
| :--- | :--- | :--- | :--- |
| `in` (default) | `x: T` or `x: in T` | `x` | Read-only non-escaping borrow. Caller keeps ownership. |
| `inout` | `x: inout T` | `inout x` | Exclusive mutable non-escaping borrow. Caller keeps ownership and must bind `x` with `var`. |
| `sink` | `x: sink T` | `move x` (non-`Copy`) or `x` (`Copy`) | Transfers ownership to callee. Non-`Copy` caller binding becomes moved and cannot be read, borrowed, or moved again until re-assigned. |

### Safety invariants

1. **Law of Exclusivity.** Within a single call or active borrow scope, an `inout` path cannot overlap any other `in` or `inout` path rooted at the same binding. Disjoint struct fields (for example `p.x` and `p.y`) are allowed once structs land in M1.
2. **Non-escaping borrows.** `in` and `inout` references are second-class. They cannot be stored in structs, enums, collections, or globals, and cannot be returned from functions.
3. **Immutability by default.** `let` bindings cannot be reassigned or passed as `inout`. `var` bindings allow reassignment and `inout` borrows.
4. **Deterministic cleanup.** Owned values run `drop` in reverse declaration order at scope exit, on `return`, on `?` early return, and before reassignment. Moved bindings are not dropped by the caller.
5. **No null pointers.** Absence is represented by `Option[T]`.
6. **Bounds safety.** Slice and vector indexing checks bounds at runtime and traps with exit code `102` on out-of-bounds access.
7. **Checked integer arithmetic (zero C11 UB).** Signed 64-bit `+`, `-`, `*`, `/`, `%`, and unary `-` perform overflow and divide-by-zero checks in strictly conforming C11 before executing the operation. Overflow (`INT64_MAX + 1`, `INT64_MIN / -1`, `-INT64_MIN`) prints `loom: integer overflow` to stderr and exits `102`. Division or remainder by zero prints `loom: division by zero` to stderr and exits `102`.
8. **Observable drop tracing.** Setting `LOOM_TRACE_DROPS=1` in the runtime environment causes owned heap allocations (`BoxInt` in M0) to emit `[loom-trace] alloc #<id> val=<v>`, `[loom-trace] drop #<id> val=<v>`, and an `atexit` `[loom-trace] summary allocs=<A> drops=<D> live=<L>` line to stderr without altering stdout.

## 3. CLI contract (`loomc`)

All commands operate on UTF-8 `.lm` source files.

| Command | Purpose | Exit codes |
| :--- | :--- | :--- |
| `loomc --version` | Print compiler version, embedded git revision, and source fingerprint (`loomc <ver> (rev <rev>, fp <16-hex>)`). | `0` |
| `loomc doctor [--json]` | Read-only environment check for `loomc` (including `git_rev` and 64-hex `source_fingerprint`), C11 compiler, and sanitizer capabilities. | `0` healthy, `2` missing C11 compiler or broken toolchain |
| `loomc check [--format text\|json] <file.lm>` | Lex, parse, typecheck, and run MVS ownership and exclusivity analysis. | `0` valid, `1` compile diagnostic, `2` CLI or I/O error |
| `loomc emit-c [--format text\|json] <file.lm> [-o <out.c>]` | Check and emit deterministic C11 source to `-o` or stdout. | `0` valid, `1` compile diagnostic, `2` CLI or I/O error |
| `loomc build [--format text\|json] [--cc <path>] [--sanitize <mode>] <file.lm> -o <out_bin>` | Check, emit C11, compile with strict C11 flags into `<out_bin>`, and clean temp files. | `0` built, `1` compile diagnostic, `2` CLI, I/O, or C toolchain error |
| `loomc run [--format text\|json] [--cc <path>] [--sanitize <mode>] <file.lm> [-- <args...>]` | Build in a disposable temp directory, run the binary forwarding stdout and stderr, clean temp files, and return the program's exit code. | Program exit code on run (`102` on Loom runtime trap), `1` compile diagnostic, `2` CLI, I/O, or C toolchain error |

`--sanitize <mode>` accepts `none`, `address`, `undefined`, `thread`, or `rtc`. If the host C compiler does not support the requested sanitizer mode, `loomc build` and `loomc run` exit `2` with an explicit diagnostic and never silently downgrade to `none`.

Exit code `101` indicates an unhandled Rust compiler panic and is always a compiler bug. Exit code `102` indicates a defined Loom runtime safety trap (integer overflow, division by zero, null box access, out-of-bounds access, or out-of-memory).

## 4. Diagnostic format

Text format:

```text
error[E0201]: use of moved value 'b'
  --> path/to/file.lm:9:17
```

JSON format (`--format json`):

```json
{
  "ok": false,
  "diagnostics": [
    {
      "code": "E0201",
      "severity": "error",
      "message": "use of moved value 'b'",
      "file": "path/to/file.lm",
      "line": 9,
      "column": 17
    }
  ]
}
```

## 5. Error code registry

- `E0001`: Lexer error (invalid character, invalid UTF-8, or malformed literal).
- `E0002`: Parser syntax error.
- `E0101`: Type or call arity mismatch.
- `E0102`: Undefined variable or function.
- `E0103`: Duplicate function or binding definition in the same scope.
- `E0104`: Missing `main` function or invalid `main` signature (`fn main() -> int` or `fn main()`).
- `E0201`: Use of moved value (read, borrow, or second move after `sink`/`move` or move assignment).
- `E0202`: Law of Exclusivity violation (conflicting `inout`/`inout` or `in`/`inout` arguments referencing the same binding or overlapping paths).
- `E0203`: Escaping borrow (storing or returning an `in` or `inout` reference).
- `E0204`: Read of possibly uninitialized variable.
- `E0205`: Mutation or `inout` borrow of an immutable `let` binding or `in` parameter.
- `E0206`: Call-site mode marker mismatch (missing `inout` or `move`, or forbidden marker for an `in` parameter).
- `E0301`: Non-exhaustive `match` expression.
- `E0302`: Unreachable `match` arm.
- `E0303`: Type does not satisfy required `interface`.
- `E0401`: Concurrent data-race violation (illegal borrow capture in `spawn` or non-owned send on `chan`).
- `E0501`: Unimplemented milestone feature encountered by current compiler stage.

## 6. Staged milestones

| Milestone | Scope | Verification status |
| :--- | :--- | :--- |
| **M0 (Bootstrap)** | `loomc` CLI (`--version`, `doctor`, `check`, `emit-c`, `build`, `run`), `fn`, `int`, `bool`, `BoxInt` (owned heap linear type with deterministic `drop`), `let`/`var`, `in`/`inout`/`sink`, `if`/`else`/`while`/`return`, `print_int`, `E0001`–`E0104`, `E0201`, `E0202`, `E0205`, `E0206`, `E0501`, deterministic C11 emission, strict C11 native build. | Implemented and live-verified |
| **M1 (Composites & Ownership)** | `struct` values, disjoint field exclusivity (`inout p.x`, `inout p.y`), `E0203` borrow escape, `E0204` definite initialization, `defer`, `String`, `Vec[T]` with bounds traps. | Specified, precondition-gated |
| **M2 (ADTs & Generics)** | `enum` tagged unions, exhaustive `match` (`E0301`/`E0302`), `Option[T]`, `Result[T, E]`, `?` propagation with drop/defer unwinding, `[T]` generic monomorphization. | Specified, precondition-gated |
| **M3 (Interfaces & Concurrency)** | Implicit `interface` (static bounds and non-escaping fat pointers), `scope`, `spawn`, `chan[T]`, `select`, `E0303`, `E0401`, TSan race checks. | Specified, precondition-gated |
| **M4 (Tooling & FFI)** | `loom fmt`, `loom test`, `extern "C"` FFI, `Map[K, V]`, `Pool[T]`/`Id[T]` generational arena, file and network stdlib. | Specified, precondition-gated |

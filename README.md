# Loom

Loom is a memory-safe compiled programming language that pairs Rust's safety guarantees with Go's low-ceremony ergonomics. It compiles to portable C11 with no garbage collector and no lifetime annotations. The current compiler is `loomc 1.0.0-m4`, implementing M0–M4 end to end.

## Core design

- **Mutable Value Semantics (MVS) with non-escaping borrows.** Functions take parameters as `in` (default read-only borrow), `inout` (exclusive mutable borrow), or `sink` (ownership transfer). Borrows cannot be stored in structs or returned from functions.
- **Rust safety without `'a` lifetimes.** Compile-time move tracking, call-site Law of Exclusivity checks, immutable bindings by default (`let` vs `var`), deterministic `drop`, and `enum`/`match`/`Option`/`Result`/`?`.
- **Go ergonomics.** Clean syntax with `.` namespace access, `[T]` generics, implicit `interface` static bounds and fat-pointer dispatch, and structured concurrency (`scope`, `spawn`, `chan`, `select`).
- **Batteries for real tools.** `Map[K, V]`, generational `Pool[T]`/`Id[T]` arena, `extern "C"` FFI with `--link-c`, `file_read`/`file_write`, CLI args, `assert`, `int_to_string`, plus `loomc fmt` and `loomc test`.
- **C11 backend.** `loomc` emits deterministic C11 compiled under strict warnings-as-errors flags (MSVC `/std:c11 /W4 /WX`, GCC/Clang `-std=c11 -Wall -Wextra -Werror -pedantic-errors`) into native binaries.

## Repository layout

- `docs/SPEC.md` holds the language, CLI, diagnostic, and milestone specification.
- `crates/loomc/` holds the Rust compiler (`loomc`).
- `examples/` holds runnable M4 showcase programs (`kv_cli.lm`, `concurrent_pipeline.lm`, `graph_pool.lm`, `ffi_demo.lm`, `math_tests.lm`).
- `.cursor/skills/verify-loom/` holds the project verification skill, feature map, fixtures, and executable runner (`scripts/loom_verify.py`).

## Quickstart

Set `RUSTUP_HOME` and `CARGO_HOME` if your Rust installation is not on the default home path (on this machine: `D:\rust\rustup` and `D:\rust\cargo`), then build `loomc` from the repository root:

```powershell
cargo build --bin loomc
```

Run the examples with the built binary (`target\debug\loomc.exe` on Windows, or put `target/debug` on `PATH` and call `loomc`):

```powershell
.\target\debug\loomc.exe --version
.\target\debug\loomc.exe run examples\kv_cli.lm
.\target\debug\loomc.exe run examples\concurrent_pipeline.lm
.\target\debug\loomc.exe run examples\graph_pool.lm
.\target\debug\loomc.exe run --link-c examples\ffi_helper.c examples\ffi_demo.lm
.\target\debug\loomc.exe test examples\math_tests.lm
.\target\debug\loomc.exe fmt --check examples\
.\target\debug\loomc.exe build examples\kv_cli.lm -o kv_cli.exe
```

See `examples/README.md` for the expected output of each program.

## Verification

```powershell
python .cursor/skills/verify-loom/scripts/loom_verify.py doctor
python .cursor/skills/verify-loom/scripts/loom_verify.py run-suite --milestone all --run-id <run-id>
python .cursor/skills/verify-loom/scripts/loom_verify.py self-check-negative --run-id <run-id>-neg
```

Read `.cursor/skills/verify-loom/SKILL.md` before changing compiler behavior or claiming a feature works.

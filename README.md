# Loom

Loom is a memory-safe compiled programming language that pairs Rust's safety guarantees with Go's low-ceremony ergonomics. It compiles to portable C11 with no garbage collector and no lifetime annotations.

## Core design

- **Mutable Value Semantics (MVS) with non-escaping borrows.** Functions take parameters as `in` (default read-only borrow), `inout` (exclusive mutable borrow), or `sink` (ownership transfer). Borrows cannot be stored in structs or returned from functions.
- **Rust safety without `'a` lifetimes.** Compile-time move tracking, call-site Law of Exclusivity checks, immutable bindings by default (`let` vs `var`), deterministic `drop`, and planned `enum`/`match`/`Option`/`Result`/`?`.
- **Go ergonomics.** Clean syntax with `.` namespace access, `[T]` generics, `defer`, planned implicit `interface`, and planned structured concurrency (`scope`, `spawn`, `chan`, `select`).
- **C11 backend.** `loomc` emits deterministic C11 compiled under strict warnings-as-errors flags into native binaries.

## Repository layout

- `docs/SPEC.md` holds the language, CLI, diagnostic, and milestone specification.
- `crates/loomc/` holds the Rust compiler (`loomc`).
- `.cursor/skills/verify-loom/` holds the project verification skill, feature map, fixtures, and executable runner (`scripts/loom_verify.py`).

## Quickstart

Set `RUSTUP_HOME` and `CARGO_HOME` if your Rust installation is not on the default home path, then build and verify:

```powershell
cargo build --bin loomc
python .cursor/skills/verify-loom/scripts/loom_verify.py doctor
python .cursor/skills/verify-loom/scripts/loom_verify.py run-suite --milestone m0
```

Read `.cursor/skills/verify-loom/SKILL.md` before changing compiler behavior or claiming a feature works.

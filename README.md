# Loom

Loom is a memory-safe compiled programming language that pairs Rust's safety guarantees with Go's low-ceremony ergonomics. It compiles to portable C11 with no garbage collector and no lifetime annotations. The current compiler is `loomc 1.1.0-m5`, implementing M0–M5 end to end, including M5 Desktop Route A (multi-file modules, extended stdlib/linker/FFI, and a WebView2 + headless-RPC desktop shell).

## Core design

- **Mutable Value Semantics (MVS) with non-escaping borrows.** Functions take parameters as `in` (default read-only borrow), `inout` (exclusive mutable borrow), or `sink` (ownership transfer). Borrows cannot be stored in structs or returned from functions.
- **Rust safety without `'a` lifetimes.** Compile-time move tracking, call-site Law of Exclusivity checks, immutable bindings by default (`let` vs `var`), deterministic `drop`, and `enum`/`match`/`Option`/`Result`/`?`.
- **Go ergonomics.** Clean syntax with `.` namespace access, `[T]` generics, implicit `interface` static bounds and fat-pointer dispatch, and structured concurrency (`scope`, `spawn`, `chan`, `select`).
- **Batteries for real tools.** `Map[K, V]`, generational `Pool[T]`/`Id[T]` arena, `extern "C"` FFI with `--link-c`, `--link-lib`, `--lib-dir`, `--include-dir`, and `--subsystem`, `f64`, `Bytes`, `String` extensions, `JsonValue`, `fs_*`/`time_*`, `file_read`/`file_write`, CLI args, `assert`, `int_to_string`, `println`/`eprintln`, plus `loomc fmt` and `loomc test`.
- **Multi-file programs and desktop apps (M5).** `import "<path>"` modules with `pub` visibility and deterministic `loom_mod_<hash12>_` mangling. Repeatable `--runtime webview2|headless-rpc` (both together on Windows for a dual-transport binary) links the same `main.lm` against a strict-C11 Win32 WebView2 shell or a loopback headless HTTP RPC transport through `DesktopConfig`/`DesktopApp`/`desktop_start`.
- **C11 backend.** `loomc` emits deterministic C11 compiled under strict warnings-as-errors flags (MSVC `/std:c11 /W4 /WX`, GCC/Clang `-std=c11 -Wall -Wextra -Werror -pedantic-errors`) into native binaries.

## Repository layout

- `docs/SPEC.md` holds the language, CLI, diagnostic, and milestone specification.
- `docs/M5_DESKTOP_DESIGN.md` holds the M5 desktop architecture, RPC contract, and security design.
- `crates/loomc/` holds the Rust compiler (`loomc`).
- `runtime/` holds the strict-C11 desktop host: shared dispatcher and asset/origin/security logic (`loom_webview_common.c`/`.h`), Win32 WebView2 shell with hand-written C11 COM ABI (`loom_webview_win32.c`, `loom_webview2_c_abi.h`), headless loopback RPC server (`loom_webview_headless.c`), and the vendored x64 `WebView2Loader.dll` under `runtime/third_party/webview2/`.
- `examples/` holds runnable showcase programs (`kv_cli.lm`, `concurrent_pipeline.lm`, `graph_pool.lm`, `ffi_demo.lm`, `math_tests.lm`) and `examples/desktop_notes/` (the M5 desktop notes showcase with multi-file modules and strict-CSP assets).
- `.cursor/skills/verify-loom/` holds the core verification skill, feature map, fixtures, and executable runner (`scripts/loom_verify.py`).
- `.cursor/skills/verify-loom-desktop/` holds the M5 desktop verification skill, 33-case catalog, evidence schema, and executable runner (`scripts/loom_desktop_verify.py`).

## Quickstart

Set `RUSTUP_HOME` and `CARGO_HOME` if your Rust installation is not on the default home path (on this machine: `D:\rust\rustup` and `D:\rust\cargo`), then build `loomc` from the repository root:

```powershell
cargo build --bin loomc
```

Run the M0–M4 examples with the built binary (`target\debug\loomc.exe` on Windows, or put `target/debug` on `PATH` and call `loomc`):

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

Build and run the M5 desktop showcase (`examples/desktop_notes/`, see its `README.md` for the full CLI/RPC reference):

```powershell
.\target\debug\loomc.exe build --runtime webview2 --runtime headless-rpc examples\desktop_notes -o desktop_notes.exe
$env:LOOM_WEBVIEW_USER_DATA_DIR = "$PWD\target\notes-profile"
.\desktop_notes.exe --headless-rpc --data-dir target\notes-data
.\desktop_notes.exe --data-dir target\notes-data
```

Single-transport builds also work: `--runtime headless-rpc` (Windows or Linux/WSL) or `--runtime webview2` (Windows only). The headless transport prints `LOOM_RPC_READY port=<port>` and exits after its idle timeout; the native transport opens the WebView2 window and exits cleanly on close.

See `examples/README.md` for the expected output of each M0–M4 program.

## Verification

```powershell
python .cursor/skills/verify-loom/scripts/loom_verify.py doctor
python .cursor/skills/verify-loom/scripts/loom_verify.py run-suite --milestone all --run-id <run-id>
python .cursor/skills/verify-loom/scripts/loom_verify.py self-check-negative --run-id <run-id>-neg
python .cursor/skills/verify-loom/scripts/loom_verify.py check-evidence artifacts/verify-loom/<run-id>

python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py doctor --json
python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py run-suite --milestone m5 --run-id <run-id>
python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py self-check-negative --run-id <run-id>-neg
python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py cleanup <run-id>
python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py check-evidence artifacts/verify-loom-desktop/<run-id>
```

Read `.cursor/skills/verify-loom/SKILL.md` and `.cursor/skills/verify-loom-desktop/SKILL.md` before changing compiler or desktop runtime behavior or claiming a feature works.

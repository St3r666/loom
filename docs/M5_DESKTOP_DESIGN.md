# Loom M5 Desktop Design (v1.1 Route A: Minimal WebView2 Platform)

This document is the design contract for Loom M5 desktop support on top of `loomc 1.0.0-m4` (`docs/SPEC.md`). Route A uses the installed Microsoft Edge WebView2 Runtime through a C11 Win32 shell and adds the compiler and stdlib pieces the shell needs: multi-file modules, `f64`, `Bytes`, `String` extensions, `Json`, `fs`, `time`, linker flags, and extended `extern "C"` FFI.

Status: design complete, implementation not started. The compiler at `85f8b8ddc8a6cfa9dd410a1b8db1aa62dfcae8ca` reports `"milestone": "m4"`. Every M5 verification case gates as `UNMET_PRECONDITION` until the compiler reports `m5`.

## 1. Goals, non-goals, and real host baseline

### Goals

1. Ship native Windows desktop apps written in one Loom codebase, rendered in the system WebView2 Runtime with no bundled Chromium and no Node runtime.
2. Keep the MVS memory model intact: owned state crosses the UI boundary by value, no GC, no `'a`, no closures that capture mutable state, deterministic `drop` with `live=0` under `LOOM_TRACE_DROPS=1`.
3. Provide one typed JSON-RPC envelope over two transports: native WebView2 `window.chrome.webview.postMessage` and headless loopback HTTP (`--headless-rpc`) for Linux/WSL CI.
4. Fail closed on origin, navigation, asset path, token, and process teardown boundaries.
5. Make every claim executable from `.cursor/skills/verify-loom-desktop/` with a strict evidence schema and ten negative controls.

### Non-goals

- No macOS or Linux native windowing. Linux/WSL runs the headless RPC transport only.
- No custom browser engine, no Electron, no Tauri/Rust runtime, no C++/WinRT, no `/ZW` or C++ exceptions.
- No async/await, no `async` keyword (`async` stays `E0501`).
- No external package registry for Loom. Builtin modules (`fs`, `time`) ship with `loomc`.
- No hot reload, no multi-window API, no auto-updater, no code signing in M5.

### Route A boundary

The native shell is two C11 translation units plus shared code:

- `runtime/loom_webview_win32.c`: Win32 window, STA COM, WebView2 controller, WebMessage bridge, Job Object teardown.
- `runtime/loom_webview_posix.c`: loopback HTTP server and stdio framing for headless builds on Linux/WSL.
- `runtime/loom_webview_common.c` and `runtime/loom_webview_common.h`: envelope parser, token check, asset path canonicalization, navigation allowlist, request queue.
- `runtime/third_party/webview2/`: vendored Microsoft.Web.WebView2 SDK files pinned in `VENDORED.md` with SHA-256 digests.

### Real host baseline (probed 2026-12-26 on this Windows host)

| Probe | Observed value | Source |
| :--- | :--- | :--- |
| OS and Python | Windows 11 Home China 10.0.26300, x64; Python 3.12.7 | `platform`, `python --version` |
| Checkout | `85f8b8ddc8a6cfa9dd410a1b8db1aa62dfcae8ca`, tag `v1.0.0`; `loomc 1.0.0-m4 (rev 85f8b8d, fp 9c606f28be3ce14a)` | `git rev-parse HEAD`, `loomc --version` |
| Existing doctor | `loom_verify.py doctor` exits `0`; `msvc-cl`, `c11_strict=True`, `rtc=True`, `address/undefined/thread=False` | `python .cursor/skills/verify-loom/scripts/loom_verify.py doctor` |
| WebView2 Runtime registry | `HKLM\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}` has `pv=159.0.4402.78`, `name=Microsoft Edge WebView2 Runtime`. Native HKLM and HKCU keys are absent. | `winreg` probe |
| WebView2 Runtime binaries | `C:\Program Files (x86)\Microsoft\EdgeWebView\Application\159.0.4402.55\msedgewebview2.exe`, `...\159.0.4402.72\msedgewebview2.exe`, `...\159.0.4402.78\msedgewebview2.exe` | filesystem probe |
| `WebView2.h` | Not found under `D:\BuildTools2022`, `D:\Windows Kits`, `C:\Program Files\Microsoft Visual Studio`, `C:\Program Files (x86)\Windows Kits`, or `%USERPROFILE%\.nuget\packages` (nor in an initial full audit of `Program Files` / `%LOCALAPPDATA%`). | targeted SDK scan & initial audit |
| `WebView2Loader.dll` | Not present in any SDK root or NuGet cache. An initial broad host audit found 16 copies solely inside unrelated application installs (Autodesk, Google Drive, Listary, Office, OneDrive, WeType, WSL settings, DevToys). `doctor` scans only targeted SDK/NuGet/repo roots (bounded depth) so the SDK scan stays fast (<1s; full `doctor` including `vcvars64.bat` and `wsl gcc` is ~8.4s) and never treats third-party app copies as SDK files. | targeted SDK scan & initial audit |
| Win32 SDK toolchain | `D:\BuildTools2022\VC\Auxiliary\Build\vcvars64.bat`; MSVC cl 19.44.35229.0 (Tools 14.44.35207) | `vcvars64.bat` probe, file version |
| Win32 SDK headers and libs | Windows SDK 10.0.22621.0 at `D:\Windows Kits\10`; `Windows.h`, `ole2.h`, `winhttp.h` under `Include\10.0.22621.0\um`; `User32.Lib`, `Ole32.Lib`, `shell32.lib`, `WS2_32.Lib`, `AdvAPI32.Lib`, `Gdi32.Lib` under `Lib\10.0.22621.0\um\x64` | `vcvars64.bat` `INCLUDE`/`LIB`, filesystem |
| WSL GCC | Ubuntu-22.04, `gcc (Ubuntu 11.4.0-1ubuntu1~22.04.5) 11.4.0` | `wsl gcc --version` |
| Browser automation | `msedge.exe` 159.0.4402.78 at `C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe`; Python `playwright` module importable; `D:\python3.12\Scripts\playwright.exe` present | filesystem, `importlib.util.find_spec` |

Consequences of the baseline:

1. The WebView2 Runtime is installed, so the shell can run on this host once the app ships.
2. The WebView2 SDK is not installed. The repo must vendor `WebView2.h` and the x64 `WebView2Loader.dll` from a pinned `Microsoft.Web.WebView2` NuGet package under `runtime/third_party/webview2/`. The runtime never loads third-party copies found under `Program Files`.
3. The runtime resolves `CreateCoreWebView2EnvironmentWithOptions` and `GetAvailableCoreWebView2BrowserVersionString` with `LoadLibraryW` on the absolute path `<exe_dir>\WebView2Loader.dll` plus `GetProcAddress`. It does not import `WebView2Loader.lib` and does not search `PATH`.
4. Headless RPC builds need only libc, POSIX sockets, and pthreads, so WSL GCC 11.4 covers backend, RPC, drop-balance, and security-contract tests without WebView2.

## 2. M5.1 multi-file module system (`import`)

### Syntax and resolution

Imports appear at top level before other items:

```loom
import "math/geom"
import "./local"
```

- A path without a leading `./` or `../` is a project import. It resolves against the project root: the directory holding the root `.lm` file passed to `loomc`, or the directory argument when a directory is passed.
- A path starting with `./` or `../` is a relative import. It resolves against the directory of the importing file.
- Paths use `/` on every host and omit the `.lm` extension (`import "math/geom"` resolves to `<project_root>/math/geom.lm`). The compiler rejects absolute paths, drive prefixes, `\` separators, an explicit `.lm` suffix or any other file extension, empty segments, `..` segments in project imports, and any resolved file outside the project root with `E0603`.
- The canonical module path is the resolved file's path relative to the project root in lowercase-normalized `/` form. The root file has module path `<root>`.
- `import "math/geom"` binds the local name `geom` in the importing file. Two imports binding the same local name, or one binding the same name as a top-level item, is `E0103`.
- Importing the same canonical module twice in one file is allowed and binds once. Unused imports are allowed and still checked for existence and cycles.

### Visibility and access

- `pub` is allowed on top-level `fn`, `struct`, `enum`, `interface`, and on methods inside `impl`.
- `pub struct` exports its fields for reads and struct literals. `pub enum` exports its variants and payload shapes. `pub interface` exports its method signatures.
- Non-`pub` items are module-private. Referencing a private function, type, enum, interface, or method from another module is `E0602`.
- Access uses dot qualification with the local import name:
  - `geom.Point { x: 1, y: 2 }`
  - `geom.area(p)`
  - `geom.Shape.Circle(3)`
  - `geom.Transform` as an interface type in signatures and bounds
  - `geom.id[int](5)` for a generic function
- Method calls on values (`p.area()`) resolve against the receiver type regardless of module. The method itself must be `pub` if the receiver's type is declared in another module and the call site is outside that module.
- `extern "C"` declarations are private to their module unless the block or each declaration is marked `pub` (`pub extern "C" { ... }`). Extern names keep the M4 reserved-name rules per module.

### Cycle, privacy, and missing-module diagnostics

- Loader runs a deterministic DFS over the import graph from the root. A back-edge (including a self-import) reports `E0601` at the import site with the cycle chain in the message.
- Missing file, non-file target, invalid path form, or read error reports `E0603` at the import site.
- Cross-module access check runs after name resolution and before typecheck, so a private access fails with `E0602` even if the signature would also mismatch.

### Deterministic C11 mangling

- Root module symbols keep M0 to M4 names unchanged so existing emitted C and fixtures stay stable.
- Every imported module symbol gets the prefix `loom_mod_<hash12>_` where `<hash12>` is the first 12 lowercase hex characters of SHA-256 over the canonical module path bytes in UTF-8.
- `hash12` depends only on the module path relative to the project root, never on absolute host paths. Two checkouts in different scratch directories emit identical C11.
- If two distinct module paths in one program share a 12-hex prefix, the compiler widens every colliding module to 16 hex characters, then 24, and records the width in the emitted file header comment.
- Emission order is deterministic: dependencies before dependents, ties broken by canonical module path in UTF-8 byte order. The root module is emitted last so `int main(int argc, char **argv)` stays at the end. Each module block starts with `/* module: <canonical path> */`.
- Every emitted module function is `static` so two modules cannot collide at link time even if a hash collision were forced. Struct and enum typedefs carry the same prefix.

### `loomc` CLI integration

- `check`, `emit-c`, `build`, and `run` accept one root `.lm` file and load its transitive imports. Passing a directory resolves `<dir>/<project>.lm` when exactly one root `.lm` exists and no `main.lm`; otherwise `main.lm`, else `E0603`.
- `--format json` diagnostics report the failing module's file path in `file` relative to the invocation directory.
- `fmt <path...>` formats every `.lm` file under each path recursively. Import lines are formatted as `import "<path>"` with one space and preserved order.
- `test <path...>` collects `test "..."` blocks from each requested file or directory. Tests in imported modules run once per canonical module, deduplicated in deterministic module order, reported as `<module path>::<test name>` for non-root modules.
- `emit-c` output contains all reachable modules and no unreachable files.
- Errors `E0601`, `E0602`, and `E0603` exit `1`; I/O or CLI failures exit `2`; nothing exits `101`.

## 3. M5.2 scalar and data stdlib extensions

### `f64`

`f64` is an IEEE-754 binary64 `Copy` scalar mapped to C `double`. Literals need a decimal point or exponent (`1.0`, `2.5e-3`). There is no implicit conversion between `int` and `f64`.

- Operators: `+`, `-`, `*`, `/`, unary `-`, and comparisons `==`, `!=`, `<`, `<=`, `>`, `>=` follow IEEE-754 semantics (overflow to infinity, `0.0 / 0.0` is NaN, NaN is not equal to itself except `!=` yields true). No trap on float arithmetic.
- `f64_from_int(n: int) -> f64`: exact for values within 2^53, nearest-even rounding otherwise.
- `f64_to_int(x: f64) -> int`: truncates toward zero. Traps with stderr `loom: float out of range` and exit code `102` when `x` is NaN, infinite, or outside `[-9223372036854775808.0, 9223372036854775808.0)`. The range check runs before the C cast, so no C11 undefined behavior is reachable.
- `f64_is_nan(x: f64) -> bool`, `f64_is_finite(x: f64) -> bool`.
- `parse_f64(s: String) -> Result[f64, String]`: strict decimal grammar (`[+-]? (digits [ "." digits? ] | "." digits) ([eE][+-]?digits)?`), full input consumed, no whitespace, no hex, no `inf`/`nan` words. Values whose magnitude exceeds `DBL_MAX` (overflow) or nonzero literals that underflow to zero return `Err("float out of range")`; syntax errors return `Err("invalid float")`.
- `parse_int(s: String) -> Result[int, String]`: optional `+` or `-`, one or more ASCII digits, full input consumed, signed 64-bit range check with `Err("integer out of range")` on overflow and `Err("invalid integer")` on syntax error.
- `f64_to_string(x: f64) -> String`: shortest round-trip decimal (Ryu d2s algorithm compiled into the runtime, no libc `snprintf`), lowercase `e`, explicit exponent sign, NaN as `nan`, infinities as `inf` and `-inf`, negative zero as `-0.0`, and finite integral values print with `.0` (`1.0`). The output is byte-identical under MSVC and GCC.

### `Bytes`

`Bytes` is an owned, non-`Copy` heap byte buffer `{ uint8_t *data; int64_t len; }` with deterministic drop and drop-trace identity like `Vec[T]`.

- `Bytes.new() -> Bytes`, `bytes_from_string(s: String) -> Bytes` (borrows `s`, copies its UTF-8 bytes).
- `b.len() -> int`, `b.is_empty() -> bool`, `b.clone() -> Bytes`.
- `b.push(byte: int)` on a mutable binding; traps `loom: byte out of range` exit `102` when `byte < 0 || byte > 255`.
- `b[i] -> int` and `b[i] = byte` with `0 <= i < b.len()`; out-of-bounds traps `loom: index out of bounds` exit `102`. Index assignment checks both bounds and byte range before writing.
- `for byte in b` yields read-only `int` bytes.
- `file_read_bytes(path: String) -> Result[Bytes, String]` and `file_write_bytes(path: String, data: Bytes) -> Result[(), String]` borrow both arguments. They use `_wfopen`/wide paths on Windows where available and `fopen` on POSIX; partial writes return `Err`.
- `bytes_to_string(b: Bytes) -> Result[String, String]` borrows `b` and validates strict UTF-8 (RFC 3629: no overlong forms, no surrogates, max U+10FFFF). Invalid input returns `Err("invalid utf-8")` and leaves the caller's `Bytes` intact.
- Drop trace prints `[loom-trace] alloc #<id> val=<len>` and `[loom-trace] drop #<id> val=<len>`; `LOOM_TRACE_DROPS=1` ends `live=0`.

### `String` extensions

- `s.trim() -> String`: removes leading and trailing ASCII whitespace (`0x20`, `\t`, `\n`, `\r`, `\f`, `\v`) and returns a new `String`.
- `s.contains(needle: String) -> bool`, `s.starts_with(prefix: String) -> bool`, `s.ends_with(suffix: String) -> bool`: byte-exact searches, borrow both strings.
- `s.replace(from: String, to: String) -> String`: left-to-right non-overlapping replacement; empty `from` returns `s.clone()`.
- `s.split(sep: String) -> Vec[String]`: splits on byte-exact `sep`; empty `sep` traps `loom: empty separator` exit `102`; a trailing separator yields a trailing empty `String`; `"".split(",")` yields one empty `String`.
- `s.slice(start: int, end: int) -> String`: byte range `0 <= start <= end <= s.len()`; traps `loom: string index out of bounds` exit `102` on range violation and `loom: invalid utf-8 boundary` exit `102` when `start` or `end` splits a UTF-8 code point. The result copies the slice bytes into a new `String`.
- Existing `s.len()` remains the UTF-8 byte length, matching M1.

### `JsonValue`

```loom
pub struct JsonEntry {
    key: String,
    value: JsonValue,
}

pub enum JsonValue {
    Null,
    Bool(bool),
    Int(int),
    Float(f64),
    Str(String),
    Arr(Vec[JsonValue]),
    Obj(Vec[JsonEntry]),
}
```

- M5 extends `Vec[T]` element types to owned enums, including the recursive `JsonValue` through its heap-backed `Vec` fields. Emitted C11 forward-declares `typedef struct LoomJsonValue LoomJsonValue;` before `LoomVec_JsonValue` (`LoomJsonValue *data; int64_t len; int64_t cap;`) and `LoomJsonEntry` / `LoomVec_JsonEntry`, so recursive storage goes strictly through heap pointers and compiles under strict C11 with no incomplete-type errors. Drop recurses through `Arr` and `Obj` in reverse element order.
- `json_parse(text: String) -> Result[JsonValue, String]` borrows `text`. It accepts strict RFC 8259 JSON only: no comments, no trailing commas, no single quotes, no NaN/Infinity tokens, strings must be valid UTF-8, `\uXXXX` with surrogate pairs decoded, lone surrogates rejected. Number tokens without `.` or exponent parse as `Int`; tokens with `.` or exponent parse as `Float`; an integer token outside signed 64-bit range is `Err("json integer out of range")`.
- Nesting depth counts open arrays plus open objects and is capped at `64`. Depth 65 returns `Err("json depth limit exceeded")` before recursing further, so deeply nested input cannot overflow the C stack.
- Duplicate object keys keep the last value and drop the previous value. Object key order as parsed is preserved in `Obj`; `json_get` scans from the end first.
- `json_stringify(v: JsonValue) -> String` borrows `v` and emits compact JSON with no insignificant whitespace. Object entries sort by key UTF-8 bytes in ascending order. Strings escape `"`, `\`, and control bytes below `0x20` using `\b`, `\f`, `\n`, `\r`, `\t`, or `\u00XX`; `/` is not escaped; valid non-ASCII UTF-8 passes through. Non-finite `Float` values serialize as `null`.
- Accessors borrow the input and return owned clones: `json_get(v: JsonValue, key: String) -> Option[JsonValue]`, `json_at(v: JsonValue, index: int) -> Option[JsonValue]`, `json_as_int(v: JsonValue) -> Option[int]`, `json_as_f64(v: JsonValue) -> Option[f64]` (also accepts `Int`), `json_as_bool(v: JsonValue) -> Option[bool]`, `json_as_string(v: JsonValue) -> Option[String]`, `json_as_array(v: JsonValue) -> Option[Vec[JsonValue]]`, `json_type_name(v: JsonValue) -> String` (`null`, `bool`, `int`, `float`, `string`, `array`, `object`).
- Every error path and accessor keeps drop trace balanced: `LOOM_TRACE_DROPS=1` must report `live=0` after parse success, parse error, stringify, and cloned accessors.

### `fs` and `time`

- `fs_exists(path: String) -> bool`, `fs_is_dir(path: String) -> bool`: borrow `path`, return `false` on any lookup error.
- `fs_mkdir_all(path: String) -> Result[(), String]`: creates missing parents; existing directory succeeds.
- `fs_remove_file(path: String) -> Result[(), String]`: removes one regular file; removing a directory or missing path returns `Err`.
- `fs_remove_dir_all(path: String) -> Result[(), String]`: refuses empty paths, `.`, `..`, filesystem roots, and any path whose final component is a symlink or Windows reparse point (`Err("refusing to remove unsafe path")`). During recursion it does not follow symlinks or junctions and removes them as links only.
- `fs_list_dir(path: String) -> Result[Vec[String], String]`: returns entry names only (no directory prefix), excludes `.` and `..`, sorted by UTF-8 byte order ascending. Missing or non-directory path returns `Err`.
- `time_unix_ms() -> int`: wall clock milliseconds since 1970-01-01T00:00:00Z, may step.
- `time_monotonic_ms() -> int`: monotonic milliseconds from `QueryPerformanceCounter` on Windows and `CLOCK_MONOTONIC` on POSIX; never decreases.
- `time_sleep_ms(ms: int)`: negative `ms` traps `loom: negative sleep` exit `102`; zero returns immediately.

## 4. M5.3 linker and FFI extensions

### Build flags

Repeatable flags on `build` and `run` only. Unknown flags remain CLI errors (`exit 2`).

| Flag | MSVC mapping | GCC/Clang mapping |
| :--- | :--- | :--- |
| `--link-lib <name>` | `<name>.lib` appended to link inputs | `-l<name>` |
| `--lib-dir <dir>` | `/LIBPATH:<dir>` | `-L<dir>` |
| `--include-dir <dir>` | `/I<dir>` on C sources | `-I<dir>` on C sources |
| `--subsystem console\|windows` | `/SUBSYSTEM:CONSOLE` or `/SUBSYSTEM:WINDOWS /ENTRY:mainCRTStartup` | `console` accepted as no-op; `windows` reports `E0604` |

### Argument safety

- `--link-lib` accepts only `^[A-Za-z0-9_.+-]+$` with an optional trailing `.lib` or `.a` stripped for GCC `-l` and normalized to `.lib` on MSVC. Leading `-` or `/` is rejected by the pattern.
- `--lib-dir` and `--include-dir` reject empty values, NUL, CR, LF, `"`, `&`, `|`, `<`, `>`, `^`, `%`, `!`, and any command-shell metacharacter with `E0604`.
- `loomc` never concatenates user values into a `cmd.exe` command line. It captures the `vcvars64.bat` environment once by running a fixed generated batch file with no user input, then spawns `cl.exe` or `link.exe` directly with an argv list. GCC/Clang spawns also use argv lists with no shell.
- `--subsystem windows` on a non-Windows host reports `E0604`. `loomc run --subsystem windows` builds and waits for the process; the application still controls its own exit code.
- Extra libraries are appended after the generated objects and `--link-c` objects. The existing `--link-c`, `--cc`, and `--sanitize` contracts stay unchanged.

### `extern "C"` extensions

- Parameter and return types add `f64` (C `double`) and `RawPtr` (C `void *`).
- `RawPtr` is a `Copy` scalar. Loom code cannot dereference it, do pointer arithmetic, or create one from an integer. It is produced by FFI calls, accepted by FFI calls, compared by `raw_is_null(p: RawPtr) -> bool`, stored in structs and enums, and dropped as a no-op.
- Extern `String` parameters stay read-only `const char *` borrows. Returning an owned `String` from `extern "C"` is rejected with `E0604` because ownership of an FFI-returned buffer is undefined. `sink` on extern parameters is also `E0604`.
- Returning `RawPtr` is valid for handle-style library APIs. M5.4 uses this to wrap WebView2 handles inside runtime-owned RAII structs; Loom code never sees those handles.

## 5. M5.4 WebView2 desktop shell architecture (`loom_webview`)

### Runtime selection

- `loomc build` and `loomc run` add repeatable `--runtime webview2` or `--runtime headless-rpc`. Passing both selects a dual build: Win32 WebView2 shell plus loopback HTTP; at run time `--headless-rpc` or `DesktopConfig.headless_rpc = true` selects the headless transport in the same binary.
- Using any desktop builtin without an enabled desktop runtime is `E0605`.
- `--runtime webview2` links `runtime/loom_webview_win32.c`, `runtime/loom_webview_common.c`, and the Win32 system libs `user32.lib`, `ole32.lib`, `shell32.lib`, `advapi32.lib`, `ws2_32.lib`. `--runtime headless-rpc` links `runtime/loom_webview_posix.c` and `runtime/loom_webview_common.c` with `-pthread` on POSIX.

### WebView2 discovery and initialization (Win32)

1. Locate `<exe_dir>` with `GetModuleFileNameW`.
2. `LoadLibraryW(L"<exe_dir>\\WebView2Loader.dll")`. An optional `LOOM_WEBVIEW2_LOADER` absolute path overrides only for developer diagnostics; relative paths are rejected. Failure returns `Err("WebView2Loader.dll not found next to executable")`.
3. Resolve `CreateCoreWebView2EnvironmentWithOptions` and `GetAvailableCoreWebView2BrowserVersionString`. A failed version probe or missing runtime returns `Err("Microsoft Edge WebView2 Runtime not installed")`.
4. Create the runtime-owned UI thread with `CreateThread`. On that thread call `CoInitializeEx(NULL, COINIT_APARTMENTTHREADED)`, register the window class, create the hidden-then-shown top-level window, create the environment with a `ICoreWebView2EnvironmentOptions` carrying `AdditionalBrowserArguments` built only from validated runtime fields, then create the controller and `ICoreWebView2`.
5. Apply settings: disable context menus and status bar; enable built-in error page only in debug builds; keep DevTools disabled unless `devtools_port > 0`.
6. Anchor the virtual origin `https://app.loom.local/` and register `AddWebResourceRequestedFilter(L"https://app.loom.local/*", COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)`. The `WebResourceRequested` handler resolves every request against `canonical_asset_root_wide` (rejecting traversal and symlinks/reparse points with `403`), serves `/__loom/bootstrap.js` directly from memory with `Cache-Control: no-store`, and returns a custom `ICoreWebView2WebResourceResponse` carrying the required CSP, `X-Content-Type-Options`, and `Referrer-Policy` headers on every response.
7. Register `add_WebMessageReceived`, `add_NavigationStarting`, `add_NewWindowRequested`, `add_WebResourceRequested`, and `add_DocumentTitleChanged` for the window title.
8. Install the session bootstrap script with `AddScriptToExecuteOnDocumentCreated` so `window.__LOOM_TOKEN` is defined in the document initialization context before page scripts run (and keep `/__loom/bootstrap.js` available as a same-origin external script for transport parity). Navigate to `https://app.loom.local/<entry>`.
9. The minimal COM vtable declarations in `loom_webview_win32.c` come from the vendored `WebView2.h`. If the header is unavailable in an offline build, `LOOM_WEBVIEW2_MINIMAL_COM` selects hand-written C vtable structs with the same GUIDs and slot order; `WebView2Loader.dll` is still required at run time because it is the only documented exporter of the environment factory.

The loader DLL and header are vendored in `runtime/third_party/webview2/` with a `VENDORED.md` recording the NuGet package version and SHA-256 digests. The repo never copies the unrelated `WebView2Loader.dll` files found on this host.

### Loom-facing API

```loom
pub struct DesktopConfig {
    title: String,
    asset_root: String,
    entry: String,
    width: int,
    height: int,
    devtools_port: int,
    headless_rpc: bool,
    rpc_timeout_ms: int,
}

pub struct RpcRequest {
    id: int,
    method: String,
    params: JsonValue,
}

pub struct RpcResponse {
    id: int,
    ok: bool,
    result: JsonValue,
    error: String,
}

pub struct DesktopApp { ... }

fn desktop_start(cfg: sink DesktopConfig) -> Result[DesktopApp, String]
impl DesktopApp {
    fn next_request(inout self) -> Option[RpcRequest]
    fn reply(inout self, resp: sink RpcResponse)
    fn close(inout self)
}
```

- `DesktopConfig` is consumed (`sink`) so its owned `String`s move into the runtime config copy or are dropped on error; no borrow escapes.
- `width` and `height` must be positive and at most `8192`; invalid values return `Err("invalid window size")`. `entry` must be a relative path with no `..` inside `asset_root`. `rpc_timeout_ms` of `0` means wait indefinitely.
- On failure `desktop_start` returns `Err(message)` after releasing every runtime object; error messages never include the session token.

### MVS ownership and threading model

- The Win32 UI thread owns every COM interface, the HWND, the WebView2 controller, and the browser environment. Loom code never calls COM.
- `desktop_start` spawns that runtime-owned UI thread and returns after the page reaches `NavigationCompleted` or the startup timeout (10 seconds). Startup failure returns `Err` after joining the UI thread.
- Incoming web messages are parsed on the UI thread by `ICoreWebView2WebMessageReceivedEventHandler` into an owned runtime queue entry holding `id`, `method` string, `params` bytes. The event handler never runs Loom code and never blocks.
- The Loom thread calls `app.next_request()`, which waits on a condition variable for the queue. When an entry is available it parses `params` into an owned `JsonValue` tree and returns `Some(RpcRequest)`. The queue holds at most 64 entries; a 65th entry is answered immediately with `{"id": <id>, "ok": false, "error": "queue full"}` without entering Loom.
- `app.reply(resp)` moves the owned `RpcResponse` into the UI queue and wakes the UI thread. On the UI thread the runtime serializes `{"id", "ok", "result"}` or `{"id", "ok", "error"}` and calls `PostWebMessageAsJson` on the STA. The Loom thread drops its copy immediately after enqueue, so no value is shared across threads.
- `app.next_request()` returns `None` after `close()` or user window close once queued requests are drained. Every drained `RpcRequest` is dropped deterministically.
- `RpcRequest`, `RpcResponse`, `DesktopConfig`, and `DesktopApp` are non-`Copy` owned values. `DesktopApp` drop calls runtime close if the caller did not. No closures are required, no `'a`, no GC, and no shared mutable Loom state exists.
- Malformed JSON, missing or wrong token, non-integer or non-positive `id`, non-string `method`, or payload larger than 1 MiB is rejected by the runtime before queueing; the runtime logs a short line to stderr without the token and drops the message.
- Under `LOOM_TRACE_DROPS=1`, a full create, request, reply, close, drop sequence ends with `[loom-trace] summary allocs=<A> drops=<A> live=0`.

### Dual transport parity

Both transports carry the same logical envelope:

- Request: `{"token": "<32 lowercase hex>", "id": <positive int>, "method": "<string>", "params": <json>}`.
- Response: `{"id": <positive int>, "ok": true, "result": <json>}` or `{"id": <positive int>, "ok": false, "error": "<string>"}`.

Native transport:

- Page calls `window.chrome.webview.postMessage(JSON.stringify(frame))`.
- Runtime injects `window.__LOOM_TOKEN` and a shared `bridge.js` exposes `window.loom.rpc(method, params)` returning a Promise keyed by `id`. Incoming `window.chrome.webview` `message` events with `{"id", "ok", "result"|"error"}` settle the Promise.
- `window.__LOOM_TOKEN` is also served for the headless transport by the reserved `/__loom/bootstrap.js` endpoint, so `assets/` files are identical across transports.

Headless transport (`--headless-rpc` or `--runtime headless-rpc`):

- Runtime binds a TCP listener on `127.0.0.1:0` and prints exactly one readiness line to stdout: `LOOM_RPC_READY port=<port>`.
- `GET /` and `GET /<asset>` serve files from `asset_root` with the same canonical path checks and CSP headers as the native shell. `GET /__loom/bootstrap.js` serves the token bootstrap script.
- `POST /rpc` requires `X-Loom-Token` equal to `LOOM_RPC_TOKEN` (environment) or the runtime-generated token, and the body must be a JSON frame whose `token` field also matches. Responses are `200 application/json` with the response envelope. Bad token returns `403`, malformed JSON returns `400`, payload over 1 MiB returns `413`.
- On POSIX, `LOOM_RPC_TOKEN` is required in headless mode; if absent the runtime generates 128 bits from `/dev/urandom` and writes it to `<user_data_dir>/rpc_token` mode `0600`. On Windows the token always comes from `BCryptGenRandom`.
- The same runtime queue (`desktop_start`, `next_request`, `reply`, `close`) serves both transports, so Loom application code has no transport branches.

### Isolated profiles and Job Object teardown

- `LOOM_WEBVIEW_USER_DATA_DIR` is mandatory for the native transport. If unset, empty, or not an absolute path without `..` segments (on Windows, requiring a drive letter or UNC root), `desktop_start` returns `Err("LOOM_WEBVIEW_USER_DATA_DIR is required")`. The runtime never falls back to `%LOCALAPPDATA%` or a shared WebView2 profile.
- The runtime creates the directory if absent, resolves it, and passes it as the WebView2 `userDataFolder`. The verification runner sets it per run to `<scratch>/loom-desktop-verify-<run-id>/webview2-profile-<pid>-<hex8>`.
- At startup the runtime creates a Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` and `JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION` (without `JOB_OBJECT_LIMIT_BREAKAWAY_OK`, preventing descendants from breaking away), then assigns the current process with `AssignProcessToJobObject`. WebView2 browser and renderer processes spawn as descendants and inherit the job.
- When `LOOM_DESKTOP_PID_LOG` points to an absolute path, the runtime records the WebView2 browser PID (`ICoreWebView2::get_BrowserProcessId`) and all Job Object member PIDs (`QueryInformationJobObject` with `JobObjectBasicProcessIdList`), appending one JSON line per observed PID with its `GetProcessTimes` creation time. The verification runner aggregates these into `pids.json`.
- Teardown order on `app.close()` or window close: post close to the UI thread, call `ICoreWebView2Controller::Close()`, release WebView2 interfaces, destroy the window, pump remaining messages, call `CoUninitialize`, join the UI thread (5 second timeout), then `TerminateJobObject` if the UI thread did not exit, then wait up to 5 seconds for tracked PIDs to exit. A tracked PID that survives is verified by opening one Win32 handle (`PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | SYNCHRONIZE`), matching `GetProcessTimes` against the recorded creation time, and calling `TerminateProcess` + `WaitForSingleObject` on that same handle — zero TOCTOU PID-reuse race and never by image name.
- The runtime never calls `taskkill /IM`, never kills `msedgewebview2.exe` by name, and never enumerates unrelated system processes for termination. Other applications (Edge, Teams, Alma, Office) share the `msedgewebview2.exe` image name.
- If the Loom process exits or crashes without `close`, the OS closes the job handle and terminates the job's remaining processes. The verification runner still checks tracked PIDs after teardown and records any survivor in `process_cleanup.lingering_pids_after_teardown`.

## 6. Security and origin isolation contract (fail-closed)

### Trusted origin and navigation allowlist

- Native origin is `https://app.loom.local/` served only through the virtual host mapping. Every other scheme and host is external.
- `NavigationStarting` allows only URLs whose scheme is `https` and host is `app.loom.local` with no userinfo and no non-default port. Any other URL, including `http:`, `file:`, `data:`, `javascript:`, `blob:`, `ms-appx:`, and external `https:` hosts, sets `Cancel = TRUE` and logged with the blocked URL without query values.
- `NewWindowRequested` cancels every popup and sets `Handled = TRUE`.
- External links in page content are rendered inert; the bridge never navigates the shell.
- Headless transport applies the same rule in `bridge.js`: requests to other origins are blocked by CSP (`connect-src 'self'`) and the HTTP server rejects any request whose `Host` header is not `127.0.0.1:<port>` or `localhost:<port>` with `403` to prevent DNS rebinding.

### Local asset serving and path canonicalization

- `asset_root` is resolved once at startup with `GetFinalPathNameByHandleW` (Windows) or `realpath` (POSIX) and recorded as the canonical root.
- Native `WebResourceRequested` intercepts `https://app.loom.local/*` and rejects any URL whose percent-decoded path contains NUL, `%2f`/`%5c` smuggling that changes segments, a `..` segment, a drive prefix, or a resolved path outside the canonical root (including symlinks or Windows reparse points). Rejections return HTTP `403`.
- Headless HTTP server performs the same decode, segment check, and canonical containment check on every `GET`; any escaping request returns `403`, a missing file returns `404`, and only regular files are served. Symlinks or junctions that resolve outside the root are `403`.
- Reserved path `/__loom/bootstrap.js` is always generated in memory by the host with `Cache-Control: no-store` and never read from disk, even if a file with that name exists in `assets/`.

### Session token and RPC authentication

- Each launch generates a 128-bit token from `BCryptGenRandom` (Windows) or `/dev/urandom`/`getrandom` (POSIX), encoded as 32 lowercase hex characters.
- Native: token is injected with `AddScriptToExecuteOnDocumentCreated`; every `WebMessageReceived` handler verifies `ICoreWebView2WebMessageReceivedEventArgs::get_Source(&source)` matches the exact trusted origin `https://app.loom.local/` (scheme `https`, host `app.loom.local`, no userinfo, no non-default port) and checks the frame's `token` field with a constant-time comparison. Child iframes are additionally disallowed at the document layer by CSP (`frame-src 'none'; child-src 'none'`).
- Headless: token comes from `LOOM_RPC_TOKEN` or `<user_data_dir>/rpc_token`; every `POST /rpc` requires a matching `X-Loom-Token` header and matching body `token`.
- Tokens never go in URLs, logs, manifests, evidence files, or command lines. Verification helpers pass `LOOM_RPC_TOKEN` through the child environment only and redact it from captured output.

### Content security policy and response headers

- Native host attaches on every document and asset response through `WebResourceRequested`: `Content-Security-Policy: default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; frame-src 'none'; child-src 'none'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'`, `X-Content-Type-Options: nosniff`, and `Referrer-Policy: no-referrer`.
- Headless server sends the identical headers on HTML and asset responses, plus `Cache-Control: no-store` on `/__loom/bootstrap.js`.
- Inline scripts and inline event handlers are not allowed. The showcase app uses external `/__loom/bootstrap.js`, `bridge.js`, `app.js`, and `style.css` only.

### DevTools and CDP

- DevTools and remote debugging are disabled by default (`devtools_port == 0`). No `--remote-debugging-port` or `--remote-debugging-address` argument is passed to WebView2 in that case.
- Opt-in `devtools_port` accepts only `1024` through `65535` (while `0` in `DesktopConfig` keeps DevTools disabled). Any nonzero `devtools_port` outside `1024..65535` causes `desktop_start` to return `Err("devtools port out of range")`, and the showcase app CLI rejects an explicit `--devtools-port` outside `1024..65535` (including `--devtools-port 0` or `--devtools-port 80`) at startup with exit `1`.
- When enabled, the runtime passes `--remote-debugging-port=<port> --remote-debugging-address=127.0.0.1` and `--remote-allow-origins=http://127.0.0.1:<port>`. The port binds to loopback only. Release builds expose no flag to enable it.
- The verification harness uses `--devtools-port <ephemeral>` strictly on `127.0.0.1` to capture DOM and screenshot evidence, and verifies that the default launch has no listening CDP port.
- For headless UI checks the harness may launch system Edge through Playwright against the loopback HTTP origin. That Edge process is tracked by exact PID like every other spawned process.

### Process hygiene

- Cleanup removes only `<scratch>/loom-desktop-verify-<run-id>` and the isolated profile inside it.
- Cleanup kills only exact PIDs recorded in `<scratch>/loom-desktop-verify-<run-id>/pids.json` that are still alive, after a start-time match. It never kills by image name.
- `artifacts/verify-loom-desktop/<run-id>/` is never deleted by cleanup.

## 7. Error code registry (`E0601`–`E0605`) and exit code contract

| Code | Stage | Meaning | Milestone |
| :--- | :--- | :--- | :--- |
| `E0601` | Module loader | Import cycle, including self-import. Message includes the cycle chain. | M5.1 |
| `E0602` | Module loader / resolve | Access from another module to a non-`pub` function, type, enum, interface, variant, or method. | M5.1 |
| `E0603` | Module loader | Missing or unreadable module file, or invalid import path form (absolute path, drive prefix, backslash separator, explicit `.lm` suffix or invalid extension, `..` escape outside the project root). Duplicate local binding collisions remain `E0103`. | M5.1 |
| `E0604` | CLI / FFI | Forbidden linker or FFI option: shell metacharacters in `--link-lib`, `--lib-dir`, or `--include-dir`; `--subsystem windows` on a non-Windows target; invalid `extern "C"` signature (`sink` parameter, owned `String` return, unknown type). | M5.3 |
| `E0605` | Desktop compile | Desktop builtin (`desktop_start`, `DesktopApp`, `RpcRequest`, `RpcResponse`, `DesktopConfig`) used without `--runtime webview2` or `--runtime headless-rpc`; desktop runtime requested for an unsupported target. | M5.4 |

Diagnostics use the existing `docs/SPEC.md` text and JSON formats (`--format json`) and exit `1`. CLI usage errors stay `exit 2`. Loom runtime traps exit `102` with these exact stderr lines:

| Trap message | Trigger |
| :--- | :--- |
| `loom: float out of range` | `f64_to_int` on NaN, infinite, or out-of-range value |
| `loom: byte out of range` | `Bytes.push` or byte index assignment outside `0..255` |
| `loom: index out of bounds` | `Vec`, `Bytes`, or `args_get` out-of-range access |
| `loom: string index out of bounds` | `String.slice` range violation |
| `loom: invalid utf-8 boundary` | `String.slice` splitting a code point |
| `loom: empty separator` | `String.split` with empty separator |
| `loom: negative sleep` | `time_sleep_ms` negative argument |

Exit code `101` remains an unhandled Rust compiler panic and is always a bug. Crash-class exits for verification are `101`, negative POSIX signals, and Windows NTSTATUS values `>= 0xC0000000`. Desktop startup problems are returned as `Err(String)` from `desktop_start`; an application that propagates that error exits with its chosen code (`1` in the examples). Headless port bind failure or missing WebView2 runtime never aborts or panics.

## 8. Reference showcase desktop app (`examples/desktop_notes/`)

The showcase proves modules, JSON, fs, time, headless RPC, native WebView2, structured concurrency, and drop balance in one app.

### Layout

```text
examples/desktop_notes/
  main.lm          root module: CLI args, DesktopConfig, RPC dispatch loop, scope worker
  notes.lm         pub module: Note struct, store load/save with json_parse/json_stringify
  search.lm        pub module: case-insensitive ASCII substring filter, sorted results
  export.lm        pub module: export job formatting and summary counts
  assets/
    index.html     note list, search box, editor form, export button
    bridge.js      shared transport bridge for WebView2 and headless HTTP
    app.js         UI logic calling window.loom.rpc
    style.css      layout and theme
  README.md        run commands and RPC method table
```

Runtime data lives under `--data-dir <dir>` or `<scratch>/desktop_notes_data` passed by the verifier. The app writes `notes.json`, `export.json`, and uses `fs_mkdir_all` on startup.

### Data model

```loom
pub struct Note {
    id: int,
    title: String,
    body: String,
    updated_ms: int,
}
```

`notes.lm` owns a `Vec[Note]` loaded from `notes.json` when present. IDs are allocated as `max_existing_id + 1`, starting at `1`. Persistence writes the whole store with `json_stringify` (sorted keys, deterministic bytes) to `notes.json` after every mutation.

### RPC methods

| Method | Params | Result | Error cases |
| :--- | :--- | :--- | :--- |
| `notes.list` | `{}` | `{"notes": [{"id","title","body","updated_ms"}, ...]}` sorted by `id` ascending | none |
| `notes.create` | `{"title": string, "body": string}` | `{"id": int}` | missing/wrong field type -> error |
| `notes.update` | `{"id": int, "title": string, "body": string}` | `{"updated": true}` | unknown id -> `"note not found"` |
| `notes.delete` | `{"id": int}` | `{"deleted": true}` | unknown id -> `"note not found"` |
| `notes.search` | `{"query": string}` | `{"results": [note...]}` sorted by `id` | non-string query -> error |
| `export.start` | `{}` | `{"started": true}` | none |
| `export.status` | `{}` | `{"done": bool, "path": string}` | none |
| `app.version` | `{}` | `{"version": "m5-desktop-notes"}` | none |

Unknown methods return `{"id", "ok": false, "error": "unknown method: <name>"}`. Error strings never include internal paths except the `export.status` path relative to `<data_dir>` (`export.json`).

### Concurrency and ownership design

- `main` parses `--headless-rpc`, `--data-dir <dir>`, and `--devtools-port <port>` from `args_get`, builds `DesktopConfig`, and matches `desktop_start(move cfg)` into a mutable `var app: DesktopApp` binding. Responses move into `app.reply(move resp)`.
- The request loop runs inside a `scope |s|` block with two immutable `let` channel bindings created before the scope: `let export_jobs = chan[ExportJob](8)` and `let export_done = chan[String](4)`. Using `let` keeps them read-only captures, satisfying M3's `E0401` rule.
- One writer task is spawned directly in the scope block: `s.spawn(|| { ... })`. It receives jobs from `export_jobs`, builds the export JSON using `export.lm`, writes `export.json` with `file_write`, and sends the completion path (`"export.json"`) on `export_done` after the write succeeds.
- `export.start` sends an owned `ExportJob` containing a cloned snapshot of notes (`export_jobs.send(move job)`), marks `export_in_flight = true`, and replies `{"started": true}` immediately. The writer runs on its own thread while the main loop keeps serving RPC requests from the WebView2 UI thread. `export.status` polls `export_done` non-blockingly via `select { p = export_done.recv() => { ... }, default => { ... } }`, updating completion state only after the writer finishes flushing `export.json` (avoiding any partial-file race).
- At scope exit the runtime closes captured channels, the writer drains and exits, the scope joins, and all owned values drop.
- `defer app.close()` guarantees the window and WebView2 profile close on every exit path.

### Headless and native use

```sh
loomc build --runtime webview2 --runtime headless-rpc examples/desktop_notes -o desktop_notes
desktop_notes --headless-rpc --data-dir scratch/notes-data
desktop_notes --data-dir scratch/notes-data
```

The same binary runs both transports. The verifier launches the headless build in WSL for fast RPC, persistence, concurrency, and security checks, and launches the native build on Windows for DOM and screenshot evidence.

## 9. Phased delivery waves (M5-A through M5-D) and parallel worktree plan

### Waves

| Wave | Scope | Verification exit gate |
| :--- | :--- | :--- |
| M5-A | M5.1 modules (`import`, `pub`, `mod.sym`, `E0601`–`E0603`, mangling, CLI integration) and M5.2 scalars (`f64`, `Bytes`, `String` extensions). | `verify-loom` `run-suite --milestone all` still `PASS`; `verify-loom-desktop` `modules-and-imports` and `f64-string-json-fs` scalar cases `PASS`; `doctor` reports `active_milestone=m5`. |
| M5-B | M5.2 data (`JsonValue`, `json_parse` depth 64, `json_stringify`, `fs`, `time`) and M5.3 linker/FFI (`--link-lib`, `--lib-dir`, `--include-dir`, `--subsystem`, `f64`/`RawPtr`, `E0604`). | `f64-string-json-fs` and `ffi-linker-and-subsystem` all `PASS`; `verify-loom` still `PASS`. |
| M5-C | M5.4 `loom_webview` runtime, vendored WebView2 SDK, headless transport, Job Object teardown, security contract, desktop builtins (`E0605`). | `webview2-shell-and-rpc` all `PASS` on Windows; headless subset `PASS` in WSL; no lingering PIDs; `live=0`. |
| M5-D | `examples/desktop_notes/`, full suite promotion, visual DOM/PNG capture, `docs/SPEC.md` M5 section, `SKILL.md` Sync commit advance. | `verify-loom-desktop` `run-suite --milestone all` exits `0` with `check-evidence [OK]`; `self-check-negative` still 10/10; `verify-loom` still `PASS`. |

### Parallel worktree plan

Worktrees branch from `main` and are integrated in wave order. Two worktrees run concurrently **only** when their owned write sets are strictly disjoint (linear independence: zero shared source files, separate `--target-dir target/<worktree>`, separate scratch dirs, separate git worktrees). Shared compiler integration files (`crates/loomc/src/main.rs`, `ast.rs`, `parser.rs`, `checker.rs`, `codegen.rs`, `stdlib.rs`) have a single owner per step.

#### Wave M5-A (parallel disjoint worktrees + short serial integration)

| Worktree | Owned files (write — strictly disjoint) | Must not edit |
| :--- | :--- | :--- |
| `m5-a-modules` | `crates/loomc/src/modules.rs` (new), `crates/loomc/src/ast.rs`, `crates/loomc/src/parser.rs`, `crates/loomc/src/checker.rs`, `crates/loomc/src/codegen.rs`, `crates/loomc/src/fmt.rs`, `crates/loomc/src/test_runner.rs`, `crates/loomc/src/main.rs` | `crates/loomc/src/stdlib_m5.c.inc`, `crates/loomc/src/ryu_d2s.c.inc`, `crates/loomc/src/stdlib.rs`, `runtime/`, `examples/desktop_notes/` |
| `m5-a-scalars-rt` | `crates/loomc/src/ryu_d2s.c.inc` (new, shortest round-trip `f64_to_string`), `crates/loomc/src/stdlib_m5.c.inc` (new, `f64`, `Bytes`, `String` C11 runtime helpers), `crates/loomc/src/stdlib_m5_spec.rs` (new, pure signature/builtin registry module + unit tests) | `crates/loomc/src/modules.rs`, `ast.rs`, `parser.rs`, `checker.rs`, `codegen.rs`, `fmt.rs`, `test_runner.rs`, `main.rs`, `runtime/` |

After both worktrees merge cleanly without file overlap, a single serial integration step (`m5-a-wire`) connects `lexer.rs`, `ast.rs`, `parser.rs`, `checker.rs`, `codegen.rs`, and `stdlib.rs` to `stdlib_m5_spec.rs` and `stdlib_m5.c.inc`, and runs the M5-A verification gate.

#### Wave M5-B (parallel disjoint worktrees after M5-A + short serial integration)

| Worktree | Owned files (write — strictly disjoint) | Must not edit |
| :--- | :--- | :--- |
| `m5-b-data-rt` | `crates/loomc/src/json_rt.c.inc` (new, depth-64 JSON parser & sorted stringifier), `crates/loomc/src/fs_time_rt.c.inc` (new, `fs_*` and `time_*` C11 helpers), `crates/loomc/src/data_m5_spec.rs` (new, builtin signatures & unit tests) | `crates/loomc/src/toolchain.rs`, `crates/loomc/src/ffi.rs`, `crates/loomc/src/main.rs`, `crates/loomc/src/checker.rs`, `crates/loomc/src/codegen.rs`, `runtime/` |
| `m5-b-link-ffi` | `crates/loomc/src/ffi.rs` (new, linker flag validation `E0604` & `RawPtr`/`f64` extern rules), `crates/loomc/src/toolchain.rs`, `crates/loomc/src/main.rs` (`--link-lib`, `--lib-dir`, `--include-dir`, `--subsystem` parsing) | `crates/loomc/src/json_rt.c.inc`, `crates/loomc/src/fs_time_rt.c.inc`, `crates/loomc/src/data_m5_spec.rs`, `crates/loomc/src/modules.rs`, `runtime/` |

After both merge cleanly, a single serial integration step (`m5-b-wire`) registers `JsonValue`/`fs`/`time` and `ffi.rs` hooks into `stdlib.rs`, `checker.rs`, and `codegen.rs`, and runs the M5-B verification gate.

#### Waves M5-C and M5-D (parallel disjoint assets + runtime, then serial integration)

- `m5-c-runtime` owns `runtime/**`, `crates/loomc/src/desktop.rs` (new desktop builtins), `crates/loomc/src/main.rs` (`--runtime` wiring), `crates/loomc/src/toolchain.rs` (desktop libs), `runtime/third_party/webview2/VENDORED.md`, and `crates/loomc/src/checker.rs` (`E0605` hooks).
- `m5-d-assets` may run in parallel with `m5-c-runtime` owning ONLY `examples/desktop_notes/assets/**`, `examples/desktop_notes/README.md`, and draft Loom modules under `examples/desktop_notes/` (zero edits to `crates/loomc/` or `runtime/`).
- After `m5-c-runtime` merges, `m5-d-integrate` wires final e2e tests, updates `docs/SPEC.md` M5 section, updates `.cursor/skills/verify-loom-desktop/SKILL.md` (`Sync commit`), and runs the full M5-D verification gate. Feature test IDs stay stable across waves.

### Verification gates per wave

Every wave finishes with these commands from the repository root:

```powershell
python .cursor/skills/verify-loom/scripts/loom_verify.py run-suite --milestone all --run-id <wave>-m4-regression
python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py doctor --json
python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py run-suite --milestone m5 --run-id <wave>-m5
python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py self-check-negative --run-id <wave>-neg
python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py cleanup <wave>-m5
python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py check-evidence artifacts/verify-loom-desktop/<wave>-m5
```

A wave cannot mark a case `PASS` without evidence files, doctor consistency, drop balance where required, and zero lingering PIDs. A missing host capability (for example no WebView2 Runtime on a CI runner) reports `SKIPPED_ENV`, never `PASS`.

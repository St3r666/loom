# Loom M5 desktop diagnostic and trap registry

Compiler diagnostics carry one stable code from this table. Verification asserts exact codes through `loomc --format json` (`E0601` to `E0605`) and exact stderr trap lines with exit code `102` (runtime). The registry matches `docs/M5_DESKTOP_DESIGN.md` section 7 and extends `.cursor/skills/verify-loom/references/error-codes.md`.

## Compile-time diagnostics (`exit 1`)

| Code | Stage | Meaning | Milestone |
| :--- | :--- | :--- | :--- |
| `E0601` | Module loader | Import cycle, including self-import. The message lists the cycle chain from the repeated module back to itself. | M5.1 |
| `E0602` | Module resolve | Cross-module access to a non-`pub` function, type, enum, interface, variant, or method. | M5.1 |
| `E0603` | Module loader | Missing or unreadable module file, or invalid import path form (absolute path, drive prefix, backslash separator, explicit `.lm` suffix or invalid extension, `..` escape outside the project root). Duplicate local binding collisions use existing `E0103`. | M5.1 |
| `E0604` | CLI / FFI | Forbidden linker or FFI option: shell metacharacters or leading `-`/`/` in `--link-lib`; shell metacharacters in `--lib-dir` or `--include-dir`; `--subsystem windows` on a non-Windows host; invalid `extern "C"` signature (`sink` parameter, owned `String` return, unknown type). | M5.3 |
| `E0605` | Desktop compile | Desktop builtin (`desktop_start`, `DesktopApp`, `RpcRequest`, `RpcResponse`, `DesktopConfig`) used without `--runtime webview2` or `--runtime headless-rpc`, or desktop runtime requested for an unsupported target. | M5.4 |

JSON diagnostic shape stays identical to `docs/SPEC.md` section 4: `{"ok": false, "diagnostics": [{"code", "severity", "message", "file", "line", "column"}]}`.

## Runtime traps (`exit 102`)

| Exact stderr line | Trigger |
| :--- | :--- |
| `loom: float out of range` | `f64_to_int` with NaN, infinite, or out-of-range input |
| `loom: byte out of range` | `Bytes.push` or byte index assignment outside `0..255` |
| `loom: index out of bounds` | `Vec`, `Bytes`, or `args_get` out-of-range access |
| `loom: string index out of bounds` | `String.slice` start or end outside `0..len` |
| `loom: invalid utf-8 boundary` | `String.slice` start or end splitting a UTF-8 code point |
| `loom: empty separator` | `String.split` with an empty separator |
| `loom: negative sleep` | `time_sleep_ms` with a negative argument |

Existing M0 to M4 trap lines remain unchanged: `loom: integer overflow`, `loom: division by zero`, `loom: assertion failed`, `loom: index out of bounds`.

## Desktop startup errors (`Err(String)`, no panic)

`desktop_start` returns these as owned error strings. They never include the session token.

| Message | Cause |
| :--- | :--- |
| `LOOM_WEBVIEW_USER_DATA_DIR is required` | Native transport started without an isolated absolute user data directory |
| `WebView2Loader.dll not found next to executable` | Missing vendored x64 loader beside the built executable |
| `Microsoft Edge WebView2 Runtime not installed` | Runtime registry or version probe failed |
| `invalid window size` | `DesktopConfig.width` or `height` outside `1..8192` |
| `invalid asset root` / `invalid entry` | Asset directory missing or entry path escapes the canonical root |
| `devtools port out of range` | `devtools_port` outside `0` or `1024..65535` |
| `headless rpc bind failed` | Loopback listener could not bind `127.0.0.1:0` |

## Exit code classes

| Exit code | Meaning |
| :--- | :--- |
| `0` | Success |
| `1` | Loom compile diagnostics (`E0xxx`) or application-chosen failure |
| `2` | CLI usage, I/O, or toolchain invocation failure |
| `101` | Unhandled Rust compiler panic, always a bug |
| `102` | Defined Loom runtime safety trap |
| negative or `>= 0xC0000000` | Process crash or Windows NTSTATUS crash, always a verification failure |

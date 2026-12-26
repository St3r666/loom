# Loom desktop verification map (M5)

This directory is the maintained source for verifying Loom M5 desktop behavior: multi-file modules, scalar and data stdlib, linker and FFI extensions, the WebView2 shell and headless RPC transport, and the showcase app. Read this index before running a partial verification, then open the matching feature file as the literal recipe.

## Baseline preconditions

- Build `loomc` from the repository root with `cargo build --bin loomc` (set `RUSTUP_HOME` and `CARGO_HOME` if `rustc` has no default toolchain).
- `python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py doctor --json` exits `0` with `"ok": true`, `"stale_binary": false`, `"fingerprint_match": true`, `"skill_structure.ok": true`, and `"host_support_ok": true`.
- M5 execution requires `"m5_compiler_ready": true` (`loomc doctor --json` reporting `"milestone": "m5"`). While `loomc` reports `m4`, every M5 case records `UNMET_PRECONDITION` and `run-suite` exits `1`.
- Allocate a unique `--run-id` per run. Scratch lives at `<temp>/loom-desktop-verify-<run-id>` (override with `LOOM_DESKTOP_VERIFY_SCRATCH_ROOT`); evidence lives at `artifacts/verify-loom-desktop/<run-id>/`.
- Native WebView2 cases need Microsoft Edge WebView2 Runtime, `runtime/loom_webview2_c_abi.h`, the vendored x64 `WebView2Loader.dll` under `runtime/third_party/webview2/`, and the Windows SDK reached through `vcvars64.bat`. Headless RPC cases need only a C11 compiler and Winsock2 (Windows) or POSIX sockets + pthreads (Linux/WSL).

## Driving conventions

- Start every recipe from a clean scratch directory for the chosen `--run-id`.
- Treat every command, diagnostic code (`E0xxx`), trap line, and JSON field as literal.
- Use `--format json` when asserting compile diagnostics so checks bind to codes and spans.
- Keep `LOOM_RPC_TOKEN` in the child environment only. Never write it into commands, stdout, stderr, or evidence files.
- Give every native run its own `LOOM_WEBVIEW_USER_DATA_DIR` under the run scratch directory. `desktop_start` refuses to run without it.
- Kill only exact PIDs recorded for the run. Never kill `msedgewebview2.exe` or any other process by image name.
- Run `cleanup <run-id>` and `check-evidence artifacts/verify-loom-desktop/<run-id>` at the end of every run, including failed runs.

## Proof and skip reporting

- Every case record includes feature ID, entry point, transport `mode`, exact command, exit code, stdout, stderr, reason, evidence directory, and artifact paths.
- A `PASS` case must match `expected_exit_code` and include `expected_error_code` in `observed_error_codes` when one is declared.
- Runtime cases carry `drop_balance` cross-checked against `[loom-trace] summary` in `stderr.txt` with `allocs == drops` and `live == 0`, plus `process_cleanup` backed by `cases/<id>/pids_snapshot.json` with `lingering_pids_after_teardown == []`.
- Native WebView2 `PASS` cases additionally carry `ui_artifacts.dom_snapshot` (non-empty text) and `ui_artifacts.screenshot_png` (valid PNG with verified CRCs, zlib-decompressible IDAT scanlines, and `>= 32x32` dimensions).
- Report a missing host capability as `SKIPPED_ENV` with the missing probe from `doctor.json`. Never report `SKIPPED_ENV` as `PASS`.
- Report an unimplemented milestone case as `UNMET_PRECONDITION` naming the active milestone and missing construct. Never weaken a journey to pass. At `85f8b8d`, `loomc 1.0.0-m4` gates all M5 cases.

## Feature entry contract

Each feature file starts with an H1 title and one paragraph describing the user-visible behavior. It then uses exactly four H2 sections in this order.

1. `Sub-features` lists short IDs with one line for each behavior.
2. `How to get to it (user POV)` lists every user entry point.
3. `Driving it with loom_desktop_verify` starts with `Preconditions:` and uses labeled bullets pairing each user action with an exact command and observable result.
4. `Gotchas` lists traps that can waste or invalidate a verification run.

Keep compiler internals out of the map. Name only CLI commands, flags, error and trap codes, observable files, and artifacts.

## Features

- [Modules and imports](./modules-and-imports.md) (`M5.1`) covers `import`, `pub` visibility, `mod.sym` access, `E0601`–`E0603`, deterministic module mangling, and `check`/`emit-c`/`build`/`run`/`fmt`/`test` integration.
- [f64, Bytes, String, Json, fs, time](./f64-string-json-fs.md) (`M5.2`) covers float conversion traps, parse and format determinism, `Bytes` I/O and UTF-8 validation, `String` extensions, `JsonValue` depth limit and sorted stringify, `fs` and `time`, and drop balance.
- [FFI, linker flags, subsystem](./ffi-linker-and-subsystem.md) (`M5.3`) covers `--link-lib`, `--lib-dir`, `--include-dir`, `--subsystem`, forbidden metacharacter rejection `E0604`, and `f64`/`RawPtr` in `extern "C"`.
- [WebView2 shell and RPC](./webview2-shell-and-rpc.md) (`M5.4`) covers headless RPC parity, native DOM and PNG proof, isolated profiles and Job Object teardown, origin and path security, token checks, CDP default-off behavior, and `E0605`.
- [Desktop end-to-end app](./desktop-e2e-app.md) (`M5.4`) covers `examples/desktop_notes/`: create, update, delete, search, JSON persistence with sorted keys, background export worker, drop balance, and native screenshot proof.

---
name: verify-loom-desktop
description: "Drive and verify Loom M5 desktop programs end to end: multi-file module compilation, f64/Bytes/String/Json/fs/time stdlib, linker flags and extended extern C FFI, the Win32 WebView2 shell and headless loopback RPC transport, origin and path security boundaries, isolated profiles, Job Object teardown, drop balance, and screenshot-backed native UI evidence. Use before claiming any Loom M5 desktop, stdlib, FFI, or WebView2 shell change works."
---

# Verify Loom Desktop

This skill verifies Loom M5 desktop support: the `loomc` compiler extensions, the C11 stdlib, the WebView2 Win32 shell, and the headless RPC transport. It drives real `loomc` processes, real compiled executables, the real installed WebView2 Runtime, and real loopback HTTP requests. Read `features/README.md` before running a partial verification. Never treat `cargo test` or a compiler-only check as desktop proof.

## Coverage and honesty contract

- **Verified surface:** `loomc` CLI with modules (`import`, `pub`, `mod.sym`), `f64`, `Bytes`, `String` extensions, `JsonValue`, `fs_*`, `time_*`, `--link-lib`, `--lib-dir`, `--include-dir`, `--subsystem`, extended `extern "C"`, `--runtime webview2|headless-rpc`, desktop builtins (`desktop_start`, `DesktopApp`), the `runtime/loom_webview_*` C11 host, and `examples/desktop_notes/`.
- **Covered compiler and runtime paths:** `crates/loomc/src/modules.rs`, `lexer.rs`, `ast.rs`, `parser.rs`, `checker.rs`, `codegen.rs`, `stdlib.rs`, `stdlib_m5.c.inc`, `ryu_d2s.c.inc`, `json_rt.c.inc`, `fs_time_rt.c.inc`, `toolchain.rs`, `fmt.rs`, `test_runner.rs`, `main.rs`, `build.rs`, `runtime/loom_webview_win32.c`, `runtime/loom_webview2_c_abi.h`, `runtime/loom_webview_headless.c`, `runtime/loom_webview_common.c`, `runtime/loom_webview_common.h`, `runtime/third_party/webview2/VENDORED.md`, `examples/desktop_notes/`, `docs/M5_DESKTOP_DESIGN.md`, and `docs/SPEC.md`.
- **Required milestone:** `m5`. The verified M5 compiler baseline at `ff66678cc57b6eed4650ceb6c085adb733ccfcac` (`loomc 1.1.0-m5`) reports `"milestone": "m5"`. Every M5 case is precondition-gated until `loomc doctor --json` reports a milestone at or above `m5`.
- **Precondition-gated milestone:** M5 is implemented in `loomc 1.1.0-m5`, so `loom_desktop_verify.py doctor` exits `0` when the host, `loomc` binary freshness, and skill structure are healthy and reports `"m5_compiler_ready": true`. On this Windows host `run-suite --milestone m5` reports 32 `PASS`, 0 `FAIL`, 1 host-gated `SKIPPED_ENV` (`m5_subsystem_reject_nonwindows_e0604`), and 0 `UNMET_PRECONDITION`. If a future checkout regresses below `m5`, `run-suite` exits `1` with every case `UNMET_PRECONDITION` and zero `FAIL`.
- **Compiler baseline / Sync commit:** `ff66678` (`ff66678cc57b6eed4650ceb6c085adb733ccfcac`, Loom 1.1.0-m5; full 33-case `verify-loom-desktop` suite and 12/12 `self-check-negative` verified on 2026-12-26). The prior M4 baseline was `85f8b8d` (v1.0.0; design & skill audited on GitHub Issue #2).

Every verification case ends in one of four explicit statuses:

1. `PASS`: the real command ran, produced the expected exit code and oracle, and satisfied mode-specific evidence: valid PNG and DOM for native WebView2, `live=0` drop balance plus zero lingering PIDs where required, no crash exit code.
2. `FAIL`: observed output, exit code, diagnostic code, drop balance, security boundary, or process teardown broke the contract, or a process crashed with exit code `101`, a negative POSIX signal, or a Windows NTSTATUS value `>= 0xC0000000`, or stderr contains `panicked at`.
3. `SKIPPED_ENV`: the host lacks a real requirement, for example the WebView2 Runtime is absent for a native UI case on a Linux runner. Never record `SKIPPED_ENV` as `PASS`.
4. `UNMET_PRECONDITION`: `loomc` reports a milestone below `m5`, or a required fixture precondition is missing. Never weaken a journey to turn `UNMET_PRECONDITION` into `PASS`.

## Launch

`loomc` is a short-lived compiler. Desktop apps are built binaries. Launch builds from the repo root and allocates one `--run-id` per verification run.

1. Ensure Rust is on `PATH` (on this host set `RUSTUP_HOME=D:\rust\rustup` and `CARGO_HOME=D:\rust\cargo` when `rustc` reports no toolchain).
2. Build `loomc` from the repository root:

```powershell
cargo build --bin loomc
```

3. Confirm readiness before driving anything:

```powershell
python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py doctor --json
```

Readiness for the host and skill means `doctor` exits `0` with `"ok": true`, `"fingerprint_match": true`, `"stale_binary": false`, `"skill_structure.ok": true`, `"host_support_ok": true`, and `"m5_compiler_ready": true`. While `m5_compiler_ready` is `false`, only `doctor` and `self-check-negative` can pass; the M5 suite gates honestly.

For an M5 implementation build, `loomc` discovers MSVC through `vcvars64.bat` (host path `D:\BuildTools2022\VC\Auxiliary\Build\vcvars64.bat`) and WebView2 SDK files from `runtime/third_party/webview2/`. WSL GCC 11.4 builds and runs the headless RPC transport only.

## Doctor

Run this read-only probe first whenever a run fails or after rebuilding `loomc`:

```powershell
python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py doctor --json
```

`doctor` probes without modifying repository files:

- Git HEAD commit and dirtiness; canonical LF-normalized SHA-256 over `crates/loomc/Cargo.toml`, `crates/loomc/build.rs`, and all `crates/loomc/src/**/*.{rs,c,h,inc}` matched against `source_fingerprint` from `loomc doctor --json`; binary mtime versus all compiler sources and `runtime/` C/H files; `c11_strict`.
- Active milestone from `loomc doctor --json`; `m5_compiler_ready` is true only when the active milestone is `m5` or higher.
- WebView2 Runtime from the registry keys `HKLM\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}`, `HKLM\SOFTWARE\Microsoft\EdgeUpdate\Clients\{...}`, and `HKCU\...`, plus `msedgewebview2.exe` under `C:\Program Files (x86)\Microsoft\EdgeWebView\Application` and `C:\Program Files\Microsoft\EdgeWebView\Application`.
- WebView2 SDK and C11 COM ABI files: bounded scan under SDK and NuGet roots (`D:\BuildTools2022`, `D:\Windows Kits`, `C:\Program Files (x86)\Windows Kits`, `C:\Program Files\Microsoft Visual Studio`, `C:\Program Files (x86)\Microsoft Visual Studio`, `%USERPROFILE%\.nuget\packages\microsoft.web.webview2`) for reference `WebView2.h` and `WebView2Loader.dll` (never treating unrelated application installs as SDK files), plus checks whether the repo ships `runtime/loom_webview2_c_abi.h`, `runtime/third_party/webview2/WebView2Loader.dll`, and `runtime/third_party/webview2/VENDORED.md`.
- Win32 SDK through `vcvars64.bat`: runs a generated probe batch outside the repo, captures `INCLUDE` and `LIB`, and checks `Windows.h`, `ole2.h`, `User32.Lib`, `Ole32.Lib`, `shell32.lib`, `WS2_32.Lib`, and `AdvAPI32.Lib`.
- WSL GCC (`wsl gcc --version`), Microsoft Edge version, Python version, and Playwright module/CLI availability.
- Skill structure: `SKILL.md` frontmatter and feature links, all five feature files with the exact 4-H2 contract, `references/m5-error-codes.md` containing `E0601` through `E0605`, valid `references/desktop-evidence-schema.json`, and `docs/M5_DESKTOP_DESIGN.md`.

On 2026-12-26 this host reported WebView2 Runtime `159.0.4402.78`, no `WebView2.h` or SDK `WebView2Loader.dll` outside unrelated app installs, Windows SDK `10.0.22621.0`, MSVC cl `19.44.35229.0`, WSL GCC `11.4.0`, Edge `159.0.4402.78`, and Playwright importable.

## Drive

Drive Loom through `.cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py`. It runs real subprocesses, records commands, stdout, stderr, and exit codes, and writes a proof bundle under `artifacts/verify-loom-desktop/<run-id>/`.

Run one mapped feature:

```powershell
python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py run-feature modules-and-imports --run-id <run-id>
python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py run-feature f64-string-json-fs --run-id <run-id>
python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py run-feature ffi-linker-and-subsystem --run-id <run-id>
python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py run-feature webview2-shell-and-rpc --run-id <run-id>
python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py run-feature desktop-e2e-app --run-id <run-id>
```

Run the M5 suite:

```powershell
python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py run-suite --milestone m5 --run-id <run-id>
```

While `loomc` is at `m4`, `run-suite` exits `1` with every case `UNMET_PRECONDITION` and zero `FAIL`. That is the honest result, not a defect.

Run the twelve-probe negative-control meta-check, which proves the evidence validator and fail-closed cleanup guard catch forged bundles and unverified PIDs without needing an M5 compiler:

```powershell
python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py self-check-negative --run-id <run-id>-neg
```

Feature map (read `features/README.md` for preconditions and gotchas):

- [Modules and imports](./features/modules-and-imports.md)
- [f64, Bytes, String, Json, fs, time](./features/f64-string-json-fs.md)
- [FFI, linker flags, subsystem](./features/ffi-linker-and-subsystem.md)
- [WebView2 shell and RPC](./features/webview2-shell-and-rpc.md)
- [Desktop end-to-end app](./features/desktop-e2e-app.md)

## Evidence

Every run writes a self-contained proof bundle to `artifacts/verify-loom-desktop/<run-id>/`:

- `manifest.json`: run metadata, `schema_version: "verify-loom-desktop/v1"`, git commit, `loomc` version, `milestone`, status, summary counts, and per-case records conforming to `references/desktop-evidence-schema.json`.
- `doctor.json`: exact snapshot of `doctor --json` taken at run start.
- `cases/<case-id>/cmd.txt`, `stdout.txt`, `stderr.txt`, `exit_code.txt`: verbatim transcript for each case.
- `cases/<case-id>/dom_snapshot.txt` and `cases/<case-id>/screenshot.png`: required for a `PASS` case with `mode: "native-webview2"`.
- `<scratch>/loom-desktop-verify-<run-id>/pids.json`: exact tracked PIDs and creation times, outside the evidence bundle.

### Proof standards

1. **Real user path.** Drive the built `loomc` binary and compiled executables. Module, stdlib, FFI, and desktop behavior cannot be proven by internal Rust calls.
2. **Negative compile paths.** Each rejected module, visibility, linker, FFI, or desktop misuse case records exit code `1`, the exact `E06xx` code from `--format json`, and positive line and column spans where applicable. A build reject must produce no output binary.
3. **Runtime traps.** Expected traps record exit code `102` and the exact stderr line from `references/m5-error-codes.md`. Arithmetic and conversion checks happen before C operations so no C11 undefined behavior can occur.
4. **Determinism.** `loomc emit-c` run twice from two different scratch directories yields identical SHA-256 digests, and imported module symbols carry `loom_mod_<hash12>_` prefixes derived from the project-relative module path.
5. **Headless RPC proof.** Start the headless executable with `LOOM_RPC_TOKEN` (32 lowercase hex) passed in the child environment only (or `LOOM_WEBVIEW_USER_DATA_DIR` for fail-closed `<user_data_dir>/rpc_token` generation). Read `LOOM_RPC_READY port=<port>`, issue `POST /rpc` with `X-Loom-Token` and `{"token", "id", "method", "params"}`, verify unauthenticated `GET /__loom/bootstrap.js` returns `403`, assert the `{"id", "ok", "result"|"error"}` response, verify side effects on disk, and never write the token to any evidence file.
6. **Native WebView2 proof.** Start the native executable with an isolated `LOOM_WEBVIEW_USER_DATA_DIR`, opt-in `--devtools-port <loopback-port>` bound to `127.0.0.1`, connect through CDP, exercise a user interaction, and save `dom_snapshot.txt` (non-empty text from the live page) and `screenshot.png` (valid PNG with 8-byte signature, valid 13-byte IHDR chunk within `32..8192` per side, `<= 4096*2160` total pixels, verified chunk CRCs, chunked streaming zlib-decompressible IDAT scanlines capped at `64 MiB` so crafted bombs cannot OOM the verifier, and IEND chunk). Missing files, empty DOM, corrupt zlib data, oversized bombs, or dimension-mismatched bytes fail validation.
7. **Security boundary proof.** Record blocked external navigations (`https://example.com/`, `file:///C:/Windows/win.ini`), blocked popups, `403` for path traversal and symlink escape, `403` for unauthenticated `GET /__loom/bootstrap.js`, rejected wrong or missing tokens, rejected `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` override, and no listening CDP port when `devtools_port` is `0`.
8. **Drop balance and process hygiene.** Any `PASS` case with `mode` `headless-rpc` or `native-webview2` requires BOTH `drop_balance` (`allocs == drops`, `live == 0`, cross-checked verbatim against `[loom-trace] summary` in `stderr.txt`) AND `process_cleanup` (`len(spawned_pids) >= 1`, unique positive PIDs matching `cases/<id>/pids_snapshot.json`, and `lingering_pids_after_teardown == []`). Any other `PASS` case with `"requires_drop_balance": true` also requires `drop_balance` verified against `stderr.txt`.
9. **Crash-free `PASS`.** Exit code `101`, negative exit codes, NTSTATUS `>= 0xC0000000`, or `panicked at` in stderr fails a `PASS` (or `SKIPPED_ENV` / `UNMET_PRECONDITION`) case immediately; an honestly recorded `FAIL` case capturing a real crash remains valid failure evidence.
10. **Schema, catalog, transcript, prerequisite, and confinement validation.** After cleanup, validate the bundle strictly:

```powershell
python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py check-evidence artifacts/verify-loom-desktop/<run-id>
```

`check-evidence` enforces strict schema keys (`additionalProperties: false`, rejecting `target_feature` whenever `run_kind != "feature"`), `run_id` validity and exact match with `run_dir.name`, `run_kind` (`suite` / `feature` / `self-check`) completeness and catalog/probe binding (all 33 suite cases, all target-feature cases, or all 12 canonical `meta-catch-*` self-check IDs), exact `evidence_dir == "cases/<id>"` and distinct non-aliased artifact paths confined inside `cases/<id>/`, concrete integer `exit_code` and `expected_exit_code` on `PASS`, transcript cross-checks for `expected_error_code`/`observed_error_codes` and `drop_balance`, unique-PID `pids_snapshot.json` parity for runtime `process_cleanup`, internal and cross-manifest `doctor.json` consistency (`ok`, `host_support_ok`, `loomc_doctor.ok`, matching `milestone`/`version`/`git_rev`/`source_fingerprint`/`loomc_version`/`git.commit`, clean `git.dirty == false` and `m5_compiler_ready == true` for non-meta `PASS` manifests), bounded streaming PNG decode, and recursive token non-leakage across every manifest string and text artifact.

## Cleanup

Cleanup removes `<scratch>/loom-desktop-verify-<run-id>` (including its isolated WebView2 profile and temporary executables) only after PID verification succeeds.

```powershell
python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py cleanup <run-id>
python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py check-evidence artifacts/verify-loom-desktop/<run-id>
```

Rules:

- Before removing the scratch directory, cleanup reads `<scratch>/loom-desktop-verify-<run-id>/pids.json`. Every entry MUST be an object `{"pid": <positive int>, "create_time": <positive int>}`. Cleanup **fails closed**: any corrupt JSON, bare integer, or entry missing a valid integer `create_time` is **never** terminated, returns exit `1`, and preserves the scratch directory so `pids.json` is not lost.
- For each verified entry that is still alive, on Windows cleanup opens one handle (`PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | SYNCHRONIZE`, with explicit 64-bit ctypes `HANDLE` declarations), verifies `GetProcessTimes` matches `create_time`, and calls `TerminateProcess` + `WaitForSingleObject` on that exact handle (zero TOCTOU PID-reuse race). On Linux it uses `os.pidfd_open` + `/proc/<pid>/stat` field 22 (`starttime`) + `signal.pidfd_send_signal` when supported (falling back to verified `os.kill` on older kernels, treating only `ESRCH` as already exited and failing closed on `EPERM`). It never kills by process name, never calls `taskkill /IM`, and never touches `msedgewebview2.exe` processes it did not spawn.
- Cleanup fails with exit `1` when `artifacts/verify-loom-desktop/<run-id>/manifest.json` is missing, so a cleanup that eats evidence is caught.
- Cleanup never deletes anything under `artifacts/verify-loom-desktop/`. Confirm `check-evidence` still exits `0` after cleanup.
- Run cleanup after failed runs too so isolated WebView2 profiles do not accumulate.

## Helpers

`scripts/loom_desktop_verify.py` uses Python 3 standard library modules only and runs on Windows, Linux, and macOS.

| Subcommand | Purpose | Exit codes |
| :--- | :--- | :--- |
| `doctor [--json] [--loomc <path>]` | Read-only check of git, `loomc` fingerprint freshness (`.rs`/`.c`/`.h`/`.inc`), active milestone, WebView2 Runtime, C11 COM ABI + vendored loader status, Win32 SDK via `vcvars64.bat`, WSL GCC, Edge/Playwright, and skill structure. | `0` host and skill healthy, `1` unhealthy or stale binary |
| `run-feature <name> [--milestone m5\|all] [--run-id <id>] [--loomc <path>]` | Run one mapped feature (`run_kind: "feature"`). Records `UNMET_PRECONDITION` per case when `m5_compiler_ready` is false. | `0` all cases `PASS` or `SKIPPED_ENV`, `1` any `FAIL` or `UNMET_PRECONDITION` |
| `run-suite [--milestone m5\|all] [--run-id <id>] [--loomc <path>]` | Run doctor plus every mapped M5 feature (`run_kind: "suite"`, all 33 catalog cases). | `0` all executed cases `PASS` or `SKIPPED_ENV`, `1` any `FAIL` or `UNMET_PRECONDITION` |
| `self-check-negative [--run-id <id>] [--loomc <path>]` | Run twelve injected-defect probes against `validate_evidence_dir` and fail-closed `cleanup` to prove the verifier fails loudly. Works without an M5 compiler. | `0` all twelve probes caught, `1` any miss |
| `check-evidence <run-dir>` | Validate `manifest.json` and artifacts against the full desktop schema, catalog binding, transcript cross-checks, doctor consistency, PNG decode, confinement, and token hygiene rules. | `0` valid bundle, `1` invalid, missing, escaping, or contradictory proof |
| `cleanup <run-id>` | Verify `create_time` and terminate exact tracked PIDs if alive, remove scratch only on clean PID teardown, and assert the evidence manifest still exists. | `0` cleaned and evidence intact, `1` cleanup error, unverified PID entry, or missing evidence |

## Maintenance

When changing `docs/M5_DESKTOP_DESIGN.md`, `docs/SPEC.md`, `crates/loomc/`, `runtime/`, or `examples/desktop_notes/`, update the feature map and `scripts/loom_desktop_verify.py` case catalog, re-run `doctor`, `run-suite --milestone all`, `self-check-negative`, `cleanup`, and `check-evidence`, keep gated cases honest without weakening any oracle, and advance `Sync commit` to the verified compiler commit SHA.

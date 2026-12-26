# WebView2 shell and RPC

The `loom_webview` runtime hosts a Loom desktop program in the installed WebView2 Runtime on Windows or serves it over loopback HTTP in headless mode. Both transports carry the same JSON-RPC envelope, run on an MVS-owned request queue, isolate profiles per run, and tear down by exact tracked PID inside a Job Object. Origin, path, token, and DevTools rules fail closed.

## Sub-features

- `runtime-headless` builds `--runtime headless-rpc`, binds `127.0.0.1:0`, prints `LOOM_RPC_READY port=<port>`, and serves assets plus `POST /rpc`.
- `runtime-webview2` builds `--runtime webview2`, compiles strict-C11 COM vtables (`runtime/loom_webview2_c_abi.h`), loads the vendored x64 `WebView2Loader.dll` by absolute path beside the executable, serves `https://app.loom.test/` exclusively via `WebResourceRequested` (never `SetVirtualHostNameToFolderMapping`), awaits `AddScriptToExecuteOnDocumentCreated` before navigation, and opens the Win32 window on an STA UI thread.
- `dual-envelope-parity` sends `{"token", "id", "method", "params"}` and receives `{"id", "ok", "result"|"error"}` over both transports with identical results.
- `mvs-request-queue` exposes `desktop_start`, `next_request`, `reply`, and `close` over owned `RpcRequest` and `RpcResponse` values with no shared mutable Loom state.
- `isolated-profile` requires `LOOM_WEBVIEW_USER_DATA_DIR` for native runs and passes it as the WebView2 user data folder.
- `job-object-teardown` assigns the host to a kill-on-close Job Object, tracks WebView2 child PIDs with creation times, and leaves zero lingering PIDs after teardown.
- `origin-and-path-security` allows only `https://app.loom.test/`, cancels popups, blocks external schemes and hosts, and returns `403` for traversal and symlink escape.
- `token-and-cdp-security` requires a per-launch 128-bit token on every RPC frame, disables DevTools by default, and binds opt-in `--devtools-port` to `127.0.0.1`.
- `missing-runtime-diagnostic` rejects desktop builtins built without a desktop runtime with `E0605`.

## How to get to it (user POV)

- Build a desktop program with `loomc build --runtime webview2 --runtime headless-rpc main.lm -o app`.
- Run `app --headless-rpc --data-dir <dir>` and read `LOOM_RPC_READY port=<port>` from stdout.
- Run `app --data-dir <dir>` on Windows to open the native window, optionally with `--devtools-port <loopback-port>` for local automation.
- Set `LOOM_WEBVIEW_USER_DATA_DIR` to an isolated directory and `LOOM_RPC_TOKEN` in the environment for headless runs.
- Call `desktop_start(move cfg)` and loop on `app.next_request()` and `app.reply(move resp)` in Loom source.

## Driving it with loom_desktop_verify

Preconditions:

- `loomc doctor --json` reports `"milestone": "m5"`.
- Headless cases need a built `--runtime headless-rpc` or dual executable and a free loopback port chosen by the OS.
- Native cases need Windows, an installed WebView2 Runtime (`host_probes.webview2_runtime.installed: true`), `runtime/loom_webview2_c_abi.h`, the vendored x64 `WebView2Loader.dll` under `runtime/third_party/webview2/`, and the Win32 SDK via `vcvars64.bat`. Without those prerequisites the native cases record `SKIPPED_ENV`.
- The runner creates a fresh `<scratch>/loom-desktop-verify-<run-id>/webview2-profile-<case>-<pid>-<hex8>` directory per native case and passes `LOOM_DESKTOP_PID_LOG` to capture tracked PIDs (`{"pid", "create_time"}`).

- **Headless parity.** Case `m5_headless_rpc_parity` starts the app with `--headless-rpc` and `LOOM_RPC_TOKEN` in the child environment, reads the port line, verifies `GET /` succeeds, verifies unauthenticated `GET /__loom/bootstrap.js` returns `403` while authenticated `GET /__loom/bootstrap.js` with `X-Loom-Token` returns `200`, sends `app.version` and `notes.list` frames with `X-Loom-Token`, and compares responses to native expectations. Exit code is `0`, both `result` payloads match the documented shape, `drop_balance.live` is `0`, and `process_cleanup.lingering_pids_after_teardown` is `[]`.
- **Native DOM and PNG.** Case `m5_webview2_native_dom_png` starts the native executable with `--devtools-port <ephemeral>`, connects over CDP to `127.0.0.1:<port>`, interacts with the page through a real control, and saves `cases/m5_webview2_native_dom_png/dom_snapshot.txt` and `screenshot.png`. The DOM text is non-empty, the PNG decodes with valid IHDR (`>= 32x32`), CRCs, and IDAT scanlines, and `drop_balance.live` is `0`.
- **Profile isolation and teardown.** Case `m5_webview2_profile_and_job_teardown` starts and closes two native runs with distinct profile directories, verifies `ICoreWebView2Environment7::get_UserDataFolder` isolation, collects `pids.json` / `pids_snapshot.json`, closes the app, waits for exit, and checks every tracked PID. Both runs exit `0`, each profile directory exists under its own run scratch dir, `lingering_pids_after_teardown` is `[]`, and `drop_balance.live` is `0`.
- **Origin allowlist.** Case `m5_security_origin_allowlist` attempts navigation to `https://example.com/`, `file:///C:/Windows/win.ini`, and `data:text/html,x`, and opens a popup. Each attempt is cancelled or blocked, the shell stays on `https://app.loom.test/`, and the case exits `0`.
- **Path traversal.** Case `m5_security_path_traversal` sends `GET /../manifest.json`, `GET /%2e%2e/manifest.json`, `GET /..\\manifest.json`, and a symlink pointing outside the asset root. Each returns `403` or `404`, never file contents, and the case exits `0`.
- **Token and CDP boundary.** Case `m5_security_token_and_cdp` sends RPC frames with a missing token, a wrong token, and the right token, and requests `GET /__loom/bootstrap.js` without `X-Loom-Token` (expecting `403`). Missing and wrong tokens return `403` or are dropped without a Loom response; the right token returns a response. With `devtools_port == 0`, no loopback CDP listener accepts connections; explicit `--devtools-port 0` and `--devtools-port 80` exit `1` with `devtools port out of range`; launching with any `WEBVIEW2_*` override (for example `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` or `WEBVIEW2_CHANNEL_SEARCH_KIND`) fails startup with `forbidden WEBVIEW2_* environment override`.
- **Missing runtime diagnostic.** Case `m5_build_reject_missing_runtime_e0605` compiles a file calling `desktop_start` without any `--runtime` flag. Exit code is `1`, JSON diagnostics contain `E0605`, and no output binary is written.
- **Feature driver.** Run `python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py run-feature webview2-shell-and-rpc --run-id <run-id>`. On Windows with WebView2 Runtime all seven cases record `PASS`; at `m4` all seven record `UNMET_PRECONDITION` and the command exits `1`.

## Gotchas

- Never kill `msedgewebview2.exe` by image name. Edge, Teams, Office, and other apps share the name. Cleanup kills only exact PIDs listed in `pids.json` whose creation time still matches.
- Native runs without `LOOM_WEBVIEW_USER_DATA_DIR` must fail with `Err("LOOM_WEBVIEW_USER_DATA_DIR is required")`. A runner that lets the runtime fall back to `%LOCALAPPDATA%` breaks isolation and leaks profile state between runs.
- `LOOM_RPC_TOKEN` belongs in the child environment only. Capturing stdout or error logs that echo the token makes the evidence bundle fail review even if the functional assertions pass.
- A `native-webview2` `PASS` case without both `ui_artifacts` files fails `check-evidence`. A text file renamed to `.png` fails the PNG signature and IHDR check.
- `https://app.loom.test/` is a synthetic origin served solely by `WebResourceRequested`, not a real DNS host and never backed by `SetVirtualHostNameToFolderMapping`. Do not test it from a normal browser or curl against the internet; native checks go through CDP and headless checks use the loopback port printed by the runtime.
- Popups and external links are cancelled fail-closed. A test that expects a new browser window to open will never pass.
- DevTools is off by default. Native DOM capture requires the explicit loopback `--devtools-port` flag; a test that assumes the default port is open hangs until timeout.
- `DesktopApp` and `RpcResponse` are non-`Copy`. Calling `app.reply(move resp)` then reading `resp` afterward is a compile error (`E0201`), not a runtime bug.
- Headless builds on Windows still accept `--headless-rpc`; do not mark them `SKIPPED_ENV` just because WebView2 is installed. Native cases are the only ones gated on WebView2 Runtime presence.
- `E0605` is emitted only when desktop builtins are compiled without a desktop runtime. An unknown CLI flag is still exit `2`.

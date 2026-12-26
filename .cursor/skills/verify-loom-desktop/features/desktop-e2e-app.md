# Desktop end-to-end app

`examples/desktop_notes/` is the reference M5 desktop application. It uses modules, `JsonValue`, `fs`, `time`, structured concurrency with `scope` and `spawn`, the shared transport bridge, and both the headless and native WebView2 transports. The verification cases drive its documented RPC methods, check persistence bytes on disk, prove the export worker runs concurrently, and capture a native DOM and PNG screenshot.

## Sub-features

- `notes-crud-persist` creates, updates, and deletes notes through RPC and persists sorted-key `notes.json` under `--data-dir`.
- `notes-search` filters notes by ASCII case-insensitive substring through `notes.search` and returns results sorted by `id`.
- `notes-export-worker` starts a scoped background writer with `export.start`, keeps serving `app.version` while it runs, and observes `export.json` plus `export.status.done == true`.
- `notes-native-ui` renders the list, search, and editor in the real WebView2 window, captures DOM text and a PNG screenshot, and closes with zero lingering PIDs and `live=0`.
- `notes-drop-balance` asserts `LOOM_TRACE_DROPS=1` ends `allocs == drops` and `live == 0` across CRUD, search, export, and close.
- `notes-isolation` ensures every run writes only under its own `--data-dir` and `LOOM_WEBVIEW_USER_DATA_DIR`.

## How to get to it (user POV)

- Build from the repository root: `loomc build --runtime webview2 --runtime headless-rpc examples/desktop_notes -o desktop_notes`.
- Run headless: `desktop_notes --headless-rpc --data-dir <dir>`, then POST JSON frames to `http://127.0.0.1:<port>/rpc` with `X-Loom-Token`.
- Run natively on Windows: `desktop_notes --data-dir <dir>`, type a note in the editor, search, press Export, and close the window.
- Inspect `notes.json` and `export.json` under `<dir>` after each run.

## Driving it with loom_desktop_verify

Preconditions:

- `loomc doctor --json` reports `"milestone": "m5"` and `examples/desktop_notes/` contains the built root module and assets.
- Headless cases need a built executable with `--runtime headless-rpc`; native cases need Windows with an installed WebView2 Runtime and the vendored SDK.
- Each case gets a fresh `<scratch>/loom-desktop-verify-<run-id>/notes-data-<case>/` data directory and, for native cases, its own WebView2 profile directory.

- **CRUD and persistence.** Case `m5_notes_crud_persist` calls `notes.create` twice, `notes.update` once, `notes.delete` once, and `notes.list` before and after restarting the app on the same data directory. Exit code is `0`, responses match `{"id"}`, `{"updated": true}`, `{"deleted": true}`, and the reloaded list equals the pre-restart list. `notes.json` parses with sorted keys and `drop_balance.live` is `0`.
- **Search.** Case `m5_notes_search` creates notes titled `Alpha`, `beta`, and `ALPINE` and searches `"al"` and `"ph"`. Exit code is `0`, `"al"` returns ids in ascending order for `Alpha` and `ALPINE`, `"ph"` returns `Alpha`, and `drop_balance.live` is `0`.
- **Export worker.** Case `m5_notes_export_worker` creates notes, calls `export.start`, immediately sends `app.version` and `notes.list`, then polls `export.status` (driven by non-blocking `select` on `export_done` after the writer flushes `export.json`) until `done` is `true` within 5 seconds. Exit code is `0`, the version reply arrives before `done`, `export.json` exists with the note titles, and `drop_balance.live` is `0`.
- **Native UI proof.** Case `m5_notes_native_dom_png` launches the native build with `--data-dir` and `--devtools-port <ephemeral>`, creates a note over RPC or the page, types a search query into the search field, and captures `dom_snapshot.txt` and `screenshot.png`. The DOM contains the created note title, the PNG has valid signature and IHDR, the window closes cleanly, `process_cleanup.lingering_pids_after_teardown` is `[]`, and `drop_balance.live` is `0`.
- **Feature driver.** Run `python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py run-feature desktop-e2e-app --run-id <run-id>`. All four cases record `PASS` when M5 is built; at `m4` all four record `UNMET_PRECONDITION` and the command exits `1`.

## Gotchas

- `notes.json` and `export.json` are written with sorted keys. Asserting insertion order fails even though the RPC result is correct.
- `export.start` replies before the writer finishes. A test that immediately requires `export.status.done` to be `true` is racing the worker; poll with a deadline.
- The data directory must be fresh per case unless the case intentionally tests restart persistence. Reusing a directory leaks ids and titles into later expectations.
- Native UI proof requires a non-empty DOM snapshot from the live page and real PNG bytes. A blank page screenshot or a placeholder file fails `check-evidence` even when the process exits `0`.
- The native window has no console; do not capture stdout from it as proof. Use RPC results, files under `--data-dir`, DOM, and the screenshot.
- Close the app before reading `pids.json` results. A lingering PID means teardown failed; never mask it by killing by image name.
- `examples/desktop_notes/` is a showcase and stays runnable in both transports. Do not add test-only RPC methods to it; tests use the documented method table in `docs/M5_DESKTOP_DESIGN.md` section 8.

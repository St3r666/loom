# Loom Notes (`examples/desktop_notes/`)

Reference M5 desktop showcase app. One binary serves the same note-taking UI over
two transports: a native Windows WebView2 window and a loopback headless HTTP RPC
server. It exercises multi-file modules, `JsonValue`, `fs_*`/`time_*`, structured
concurrency (`scope`, `spawn`, `chan`, `select`), and strict CSP frontend assets.

## Layout

```text
examples/desktop_notes/
  main.lm          root module: CLI flags, DesktopConfig, RPC dispatch loop, export channel + scope worker
  notes.lm         pub module: Note store, notes.json load/save, CRUD helpers, JSON helpers
  search.lm        pub module: ASCII case-insensitive substring filter, sorted by id
  export.lm        pub module: ExportJob and deterministic export.json formatting
  assets/
    index.html     note list, search box, editor, export button (external scripts/styles only)
    style.css      desktop layout and theme (no external fonts or URLs)
    bridge.js      window.loom.rpc(method, params) over WebView2 postMessage or loopback HTTP
    app.js         UI logic; renders note data with textContent/DOM nodes only
  README.md
```

## Build

From the repository root:

```sh
loomc build --runtime webview2 --runtime headless-rpc examples/desktop_notes -o desktop_notes
```

Single-transport builds also work:

```sh
loomc build --runtime headless-rpc examples/desktop_notes -o desktop_notes_headless
loomc build --runtime webview2 examples/desktop_notes -o desktop_notes_native
```

## Run

Headless loopback RPC (Windows or Linux/WSL). Set a 32-character lowercase hex
token with `LOOM_RPC_TOKEN`, or let the runtime generate one and write it to
`<LOOM_WEBVIEW_USER_DATA_DIR>/rpc_token`:

```sh
desktop_notes --headless-rpc --data-dir scratch/notes-data
```

The process prints exactly one readiness line on stdout:

```text
LOOM_RPC_READY port=<port>
```

The headless session exits cleanly (`0`) after 10 seconds without an RPC request
(`rpc_timeout_ms = 10000`), because the showcase RPC table has no shutdown method.

Native WebView2 window (Windows; `LOOM_WEBVIEW_USER_DATA_DIR` must be an absolute
path to a private profile directory):

```sh
desktop_notes --data-dir scratch/notes-data
```

The native session serves until the window is closed, then runs `defer app.close()`
and exits `0`.

## CLI flags

| Flag | Meaning |
| :--- | :--- |
| `--headless-rpc` | Use the loopback HTTP RPC transport instead of the native WebView2 window. |
| `--data-dir <dir>` | Directory for `notes.json` and `export.json` (created with `fs_mkdir_all`). Default: `desktop_notes_data`. Relative to the process working directory. |
| `--devtools-port <port>` | Opt-in loopback DevTools port. When passed explicitly it must be `1024..65535`; `0`, `80`, or any invalid value prints `devtools port out of range` to stderr and exits `1`. Omitted means `devtools_port = 0` (DevTools disabled). |
| `--asset-root <dir>` | Optional override for the asset directory. Default resolution order: `./assets`, `<exe_dir>/assets`, `examples/desktop_notes/assets`, then `assets`. |

Startup failures from `desktop_start` (invalid asset root, missing WebView2 runtime,
`LOOM_WEBVIEW_*` environment overrides, headless bind failure, ...) are printed to
stderr and exit `1`.

Implementation note: Loom has no stderr builtin yet, so stderr diagnostics are
emitted through the C library `perror`, which appends the platform error suffix
(for example `devtools port out of range: No error` on Windows). The required
message text is always on stderr. Swap to a future `eprintln` builtin at M5-D
integration if one is added.

## RPC methods

Both transports carry the same JSON envelope:

- Request: `{"token": "<32 lowercase hex>", "id": <positive int>, "method": "<string>", "params": <json>}`
- Response: `{"id": <positive int>, "ok": true, "result": <json>}` or `{"id": ..., "ok": false, "error": "<string>"}`

Headless `POST /rpc` requires header `X-Loom-Token` matching the session token and
the body `token`. `GET /__loom/bootstrap.js` serves `window.__LOOM_TOKEN = "<hex>";`
only when `X-Loom-Token` matches (`403` otherwise). Native WebView2 injects the token
before navigation and answers bootstrap with a comment.

| Method | Params | Result | Errors |
| :--- | :--- | :--- | :--- |
| `notes.list` | `{}` | `{"notes": [{"id","title","body","updated_ms"}, ...]}` sorted by `id` | none |
| `notes.create` | `{"title": string, "body": string}` | `{"id": int}` (id is `max_existing_id + 1`, first id `1`) | missing/wrong field type |
| `notes.update` | `{"id": int, "title": string, "body": string}` | `{"updated": true}` | `"note not found"`; missing/wrong field type |
| `notes.delete` | `{"id": int}` | `{"deleted": true}` | `"note not found"`; missing/wrong field type |
| `notes.search` | `{"query": string}` | `{"results": [note...]}` sorted by `id` | non-string query -> error |
| `export.start` | `{}` | `{"started": true}` | none |
| `export.status` | `{}` | `{"done": bool, "path": string}` (`path` is `"export.json"` once done) | none |
| `app.version` | `{}` | `{"version": "m5-desktop-notes"}` | none |
| anything else | - | `ok: false` | `"unknown method: <name>"` |

`notes.search` matches `query` as an ASCII case-insensitive substring of the title
or body. Error strings never include internal filesystem paths.

## Data files

- `<data-dir>/notes.json`: written with `json_stringify` after every create,
  update, and delete. Shape: `{"notes":[{"body":...,"id":1,"title":...,"updated_ms":...}]}`
  sorted by `id`; object keys are sorted by `json_stringify`.
- `<data-dir>/export.json`: written by the background export worker after
  `export.start`. Shape: `{"count":N,"notes":[...],"version":"m5-desktop-notes"}`.

## Concurrency and ownership

- `serve` loads the store, creates `let export_jobs = chan[export.ExportJob](8)` and
  `let export_done = chan[String](4)` before entering `scope |s| { ... }`.
- One writer task `s.spawn(|| { ... })` captures the two `let` channels read-only,
  receives `ExportJob` values, formats JSON with `export.format_export_json`, writes
  `<data-dir>/export.json` with `file_write`, and sends `"export.json"` on
  `export_done` only after the write succeeds.
- `export.start` snapshots the notes into an owned `ExportJob`, sends `move job`, and
  replies `{"started": true}` immediately while the writer runs.
- `export.status` drains `export_done` non-blockingly with
  `select { p = export_done.recv() => { ... }, default => { ... } }`; `done` becomes
  `true` only after the writer reports completion.
- The request loop replies with `app.reply(move resp)`; `defer app.close()` runs on
  every exit path, and the scope joins the writer before the app closes.

## Frontend security

`assets/index.html` loads `/__loom/bootstrap.js`, `/bridge.js`, and `/app.js` as
external scripts and `/style.css` as an external stylesheet. There are no inline
script bodies, inline `style=` attributes, inline `on*=` handlers, `innerHTML` uses,
or external URLs, so the strict CSP
(`default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; frame-src 'none'; child-src 'none'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'`)
is satisfied without exceptions. Note titles and bodies are rendered with
`textContent` and DOM nodes only.

# CLI and doctor

CLI and doctor let a user confirm which `loomc` build and source fingerprint are installed, inspect C11 and sanitizer readiness without modifying files, and receive deterministic error codes on invalid invocations or missing files.

## Sub-features

- `cli-version` prints the compiler version, embedded git revision, and 16-hex source fingerprint and exits `0`.
- `cli-doctor-json` probes the C11 compiler, sanitizer matrix, and 64-hex `source_fingerprint` as valid JSON matching the checkout fingerprint, and exits `0` when `c11_strict` succeeds.
- `cli-help` prints command usage and exits `0`.
- `cli-unknown-command` rejects unknown subcommands with exit code `2` and non-empty stderr.
- `cli-missing-file` rejects a nonexistent `.lm` path with exit code `2` and does not crash or panic.

## How to get to it (user POV)

- Run `loomc --version` in a terminal.
- Run `loomc doctor --json` or `loomc doctor` in a terminal.
- Run `loomc --help` in a terminal.
- Run `loomc <unknown>` or `loomc check <missing.lm>` in a terminal.

## Driving it with loom_verify

Preconditions:

- `target/debug/loomc` (or `target/debug/loomc.exe` on Windows) is built from the current checkout (`cargo build --bin loomc`).
- A supported C11 compiler (`clang`, `gcc`, `cc`, `zig cc`, or MSVC `cl.exe`) is installed on the host.

- **Version and build identity check.** Run `loomc --version`. Exit code is `0` and stdout matches `loomc 1.0.0-m4 (rev <rev>, fp <16-hex>)`, where `<16-hex>` equals the prefix of the checkout source fingerprint.
- **Doctor JSON and freshness match.** Run `loomc doctor --json`. Exit code is `0`, stdout parses as JSON, `"ok"` is `true`, `"milestone"` is `"m4"`, `"c_compiler.c11_strict"` is `true`, `"source_fingerprint"` matches the 64-hex SHA-256 of the checkout's `crates/loomc` sources, and `"sanitizers"` contains boolean fields `address`, `undefined`, `thread`, and `rtc`.
- **Help output.** Run `loomc --help`. Exit code is `0` and stderr lists `doctor`, `check`, `emit-c`, `build`, `run`, `fmt`, and `test`.
- **Unknown subcommand.** Run `loomc nope-unknown-cmd`. Exit code is `2` and stderr contains `unknown command`.
- **Missing input file.** Run `loomc check <scratch>/does_not_exist_12345.lm`. Exit code is `2` and stderr contains `failed to read`.
- **Suite driver.** Run `python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature cli-and-doctor --run-id <run-id>`. Every sub-feature records `PASS` in `artifacts/verify-loom/<run-id>/manifest.json`.

## Gotchas

- `loom_verify.py doctor` verifies content identity (`source_fingerprint`), not file timestamps alone. A copied or older binary whose mtime was touched still fails `doctor` with `"stale_binary": true` and `"fingerprint_match": false`.
- `loomc doctor` runs live temporary C11 compile probes. A missing Visual Studio `vcvars64.bat` or broken `PATH` yields exit code `2` with `"ok": false`.
- Exit code `1` is reserved for Loom language diagnostics (`E0xxx`); CLI usage errors and I/O failures must exit `2`, never `1` or `101`.
- On Windows, if `cargo build` fails because `rustup` has no default toolchain, verify `RUSTUP_HOME` and `CARGO_HOME` point to the installed Rust directory.

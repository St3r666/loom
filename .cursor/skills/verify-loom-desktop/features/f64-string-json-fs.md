# f64, Bytes, String, Json, fs, and time

M5 stdlib adds IEEE-754 `f64` with a checked `f64_to_int` trap, an owned `Bytes` buffer with file I/O and UTF-8 validation, `String` search and slicing methods, a typed `JsonValue` ADT with a depth-limited parser and sorted-key serializer, and `fs` and `time` helpers. Every runtime trap exits `102` with an exact stderr line, and every owned value participates in the `LOOM_TRACE_DROPS=1` balance check.

## Sub-features

- `f64-core` adds `f64` literals, IEEE arithmetic and comparisons, `f64_from_int`, `f64_is_nan`, `f64_is_finite`, `parse_f64`, `parse_int`, and deterministic `f64_to_string`.
- `f64-to-int-trap` traps `loom: float out of range` with exit `102` for NaN, infinity, and out-of-range values before any C cast.
- `bytes-stdlib` adds owned `Bytes.new`, push, index read and write, clone, for-loop iteration, `file_read_bytes`, `file_write_bytes`, `bytes_from_string`, and strict UTF-8 `bytes_to_string`.
- `string-extensions` adds `trim`, `contains`, `starts_with`, `ends_with`, `replace`, `split`, and UTF-8-safe `slice`.
- `json-typed` adds `JsonValue` with `json_parse`, `json_stringify`, and typed accessors, depth limit `64`, sorted object keys, and deterministic output.
- `fs-time-stdlib` adds `fs_exists`, `fs_is_dir`, `fs_mkdir_all`, `fs_remove_file`, `fs_remove_dir_all`, sorted `fs_list_dir`, `time_unix_ms`, `time_monotonic_ms`, and `time_sleep_ms`.
- `drop-balance` verifies `LOOM_TRACE_DROPS=1` ends with `allocs == drops` and `live == 0` on success and error paths.

## How to get to it (user POV)

- Write `1.5`, `2.0e-3`, and call `f64_to_int`, `parse_f64`, `parse_int`, `f64_to_string` in Loom source.
- Call `Bytes.new()`, `bytes_from_string`, `b.push`, `b[i]`, `file_write_bytes`, `file_read_bytes`, `bytes_to_string`.
- Call `s.trim()`, `s.contains(...)`, `s.slice(1, 4)`, `s.split(",")`, `s.replace("a", "b")` on any `String`.
- Call `json_parse(text)`, match `Result`, then use `json_get`, `json_at`, `json_as_*`, and `json_stringify`.
- Call `fs_mkdir_all`, `fs_list_dir`, `fs_remove_file`, `fs_remove_dir_all`, `time_monotonic_ms`, and `time_sleep_ms`.
- Run the program with `LOOM_TRACE_DROPS=1` in the environment to see the alloc, drop, and summary lines on stderr.

## Driving it with loom_desktop_verify

Preconditions:

- `loomc doctor --json` reports `"milestone": "m5"` and a C11 compiler with `c11_strict: true`.
- A writable scratch directory exists for data files and drop-trace captures.
- The runner sets `LOOM_TRACE_DROPS=1` on every case with `requires_drop_balance: true`.

- **Float formatting and parsing.** Case `m5_f64_parse_format` prints parsed and formatted values including `-0.0`, `1.0`, `inf`, `nan`, and a huge exponent, then asserts equality with native literals. Exit code is `0`, stdout matches the exact expected lines, and the drop summary reports `live=0`.
- **NaN, infinity, and range traps.** Cases `m5_f64_trap_nan_to_int` and `m5_f64_trap_inf_and_range` run `f64_to_int` on NaN, infinity, `9223372036854775808.0` (`+2^63`), and `-9223372036854777856.0` (`-(2^63 + 2048)`). Each exits `102` with `loom: float out of range` on stderr.
- **Bytes roundtrip.** Case `m5_bytes_roundtrip` pushes bytes, mutates an index, writes with `file_write_bytes`, reads back with `file_read_bytes`, converts valid UTF-8 with `bytes_to_string`, and asserts invalid UTF-8 returns `Err("invalid utf-8")` without consuming the caller's buffer. Exit code is `0`, the file bytes match, and `live=0`.
- **Bytes bounds traps.** Case `m5_bytes_trap_bounds` indexes past `len` and writes byte `256`. Each run exits `102` with `loom: index out of bounds` or `loom: byte out of range`.
- **String extensions.** Case `m5_string_extensions` checks `trim`, `contains`, `starts_with`, `ends_with`, `replace`, `split` with trailing separators, and ASCII `slice`. Exit code is `0` with exact stdout and `live=0`.
- **String slice traps.** Case `m5_string_trap_slice` calls `slice` out of range and across a multi-byte UTF-8 boundary. Runs exit `102` with `loom: string index out of bounds` and `loom: invalid utf-8 boundary`.
- **JSON sorted roundtrip.** Case `m5_json_roundtrip_sorted` parses an object with keys `z`, `a`, `m`, duplicate `a`, nested arrays, escaped strings, and integers and floats. Exit code is `0`, stdout matches sorted-key compact JSON with the last duplicate winning, and `live=0`.
- **JSON depth limit.** Case `m5_json_depth_limit` parses depth 64 successfully and depth 65 as `Err("json depth limit exceeded")`. Both runs exit `0` and report `live=0`.
- **JSON drop balance.** Case `m5_json_drop_balance` runs parse success, parse failure, stringify, and cloned accessors under `LOOM_TRACE_DROPS=1`. Every run reports `allocs == drops` and `live == 0`.
- **fs and time.** Case `m5_fs_time` creates nested directories, writes and lists files in sorted order, removes a file and a directory tree, checks `fs_exists` and `fs_is_dir`, confirms monotonic time never decreases across `time_sleep_ms(5)`, and checks negative sleep traps `loom: negative sleep`. Exit code is `0` and `live=0`.
- **Feature driver.** Run `python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py run-feature f64-string-json-fs --run-id <run-id>`. All eleven cases record `PASS`; at `m4` all record `UNMET_PRECONDITION` and the command exits `1`.

## Gotchas

- `f64_to_string` must not use libc `snprintf`. MSVC and glibc differ on exponent zero padding and shortest digits, so a locale or CRT-dependent format breaks the byte-exact stdout oracle.
- IEEE-754 binary64 spacing (ULP) at `2^63` is `2048.0`, so `-9223372036854775809.0` rounds to `-9223372036854775808.0` (`-2^63`, valid `INT64_MIN`) and does NOT trap. Negative lower-bound trap fixtures must use a value strictly below `-2^63` in binary64, such as `-9223372036854777856.0` (`-(2^63 + 2048)`).
- `parse_f64` treats overflow as `Err("float out of range")`, not `Ok(inf)`. The trap cases for `f64_to_int` use literal `1.0 / 0.0` or `0.0 / 0.0`, not parse results.
- `String.len()` is UTF-8 byte length. Slicing on code point indices instead of byte offsets fails the boundary trap case.
- `JsonValue` objects preserve first-seen key order in memory (duplicate keys overwrite in place and drop the previous value immediately) while `json_stringify` sorts keys by UTF-8 bytes. Asserting parse-order output on `json_stringify` fails.
- Duplicate JSON keys keep the last value and drop the previous one. A parser that keeps the first value fails both the value and drop-balance checks.
- `Bytes` and `JsonValue` drop traces include every intermediate clone and error-path partial allocation. Comparing exact alloc counts is brittle; assert `allocs == drops` and `live == 0` unless a case records its own fixture count.
- `fs_remove_dir_all` refuses roots, empty paths, and reparse-point targets. Pointing the trap at a temp directory junction must expect `Err`, not recursive deletion.
- `LOOM_TRACE_DROPS=1` writes to stderr only. Comparing combined stdout and stderr against a stdout oracle fails; read stdout and the summary line separately.

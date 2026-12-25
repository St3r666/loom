# Tooling and stdlib (M4)

M4 adds the tools and standard library that Loom programs use outside the core language: a mutable `Map[K, V]`, a generational `Pool[T]` with `Id[T]` handles, `extern "C"` calls linked with `--link-c`, `args_len`, `args_get`, `file_write`, `file_read`, `assert`, and `int_to_string`, `test "..."` blocks run by `loomc test`, and `loomc fmt` with `--check`. Owned keys, values, strings, and pool nodes drop deterministically, and a stale pool handle returns `None` after removal and slot reuse.

## Sub-features

- `m4-map-lifecycle` covers `Map[String, String].new()`, `set`, `get`, `contains`, `remove`, `len`, and `is_empty` with owned `String` keys and values, including `Some` and `None` results for `get` and `remove` and an empty map after removing every key.
- `m4-pool-generational-safety` covers `Pool[Node].new()`, `insert`, `get`, `set`, `remove`, `contains`, `len`, and `is_empty` with `Id[Node]` handles, proving that a removed handle returns `None` from `get` and `false` from `contains` even after the pool reuses the freed slot for a new node, and that a dangling edge stops at `None`.
- `m4-extern-c-ffi` covers `extern "C" { fn ... }` declarations linked with `--link-c <helper.c>`, calling a strict C11 `int64_t` function from Loom with matching 64-bit signed `int` arguments and return value, and failing at link time when `--link-c` is omitted.
- `m4-file-io-and-args` covers `file_write` returning `Result[(), String]`, `file_read` returning `Result[String, String]`, error propagation with `?`, `args_len` and `args_get` reading arguments after `--`, missing-argument usage errors with exit code `2`, and `int_to_string`.
- `m4-fmt-idempotent` covers `loomc fmt <file.lm>` rewriting a file in place, `loomc fmt --check <file.lm>` exiting `0` on formatted input and non-zero on unformatted input, and a second format pass producing byte-identical output.
- `m4-test-runner` covers `loomc test <file.lm>` running every `test "..."` block in a file without a `main` function, exiting `0` when all `assert` calls hold, and exiting non-zero when an `assert` fails.
- `m4-showcase-examples` covers `examples/concurrent_pipeline.lm`, `examples/kv_cli.lm`, `examples/graph_pool.lm`, `examples/ffi_demo.lm` with `examples/ffi_helper.c`, and `examples/math_tests.lm` as checked-in programs that check, build, run, test, and format cleanly.

## How to get to it (user POV)

- Run `loomc run examples/kv_cli.lm` or `loomc run examples/kv_cli.lm -- <store-prefix> <command> ...` to drive `Map`, file I/O, and argument parsing.
- Run `loomc run examples/graph_pool.lm` to drive `Pool[Node]` generational handles.
- Run `loomc run --link-c examples/ffi_helper.c examples/ffi_demo.lm` or `loomc build --link-c examples/ffi_helper.c examples/ffi_demo.lm -o <out>` to link an `extern "C"` helper.
- Run `loomc test examples/math_tests.lm` to run `test "..."` blocks.
- Run `loomc fmt <file.lm>` and `loomc fmt --check <file.lm>` to format a file or check its formatting.
- Run `python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature tooling-and-stdlib --run-id <run-id>` to execute the mapped cases.

## Driving it with loom_verify

Preconditions:

- `python .cursor/skills/verify-loom/scripts/loom_verify.py doctor --json` exits `0` with `"ok": true`, `"stale_binary": false`, and `"c11_strict": true`.
- The compiler reports milestone `m4`: `loomc doctor --json` returns `"milestone": "m4"`, and `loomc fmt` and `loomc test` are accepted subcommands. On an `M3` build every M4 case records `UNMET_PRECONDITION`.
- A host C11 compiler is available for `--link-c` builds.
- Every scratch path uses `<scratch>` inside the run scratch directory and does not collide with repository files.

- **Map lifecycle.** Run `loomc run examples/kv_cli.lm`. Exit code is `0` and stdout is `stored 2 entries`, `cached: one`, `file roundtrip ok`, `removed: one`, `disk delete ok`, `alpha is gone`, `second remove: None`, `beta = two`, `persisted beta = two`, `[kv] demo finished`, and `[kv] done` on separate lines. The program asserts `Map.is_empty` true at start, false with two entries, and true after removing both keys; `len` is `0`, then `2`, then `1`, then `0`; `contains` is true and false; `get` returns `Some` and `None`; `remove` returns `Some` and then `None`. Run `loomc run examples/kv_cli.lm -- <scratch>/kv_map seed`. Exit code is `0`, stdout is `host = localhost` and `seeded 3 entries`, and `<scratch>/kv_map.host.val`, `<scratch>/kv_map.port.val`, and `<scratch>/kv_map.mode.val` exist on disk.
- **Pool generational safety.** Run `loomc run examples/graph_pool.lm`. Exit code is `0` and stdout is `walk cycle`, `10`, `20`, `30`, `10`, `20`, `cycle total`, `90`, `removed node 2 weight 20`, `stale handle b: None`, `stale handle b after slot reuse: None`, `new node 4 weight 40`, `dangling edge stopped safely`, `1`, and `graph: done` on separate lines. With `LOOM_TRACE_DROPS=1` in the environment, stdout is unchanged and stderr ends with a summary line containing `live=0`.
- **Extern C FFI.** Run `loomc run --link-c examples/ffi_helper.c examples/ffi_demo.lm`. Exit code is `0` and stdout is `47` and `9` on separate lines. Run `loomc build --link-c examples/ffi_helper.c examples/ffi_demo.lm -o <scratch>/ffi_demo(.exe)`. Exit code is `0`, the output binary exists, and running it prints `47` and `9`. Run `loomc build examples/ffi_demo.lm -o <scratch>/ffi_unlinked(.exe)` without `--link-c`. Exit code is `2`, stderr reports a linker error, and `<scratch>/ffi_unlinked(.exe)` does not exist.
- **File I/O and arguments.** Run `loomc run examples/kv_cli.lm -- <scratch>/kv_test set greeting hello`. Exit code is `0`, stdout is `ok`, and `<scratch>/kv_test.greeting.val` exists with content `hello`. Then run the same file with `get greeting` (exit `0`, stdout `hello`), `has greeting` (exit `0`, stdout `true`), `del greeting` (exit `0`, stdout `deleted`), `get greeting` (exit `0`, stdout `(missing)`), and `has greeting` (exit `0`, stdout `false`). Run `loomc run examples/kv_cli.lm -- <scratch>/kv_test set onlykey`. Exit code is `2` and stdout starts with `error:` followed by the usage lines.
- **Formatter idempotence.** Copy `examples/kv_cli.lm` to `<scratch>/fmt_case.lm` and run `loomc fmt <scratch>/fmt_case.lm` (exit code `0`), then `loomc fmt --check <scratch>/fmt_case.lm` (exit code `0`). Record the SHA-256 of `<scratch>/fmt_case.lm`, run `loomc fmt <scratch>/fmt_case.lm` again (exit code `0`), and confirm the SHA-256 is unchanged. Write `fn main(){print_int(1)}` to `<scratch>/fmt_dirty.lm` and run `loomc fmt --check <scratch>/fmt_dirty.lm`; exit code is non-zero. Run `loomc fmt <scratch>/fmt_dirty.lm` (exit code `0`), `loomc fmt --check <scratch>/fmt_dirty.lm` (exit code `0`), and `loomc run <scratch>/fmt_dirty.lm` (exit code `0`, stdout `1`). Run `loomc fmt --check` on each `.lm` file under `examples/` and confirm exit code `0`.
- **Test runner.** Run `loomc test examples/math_tests.lm`. Exit code is `0` and the output reports all six tests as passing: `addition`, `fibonacci sequence`, `gcd of positive integers`, `string equality and length`, `vec push, index and length`, and `struct method`. Write `test "must fail" { assert(1 == 2) }` to `<scratch>/fail_tests.lm` and run `loomc test <scratch>/fail_tests.lm`; exit code is non-zero and `must fail` appears in the output.
- **Examples check, run, and test cleanly.** Run `loomc check examples/concurrent_pipeline.lm`, `loomc check examples/kv_cli.lm`, `loomc check examples/graph_pool.lm`, `loomc check examples/ffi_demo.lm`, and `loomc test examples/math_tests.lm`. Each exits `0`. Run `loomc run examples/concurrent_pipeline.lm`; exit code is `0` and stdout is `pipeline: alpha`, `pipeline: beta`, `pipeline: gamma`, `272`, and `pipeline: done`. With `LOOM_TRACE_DROPS=1`, stderr ends with `[loom-trace] summary allocs=21 drops=21 live=0`.
- **Suite driver.** Run `python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature tooling-and-stdlib --run-id <run-id>`. Every `m4-*` sub-feature records `PASS`.

## Gotchas

- On a compiler build reporting a milestone below `m4`, these features are absent and `loomc fmt` or `loomc test` is rejected as an unknown subcommand. The driver records `UNMET_PRECONDITION` for all `m4-*` cases on such a build; never mark them `PASS` without running them.
- `Pool.get` and `Map.get` require a copy or cloneable element/value type. Structs whose fields (including `Option[Id[Node]]`) are all copyable or cloneable qualify; `Vec`, `Option` of non-cloneable types, maps, and pools do not.
- `--link-c` is required on both `loomc run` and `loomc build`. `loomc check examples/ffi_demo.lm` exits `0` without the flag because `check` does not link.
- Target a fresh `-o` path inside `<scratch>` for the missing-`--link-c` check. A binary left by an earlier successful build would falsify the no-binary assertion.
- Arguments for the compiled program go after `--`. Args before `--` belong to `loomc`.
- `kv_cli.lm` stores each key in `<prefix>.<key>.val` and uses an empty file as a tombstone. `del` writes an empty file instead of unlinking, and an empty value cannot be stored. The zero-argument demo writes `target/kv_demo_store.alpha.val` and `target/kv_demo_store.beta.val`; `target/` is gitignored. `args_len()`/`args_get(i)` include the program name at index 0, so `kv_cli.lm` skips index 0 when reading arguments after `--`.
- `loomc fmt <file.lm>` rewrites the file in place. Run format checks on copies in `<scratch>`, never on `.cursor/skills/verify-loom/fixtures/`.
- `examples/math_tests.lm` has no `main` function. Run it with `loomc test`, not `loomc run`.
- `examples/concurrent_pipeline.lm` output is deterministic because the aggregator sums order-independent values and collects labels from one FIFO producer. Do not add worker prints inside producer or filter tasks; interleaving would make stdout nondeterministic.

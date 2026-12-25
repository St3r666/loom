# Loom examples

Each file compiles as a standalone Loom program. Run every command from the repository root after `cargo build --bin loomc`, with `loomc` on your `PATH` (or replace `loomc` with `target/debug/loomc`).

## concurrent_pipeline.lm

Two producers send owned `BoxInt` values through a bounded channel. Two filter workers transform each value with an `interface` method, once through a static `[T: Transform]` bound and once through a dynamic fat pointer. A sixth worker selects over the transformed values and a `chan[String]` of labels, sums the values, and prints the labels in FIFO order. Structured `scope` joins every task and drops all allocations.

```sh
loomc run examples/concurrent_pipeline.lm
```

Expected stdout:

```text
pipeline: alpha
pipeline: beta
pipeline: gamma
272
pipeline: done
```

Run with `LOOM_TRACE_DROPS=1` in the environment to check the balance line `allocs=21 drops=21 live=0` on stderr.

```sh
loomc build examples/concurrent_pipeline.lm -o concurrent_pipeline
./concurrent_pipeline
```

## kv_cli.lm

A persistent key-value store built on `Map[String, String]`, `file_write`, `file_read`, `Result` with `?`, `enum`/`match`, `struct`/`impl`, `args_len`/`args_get`, `defer`, `println`, and `assert`. Each key is stored in `<prefix>.<key>.val`. An empty file is a tombstone.

Zero arguments runs a self-contained demo that writes, reloads, deletes, and checks keys under `target/kv_demo_store` (`target/` is gitignored):

```sh
loomc run examples/kv_cli.lm
```

Expected stdout:

```text
stored 2 entries
cached: one
file roundtrip ok
removed: one
disk delete ok
alpha is gone
second remove: None
beta = two
persisted beta = two
[kv] demo finished
[kv] done
```

One argument runs the same demo with your own path prefix:

```sh
loomc run examples/kv_cli.lm -- target/my_store
```

The CLI form takes a store prefix, a command, and its operands after `--`:

```sh
loomc run examples/kv_cli.lm -- target/my_store set greeting hello
loomc run examples/kv_cli.lm -- target/my_store get greeting
loomc run examples/kv_cli.lm -- target/my_store has greeting
loomc run examples/kv_cli.lm -- target/my_store del greeting
loomc run examples/kv_cli.lm -- target/my_store get greeting
loomc run examples/kv_cli.lm -- target/my_store seed
```

The `get` call after `del` prints `(missing)`. `seed` stores three default keys (`host`, `port`, `mode`) and prints `host = localhost` and `seeded 3 entries`.

Build a binary with `loomc build examples/kv_cli.lm -o kv_cli`.

## graph_pool.lm

A cyclic directed graph whose nodes live in a `Pool[Node]`. Edges hold generational `Id[Node]` handles. The program walks the cycle `1 -> 2 -> 3 -> 1`, removes node 2, and shows that the old handle `b` returns `None` from `get` and `false` from `contains`. Inserting node 4 reuses the freed slot, yet `b` stays stale while the new handle `d` resolves. A walk from node 1 stops at the dangling edge without touching the slot now owned by node 4.

```sh
loomc run examples/graph_pool.lm
```

Expected stdout:

```text
walk cycle
10
20
30
10
20
cycle total
90
removed node 2 weight 20
stale handle b: None
stale handle b after slot reuse: None
new node 4 weight 40
dangling edge stopped safely
1
graph: done
```

Build a binary with `loomc build examples/graph_pool.lm -o graph_pool`.

## ffi_demo.lm and ffi_helper.c

`examples/ffi_helper.c` is a strict C11 file that exports `int64_t loom_c_weighted_sum(int64_t a, int64_t b)`. `examples/ffi_demo.lm` declares it inside `extern "C"` and links it with `--link-c`.

```sh
loomc run --link-c examples/ffi_helper.c examples/ffi_demo.lm
loomc build --link-c examples/ffi_helper.c examples/ffi_demo.lm -o ffi_demo
./ffi_demo
```

Expected stdout:

```text
47
9
```

The helper compiles on its own with `cl /std:c11 /W4 /WX /c examples/ffi_helper.c` or `gcc -std=c11 -Wall -Wextra -Werror -pedantic-errors -c examples/ffi_helper.c`.

## math_tests.lm

A test file with six `test "..."` blocks. A test file needs no `main` function. `loomc test` runs every block and fails with a non-zero exit code when any `assert(cond)` is false.

```sh
loomc test examples/math_tests.lm
```

Expected result: exit code `0` with all six test names reported as passing (`addition`, `fibonacci sequence`, `gcd of positive integers`, `string equality and length`, `vec push, index and length`, `struct method`).

## Format

Format every example in place and confirm the result is stable:

```sh
loomc fmt examples/concurrent_pipeline.lm
loomc fmt examples/kv_cli.lm
loomc fmt examples/graph_pool.lm
loomc fmt examples/ffi_demo.lm
loomc fmt examples/math_tests.lm
loomc fmt --check examples/concurrent_pipeline.lm
loomc fmt --check examples/kv_cli.lm
loomc fmt --check examples/graph_pool.lm
loomc fmt --check examples/ffi_demo.lm
loomc fmt --check examples/math_tests.lm
```

Each `--check` command exits `0` when the file is already formatted and non-zero when formatting is needed.

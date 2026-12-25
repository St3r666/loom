# Concurrency and races

Concurrency and races verify Go-style structured concurrency (`scope`, `spawn`, `chan[T]`, `select`) combined with MVS ownership transfer, so channel sends move owned values without data races, mutable captures across task boundaries fail at compile time, and the generated C11 runtime is race-free under TSan and clean under ASan/UBSan.

## Sub-features

- `conc-m3-chan-ownership` (`M3` active) sends owned `BoxInt` over `chan[BoxInt]` between spawned tasks, uses an explicit `Sender[int]`, drains closed channels, requires output `42`, `0`, `8`, `1` with 3 drops and `live=0`, and `conc-m3-reject-after-send` rejects using the sent value with `E0201`.
- `conc-m3-scope-read-borrow` (`M3` active) captures an owned `String` read-only inside `scope`, joins the task before the owner drops, prints `joined`, `1` with 1 drop and `live=0`.
- `conc-m3-select-and-close` (`M3` active) verifies `default` select, blocking arms, receive from closed channels, and fairness when a closed arm competes with a live arm; output is `0`, `42`, `1`, `100` without deadlock.
- `conc-m3-reject-race-capture` / `conc-m3-reject-var` reject capturing `inout` or `var` bindings inside `spawn` with `E0401`.
- `conc-m3-tsan-stress` (`M3` active) runs a two-producer, two-consumer 2000-`BoxInt` channel stress program, requires output `3000`, 2000 drops and `live=0`, then compiles and runs the emitted C11 under GCC TSan and ASan+UBSan on WSL (or `--sanitize` on Linux) with zero reports.

## How to get to it (user POV)

- Run `loomc check --format json <concurrency-fixture.lm>` for compile-time race rejection (`E0401`).
- Run `loomc run <concurrency-fixture.lm>` or `loomc build <fixture.lm> -o <bin>` for channel, scope, and select behavior.
- Run `loomc run --sanitize thread <concurrency-fixture.lm>` on hosts with a TSan-capable C compiler.

## Driving it with loom_verify

Preconditions:

- Compiler milestone `M3` (`scope`, `spawn`, `chan[T]`, `select`) is implemented in `loomc`.
- On Windows, WSL GCC must be available for the TSan/ASan stress run (`wsl.exe -e gcc --version`). If WSL or TSan linking is unavailable, the stress case records `SKIPPED_ENV` with a reason; never report it as `PASS`. On Linux/macOS, `doctor --json` must report `"sanitizers.thread": true`.

- **Channel ownership and drops.** Run `loomc build .cursor/skills/verify-loom/fixtures/m3_chan.lm -o <bin>`, then run `<bin>` with `LOOM_TRACE_DROPS=1`. Expect stdout `42`, `0`, `8`, `1`, 3 allocs/drops, and `live=0`.
- **Read-only scope capture.** Run `loomc build .cursor/skills/verify-loom/fixtures/m3_read.lm -o <bin>`, then run `<bin>` with `LOOM_TRACE_DROPS=1`. Expect `joined`, `1`, 1 alloc/drop, and `live=0`.
- **Select and close.** Run `loomc run .cursor/skills/verify-loom/fixtures/m3_select.lm`. Expect `0`, `42`, `1`, `100` within the timeout; the last value proves a closed arm does not starve a live channel.
- **Stress and sanitizers.** Run `loomc build .cursor/skills/verify-loom/fixtures/m3_stress.lm -o <bin>`, then run `<bin>` with `LOOM_TRACE_DROPS=1`. Expect `3000`, 2000 allocs/drops, and `live=0`. Emit C with `loomc emit-c`, compile with `gcc -std=c11 -Wall -Wextra -Werror -pedantic-errors -pthread` under `-fsanitize=thread` (run under `setarch $(uname -m) -R` when the WSL kernel's mmap ASLR entropy triggers TSan's `unexpected memory mapping`) and `-fsanitize=address,undefined`; both must exit `0` with no sanitizer output.
- **Race rejections.** Check `m3_fail_race.lm` and `m3_fail_var.lm` (expect `E0401`) and `m3_fail_move.lm` (expect `E0201`); each `loomc build` must exit `1` and create no binary.
- **Suite driver.** Run `python .cursor/skills/verify-loom/scripts/loom_verify.py run-feature concurrency-and-races --run-id <run-id>`. Every case must record `PASS` (or `SKIPPED_ENV` only when WSL/TSan is genuinely unavailable) with a 15-second per-process timeout.

## Gotchas

- MSVC `cl.exe` does not ship ThreadSanitizer (`sanitizers.thread` is `false` on Windows MSVC). Concurrency PRs must verify TSan on a Linux or WSL Clang/GCC runner before declaring race freedom.
- WSL2 kernels with high mmap entropy make GCC TSan exit `66` with `FATAL: ThreadSanitizer: unexpected memory mapping`; run TSan binaries with ASLR disabled (`setarch $(uname -m) -R`), which `loom_verify.py` does automatically.
- Always enforce a hard per-process timeout when executing `chan`/`select` fixtures so a deadlock fails fast instead of hanging the verification run.
- `select` chooses pseudo-randomly among all ready arms; a closed, drained channel is always ready and yields `None`, so arms must handle `None` (for example `break`) rather than assuming another arm will be picked.
- All channel queues share one monitor. Never call user code or `loom:..._drop` functions while holding that lock (sends on a closed channel drop outside the lock).

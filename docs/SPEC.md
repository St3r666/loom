# Loom Language and Compiler Specification

This document is the authoritative contract for the Loom language, the `loomc` CLI, diagnostic codes, and staged implementation milestones.

Current compiler: `loomc 1.1.0-m5` (`"milestone": "m5"` in `loomc doctor --json`).

## 1. Design goals

Loom targets CLI tools, backend services, concurrent network programs, and general native utilities.

1. Guarantee memory safety without garbage collection and without lifetime annotations (`'a`).
2. Keep daily syntax low-ceremony, with `.` member and variant access and `[T]` generic syntax.
3. Compile to readable, deterministic, strict C11 (`-std=c11 -Wall -Wextra -Werror -pedantic-errors` or MSVC `/std:c11 /W4 /WX`).
4. Enforce fail-closed verification: every memory-safety rule has explicit negative compile-time or runtime tests.

## 2. Memory model (MVS and non-escaping borrows)

Every value has a single owner. Values are either `Copy` (`int`, `bool`, and aggregates whose fields and variant payloads are all `Copy`) or linear owned values (`BoxInt`, `String`, `Vec[T]`, and structs or enums containing owned values).

### Structs, fields, and methods (M1)

- Declaration: `struct Point { x: int, y: int }` (trailing comma optional).
- Construction: `Point { x: 1, y: 2 }`; every field must appear exactly once with the declared type. Struct literals are disallowed directly inside `if`/`while`/`for` header expressions to keep condition parsing unambiguous.
- Field access: `p.x` reads or mutates a field. Mutation requires a mutable `var` binding or `inout` access; assigning a field through an immutable `let` binding is `E0205`.
- Methods: `impl Point { fn sum(self) -> int { ... } fn bump(inout self, d: int) { ... } fn into_x(sink self) -> int { ... } }`.
  - `self` is an `in` (read-only) borrow of the receiver.
  - `inout self` requires a mutable receiver and participates in path exclusivity against every other argument at the call site.
  - `sink self` transfers ownership of the receiver; non-`Copy` receivers require `move` semantics on the receiver binding and are dropped by the callee.
- Drop: every non-`Copy` struct gets a deterministic `drop` that drops owned fields in reverse declaration order, recursively for nested owned structs, `String`, `Vec[T]`, and `BoxInt`. `Copy` structs have no drop.
- Moves out of fields: `move p.a` transfers one field at a call site; remaining fields still drop normally, while the moved field is zeroed and not dropped again.

### Parameter passing modes

| Mode | Syntax (signature) | Call-site syntax | Semantics |
| :--- | :--- | :--- | :--- |
| `in` (default) | `x: T` or `x: in T` | `x` | Read-only non-escaping borrow. Caller keeps ownership. |
| `inout` | `x: inout T` | `inout x` | Exclusive mutable non-escaping borrow. Caller keeps ownership and must bind `x` with `var`. |
| `sink` | `x: sink T` | `move x` (non-`Copy`) or `x` (`Copy`) | Transfers ownership to callee. Non-`Copy` caller binding becomes moved and cannot be read, borrowed, or moved again until re-assigned. |

Struct field paths may be passed at call sites: `inout pair.a`, `inout pair.b`, `pair.a` (read-only borrow), and `move pair.a`.

### Safety invariants

1. **Law of Exclusivity (path-based).** Within a single call or active borrow scope, exclusive accesses (`inout` or `move`) may not overlap another `in` or exclusive access rooted at the same binding. Paths are compared by prefix: a whole binding overlaps any of its fields, and identical field paths overlap, while disjoint struct fields (for example `inout pair.a` and `inout pair.b`, or `pair.a` and `inout pair.b`) are allowed. Each argument and method receiver includes the accesses needed to evaluate it, including nested calls, index bases and index expressions. Compare these accesses across arguments and against the receiver, preserving nested receiver modes and treating copies as reads. A loop must restore moved outer values before a back edge, `continue` or `break`, including moves in its condition. An active `for x in v` loop holds a read-only borrow of `v`; mutating, index-assigning, or moving `v` in the loop body is rejected with `E0202`.
2. **Non-escaping borrows.** `in` and `inout` references are second-class. They cannot be stored in struct fields, enums, collections, or globals, cannot be returned from functions (including `-> in T` / `-> inout T` signatures), and moving out of an `in`/`inout` parameter or a field of a borrowed parameter is rejected with `E0203`.
3. **Immutability by default.** `let` bindings cannot be reassigned or passed as `inout`. `var` bindings allow reassignment and `inout` borrows. An uninitialized typed `let x: T` may be initialized once (for example in both branches of an `if`); after initialization it is immutable.
4. **Definite initialization.** Typed declarations without initializers (`var x: int`, `let x: int`, `var b: BoxInt`) are allowed. Reading, borrowing, or moving a possibly uninitialized binding fails with `E0204`. Assigning in both `if` and `else` branches marks the binding initialized after the `if`; assigning in only one branch leaves it possibly uninitialized (`E0204` on subsequent use).
5. **Deterministic cleanup.** Owned locals run `drop` in reverse declaration order at scope exit, on `return`, and when leaving via `break` or `continue`. Struct fields drop in reverse declaration order; `Vec[T]` drops live elements from last to first and then frees its backing buffer. Moved bindings are not dropped by the caller.
6. **`defer`.** `defer stmt` or `defer { ... }` registers cleanup that runs in strict LIFO order at scope exit, before owned locals of that scope are dropped. Deferred bodies use names visible at registration and are checked against the initialization and move state at each exit, in execution order. Defers run on normal block end, early `return`, `break`, and `continue`. `break`/`continue` outside a loop is a syntax error (`E0002`); `return` inside a `defer` is rejected (`E0002`).
7. **Condition temporaries.** Temporary owned values created while evaluating an `if`, `while`, or `for` condition are dropped after the condition is evaluated on every iteration (including `while box_get(box_new(i)) < 3`), never hoisted out of the loop. Short-circuit `&&`/`||` right-hand-side temporaries are dropped at the end of the right-hand side evaluation.
8. **No null pointers.** Absence is represented by `Option[T]`.
9. **Bounds safety.** `Vec[T]` indexing `v[i]` and index assignment `v[i] = val` check `0 <= i < len` at runtime and trap with `loom: index out of bounds` on stderr and exit code `102`.
10. **Checked integer arithmetic (zero C11 UB).** Signed 64-bit `+`, `-`, `*`, `/`, `%`, and unary `-` perform overflow and divide-by-zero checks in strictly conforming C11 before executing the operation. Overflow (`INT64_MAX + 1`, `INT64_MIN / -1`, `-INT64_MIN`) prints `loom: integer overflow` to stderr and exits `102`. Division or remainder by zero prints `loom: division by zero` to stderr and exits `102`.
11. **Observable drop tracing.** Setting `LOOM_TRACE_DROPS=1` in the runtime environment causes owned heap allocations (`BoxInt`, `String`, `Vec[T]`, `Map[K, V]`, `Pool[T]`) to emit `[loom-trace] alloc #<id> val=<v>`, `[loom-trace] drop #<id> val=<v>`, and an `atexit` `[loom-trace] summary allocs=<A> drops=<D> live=<L>` line to stderr without altering stdout. `BoxInt` values are their stored int, `String` values are UTF-8 byte lengths, `Vec` values are their element counts at creation/drop time, and `Map`/`Pool` values are their live entry/element counts at drop.

### String and Vec types (M1)

- `String`: owned heap UTF-8 string. String literals `"..."` support `\n`, `\t`, `\"`, and `\\` escapes.
  - `s.len() -> int`, `s.is_empty() -> bool`, `s.clone() -> String`, `s.concat(other: String) -> String`
  - `s1 + s2 -> String`, `s1 == s2 -> bool`, `s1 != s2 -> bool` (byte-for-byte content equality)
  - `println(s: String)` prints the string followed by a newline; `eprintln(s: String)` writes the string followed by a newline to stderr.
- `Vec[T]` for concrete element types `int`, `bool`, `BoxInt`, `String`, and user structs:
  - `Vec[T].new()`, `v.push(val)` (takes ownership; non-`Copy` variables require `move v`), `v.len() -> int`, `v.is_empty() -> bool`
  - `v[i]` read (non-`Copy` elements are read-only borrows; cannot be moved out by index) and `v[i] = val` (drops the old non-`Copy` element)
  - `for x in v { ... }` read-only borrow of `v`; `x` is `Copy` by value or a read-only reference for owned elements.

### Tagged unions and exhaustive matching (M2)

```loom
enum Shape { Empty, Circle(int), Rect(int, int) }
fn area(s: Shape) -> int {
    return match s {
        Shape.Empty => 0,
        Circle(r) => r * r,
        Rect(w, h) => { let a = w * h; a },
    }
}
```

- Construct variants with `Shape.Empty`, `Shape.Circle(5)`, or `Shape.Rect(3, 4)`. Constructors take ownership like struct literals. A payload may use a `move` marker. Storing a borrowed owned value is forbidden.
- A match evaluates its scrutinee once. It copies a Copy enum and consumes an owned enum. Matching a borrowed owned enum by value is E0203. Each named payload becomes an immutable arm-local owner or copy. An underscore ignores a payload or covers all remaining variants. Drop unclaimed payloads in reverse tuple order on scope exit. Drop only the active variant. Tags start at one and zero denotes a moved or uninitialized slot.
- Qualifying a pattern with its enum name is optional. Check payload arity, arm value types and coverage. Missing variants give E0301. Repeated variants and arms after exhaustive coverage give E0302.
- A statement match permits block arms with local statements and normal control flow. A value match uses an expression or the final expression of a block on each falling-through path. Moves and initialization join across those paths.

### Option, Result and propagation (M2)

`Option[T]` has `Some(T)` and `None`. `Result[T, E]` has `Ok(T)` and `Err(E)`. Use bare constructors in a typed context or supply an explicit type, as in `Result[int, String].Ok(5)`. A missing type parameter needs an annotation when the payload alone cannot determine it.

```loom
fn read(x: sink Result[BoxInt, String]) -> Result[int, String] {
    let b = x?
    return Ok(box_get(b))
}
```

Postfix `?` takes the success payload. On failure it returns `None` or transfers the error into the enclosing return type. The enclosing function must return the same family with the same error type (E0101). The success type may change. Early return runs the same cleanup as explicit return, innermost scope first. Within each scope, defers run in LIFO order before reverse-order local drops. Partially constructed values and evaluated arguments also unwind. Propagation inside a defer is E0002.

### Concrete generic instances (M2)

Declare `fn id[T](x: T) -> T { return x }`, `struct Pair[A, B] { first: A, second: B }`, `impl[A, B] Pair[A, B] { fn first(self) -> A { return self.first } }` or `enum Choice[A, B] { Left(A), Right(B) }`. Call `id[int](7)` or `id(7)`. Construct `Pair[int, bool] { first: 1, second: true }` or infer parameters from the fields.

The compiler specializes generic bodies on demand, once per concrete argument list. Each instance receives normal type and ownership checks. Returning a non-Copy parameter by value requires a sink. Inference uses direct arguments, structural type arguments and local expected types. There is no runtime type dictionary, interface bound or global type inference. M2 methods take their type parameters from the impl in declaration order. Nested vectors retain the M1 restriction.

### Implicit interfaces (M3)

```loom
interface Counter { fn get(self) -> int; fn add(inout self, delta: int) }
struct Count { n: int }
impl Count {
    fn get(self) -> int { return self.n }
    fn add(inout self, d: int) { self.n = self.n + d }
}
fn dynread(x: Counter) -> int { return x.get() }
```

- `interface Name { fn method(...) }` declares method signatures without bodies. Interfaces cannot be generic and cannot have `impl` blocks.
- Satisfaction is implicit and structural: a concrete struct satisfies an interface when it provides every method with the same name, receiver mode (`self`, `inout self`, `sink self`), parameter modes/types, and return type. Missing methods or mode mismatches are `E0303`.
- Static bounds: `fn get[T: Read](x: T) -> int { return x.value() }` checks the concrete type argument against the bound (`E0303`) and monomorphizes to a direct call with no runtime dispatch or allocation.
- Dynamic interface values (`x: Counter`, `x: inout Counter`) are non-escaping fat pointers (`data` plus a static vtable) built on the stack at the call site; dispatch is allocation-free. Interface values cannot be stored in struct fields, enum payloads, or collections, or returned from functions (`E0203`).

### Structured concurrency and channels (M3)

- `scope |s| { ... }` owns child tasks declared as `s.spawn(|| { ... })` directly in the scope block. The scope joins every child and closes captured channels before running defers and dropping scope locals whenever control leaves the block (including `return`, or a `break`/`continue` that exits the scope). `s.spawn` outside that immediate block is `E0401`.
- A spawned closure may capture enclosing bindings read-only. Capturing a `var` or `inout` binding is `E0401`; captured bindings stay read-only borrowed until the scope exits. Read-only captures of owned values (for example `in String`) are joined before the owner drops.
- `chan[T](capacity)` creates a bounded channel (`capacity > 0`) of `T` elements. Channels and `Sender[T]` handles are non-Copy owned values.
  - `q.send(move x)` transfers ownership of a non-Copy element; using `x` afterwards is `E0201`. `send` returns `bool` and drops the value if the channel is already closed.
  - `q.recv() -> Option[T]` blocks until a value is available or the channel is closed and drained (`None`).
  - `q.close()` closes the channel; buffered values can still be received before `None`. `q.sender() -> Sender[T]` creates an owned sending handle.
  - Channels captured by producer tasks close automatically once the scope seals and every producer task and explicit sender handle is gone, so receiving loops terminate with `None`. Dropping a channel drains and drops remaining queued values. `LOOM_TRACE_DROPS=1` stays balanced (`live=0`) across channel transfers.
- `select { x = a.recv() => { ... }, b.recv() => { ... }, default => { ... } }` runs exactly one ready arm (a buffered value or a closed, drained channel, which yields `None`). Without `default` it blocks until an arm is ready; with `default` it runs `default` when no arm is ready. Among multiple ready arms one is chosen pseudo-randomly so a closed channel cannot starve the others. All queues share one monitor, so checking arms and sleeping are atomic with no lost wakeups or busy-spin, and no user code or drop runs while the monitor is held.
- Generated C11 uses pthreads on POSIX/WSL and Win32 threads on Windows under strict C11 flags (`-pthread` on POSIX).

### Map[K, V] (M4)

`Map[K, V]` is an owned, non-`Copy` heap hash map with deterministic drop of all entries and its backing table. `LOOM_TRACE_DROPS=1` stays balanced (`live=0`).

- Key types: `int` or `String`. Value types: `int`, `bool`, `BoxInt`, `String`, or a plain user struct (not `Map`, `Pool`, `Id`, `Option`, `Result`, or an interface).
- `Map[K, V].new()` creates an empty map.
- `m.set(key, val)` inserts or overwrites and returns `()`; an overwritten owned value is dropped immediately. The receiver requires `var` (`inout`); non-`Copy` keys or values require `move`.
- `m.get(key) -> Option[V]` returns `None` when absent; for `Copy` values `Some` copies the value, for `String` or cloneable structs `Some` clones it (requiring a cloneable value type, `E0101`).
- `m.contains(key) -> bool` tests presence without mutation.
- `m.remove(key) -> Option[V]` removes the entry and moves the owned value out, or returns `None`.
- `m.len() -> int` and `m.is_empty() -> bool`.

### Pool[T] and Id[T] (M4)

`Pool[T]` is an owned, non-`Copy` generational arena; `Id[T]` is `Copy` and comparable with `==`/`!=`. Element types follow the same set of allowed value types as `Map` values. Dropping a pool drops all live elements in slot order, then frees its backing storage (`live=0` under drop tracing).

- `Pool[T].new()` creates an empty pool.
- `p.insert(val) -> Id[T]` allocates a new slot or reuses a free slot with an incremented generation (`>= 1`); non-`Copy` values require `move`.
- `p.get(id) -> Option[T]` returns `None` for out-of-range ids or stale generations; `Some` copies `Copy` elements or clones cloneable elements (otherwise `E0101`), matching `Map.get`.
- `p.set(id, val) -> bool` updates a live slot, dropping the old value and returning `true`; stale or invalid ids drop `val` and return `false`.
- `p.remove(id) -> Option[T]` frees a live slot, bumps its generation so all old ids become stale, and returns `Some(val)`; invalid/stale ids return `None`.
- `p.contains(id) -> bool`, `p.len() -> int`, `p.is_empty() -> bool`.

Mutating operations (`insert`, `set`, `remove`) require a mutable receiver (`inout self`).

### extern "C" FFI and `--link-c` (M4)

```loom
extern "C" {
    fn abs(n: int) -> int;
    fn puts(s: String) -> int;
    fn srand(seed: int);
}
```

- `extern "C" { ... }` declares external functions with scalar signatures. Multiple declarations are separated by `;` or newlines. Parameter and return types are `int` (`int64_t`), `bool` (`bool`), `String` (`const char *`, read-only borrow), and `()` (`void`, also the default return when `->` is omitted). Mode markers default to `in`.
- Extern names are reserved against `LoomNative*`, `LoomTask*`, `chan*`, and `main`; duplicate declarations or declarations that collide with Loom functions are rejected (`E0101`/`E0103`). Calls are typechecked against the declaration.
- Emitted C11 declares prototypes only for user externs, skipping functions already declared by the C standard headers (`abs`, `labs`, `llabs`, `atoi`, `atol`, `atoll`, `strlen`, `strcmp`, `strncmp`, `puts`, `putchar`, `exit`) to avoid conflicting libc prototypes.
- `loomc build` and `loomc run` accept repeatable `--link-c <file.c>` flags. Each extra C11 source is compiled and linked into the binary under both MSVC (`/std:c11 /W4 /WX`) and GCC/Clang (`-std=c11 ... -pthread`).

### CLI, file I/O, assertions, and int formatting (M4)

- The generated entry point is `int main(int argc, char **argv)`, capturing arguments for the program.
- `args_len() -> int` returns the argument count (including the program name).
- `args_get(i: int) -> String` returns the `i`-th argument as an owned `String`, bounds-checked to `0 <= i < args_len()`; out-of-range traps with `loom: index out of bounds` on stderr and exit code `102`.
- `file_write(path: String, content: String) -> Result[(), String]` borrows both arguments, writes the full content to `path`, and returns `Ok(())` or `Err(message)`.
- `file_read(path: String) -> Result[String, String]` borrows the path, reads the whole file, and returns `Ok(content)` or `Err(message)`.
- `assert(cond: bool)` does nothing when true; when false it prints `loom: assertion failed\n` to stderr and exits `102`.
- `int_to_string(v: int) -> String` formats a signed 64-bit integer as an owned decimal `String`.
- File APIs use `fopen_s` under `_MSC_VER` and standard `fopen` elsewhere.

### Multi-file modules (`import`) (M5.1)

- `import "<path>"` lines appear at top level before other items. Project imports (`import "math/geom"`) resolve against the project root (the directory containing the root `.lm` file, or the directory argument to `loomc`); `./` and `../` imports resolve against the importing file's directory.
- Paths use `/` on every host and omit `.lm`. Absolute paths, drive prefixes, `\` separators, explicit extensions, empty segments, project-import `..` escapes, or any resolved file outside the project root are `E0603`. Missing/unreadable module files and non-portable case-colliding module paths are also `E0603`.
- Each import binds its basename as a local module name (`geom`, `Point`, etc. accessed as `geom.Point`); colliding bindings or a binding that shadows a top-level item are `E0103`. Importing the same canonical module twice binds once. The root module's path is `<root>`; imported modules may not define `fn main` (`E0104`). A deterministic DFS back-edge (including self-import) reports `E0601` at the import site with the cycle chain.
- `pub` is allowed on top-level `fn`, `struct`, `enum`, `interface`, and `impl` methods; `pub struct` exports its fields and `pub enum` its variants/payloads. Cross-module access to non-`pub` items is `E0602`. Methods resolve by receiver type regardless of defining module, but must be `pub` when called from outside. `pub extern "C"` exports extern declarations beyond their module.
- Deterministic C11 mangling: root-module symbols keep M0–M4 names; every imported-module symbol carries `loom_mod_<hash12>_`, where `<hash12>` is the first 12 lowercase hex characters of SHA-256 over the canonical module path (UTF-8, relative to project root, never absolute host paths). Colliding prefixes widen to 16 then 24 hex characters and are recorded in the emitted header comment. Emission order is dependencies before dependents (ties by UTF-8 byte order of canonical path), root last; each module block starts with `/* module: <canonical path> */` and functions are `static`.

### M5.2 scalar and data stdlib

- `f64`: IEEE-754 binary64 `Copy` scalar mapped to C `double`; literals require a decimal point or exponent; no implicit `int` conversion. Arithmetic follows IEEE-754 without trapping. `f64_from_int(n) -> f64`; `f64_to_int(x) -> int` truncates toward zero and traps `loom: float out of range` (exit `102`) for NaN, infinity, or values outside `[-2^63, 2^63)`. `f64_is_nan(x) -> bool`, `f64_is_finite(x) -> bool`. `parse_f64(s) -> Result[f64, String]` is strict decimal only (`Err("float out of range")`, `Err("invalid float")`); `parse_int(s) -> Result[int, String]` is strict signed 64-bit decimal (`Err("integer out of range")`, `Err("invalid integer")`). `f64_to_string(x)` uses shortest round-trip Ryu decimal formatting with explicit fixed/scientific rules (`nan`, `inf`, `-inf`, `-0.0`, `0.0`; fixed for `1e-4 <= |x| < 1e15` with `.0` on integral values; lowercase `e` scientific otherwise).
- `Bytes`: owned heap byte buffer with `Bytes.new()`, `bytes_from_string(s)`, `len()`, `is_empty()`, `clone()`, `push(byte)` (`loom: byte out of range` trap for `<0` or `>255`), `b[i]` read and `b[i] = byte` assignment (`loom: index out of bounds` trap, byte range checked), `for byte in b`, `file_read_bytes(path)`, `file_write_bytes(path, data)`, and `bytes_to_string(b) -> Result[String, String]` (strict RFC 3629 UTF-8; invalid input returns `Err("invalid utf-8")` and leaves `b` intact). Traces allocations/drops under `LOOM_TRACE_DROPS=1` and ends `live=0`.
- `String` extensions: `trim()` (ASCII whitespace), `contains(needle)`, `starts_with(prefix)`, `ends_with(suffix)` (byte-exact borrows), `replace(from, to)` (left-to-right non-overlapping; empty `from` clones), `split(sep) -> Vec[String]` (empty `sep` traps `loom: empty separator`; trailing separator yields trailing empty string; `"".split(",")` yields `[""]`), `slice(start, end)` (byte range traps `loom: string index out of bounds`, split UTF-8 code point traps `loom: invalid utf-8 boundary`). `len()` remains UTF-8 byte length.
- `JsonValue` (`Null`, `Bool`, `Int`, `Float`, `Str`, `Arr(Vec[JsonValue])`, `Obj(Vec[JsonEntry])`, `pub struct JsonEntry { key: String, value: JsonValue }`): recursive enum storage is heap-backed through `Vec`, declared topologically in C11. `json_parse(text) -> Result[JsonValue, String]` accepts strict RFC 8259 JSON with integer tokens outside signed 64-bit as `Err("json integer out of range")`, overflowing float tokens as `Err("json float out of range")`, and nesting depth capped at `64` (`Err("json depth limit exceeded")` at depth 65). Duplicate object keys overwrite in place (last wins). `json_stringify(v)` emits compact JSON with object keys sorted by UTF-8 bytes and escapes for `"`, `\`, and control bytes (valid UTF-8 passes through; non-finite floats serialize as `null`). Accessors return owned clones: `json_get`, `json_at`, `json_as_int`, `json_as_f64` (also accepts `Int`), `json_as_bool`, `json_as_string`, `json_as_array`; `json_type_name(v)` returns `null`, `bool`, `int`, `float`, `string`, `array`, or `object`. Parse success/error, stringify, and accessors keep drop tracing balanced (`live=0`).
- `fs` and `time`: `fs_exists(path)`, `fs_is_dir(path)`, `fs_mkdir_all(path)`, `fs_remove_file(path)` (regular file only), `fs_remove_dir_all(path)` (refuses empty, `.`, `..`, roots, and symlink/reparse final components with `Err("refusing to remove unsafe path")`; never follows links while recursing), `fs_list_dir(path) -> Result[Vec[String], String]` (entry names only, sorted by UTF-8 bytes), `time_unix_ms()`, monotonic `time_monotonic_ms()`, and `time_sleep_ms(ms)` (negative traps `loom: negative sleep`, exit `102`).

### M5.3 linker, FFI extensions, and desktop builtins (M5.4)

- `loomc build` and `loomc run` accept repeatable `--link-c <file.c>`, `--link-lib <name>`, `--lib-dir <dir>`, `--include-dir <dir>`, and `--subsystem console|windows` (in addition to `--cc`/`--sanitize`). Mapping: `--link-lib` appends `<name>.lib` on MSVC or `-l<name>` (normalized suffix stripping) on GCC/Clang; `--lib-dir` maps to `/LIBPATH:<dir>` or `-L<dir>`; `--include-dir` maps to `/I<dir>` or `-I<dir>`; `--subsystem console` selects `/SUBSYSTEM:CONSOLE` (no-op on GCC/Clang), `--subsystem windows` selects `/SUBSYSTEM:WINDOWS /ENTRY:mainCRTStartup` on Windows and is `E0604` on non-Windows hosts.
- `--link-lib` values must match `^[A-Za-z0-9_.+][A-Za-z0-9_.+-]*$`; `--lib-dir`/`--include-dir` reject empty values, control characters, quotes, and shell metacharacters (`& | < > ^ % !` etc.). Invalid values are `E0604` with no output binary. The compiler never concatenates user values into a shell command line; toolchain processes are spawned with argv lists.
- `extern "C"` extends parameter/return types with `f64` (`double`) and `RawPtr` (`void *`). `RawPtr` is a `Copy` scalar supporting `raw_is_null(p) -> bool`, passable/storable in structs/enums, not arithmetic/dereferenceable. Extern `String` parameters remain read-only `const char *` borrows; `sink` parameters and owned `String` returns are rejected with `E0604`.
- M5.4 desktop support adds repeatable `--runtime webview2` and `--runtime headless-rpc` on `build`/`run`, the desktop builtins (`DesktopConfig`, `DesktopApp`, `RpcRequest`, `RpcResponse`, `desktop_start`), and the `runtime/` C11 WebView2/headless transports. Using any desktop builtin without an enabled runtime, or `--runtime webview2` on a non-Windows host, is `E0605`. Passing both runtimes on Windows selects a dual-transport executable. Headless loopback RPC uses `LOOM_RPC_TOKEN` (32 lowercase hex; otherwise a generated token is written under `LOOM_WEBVIEW_USER_DATA_DIR`), loopback-only `Host` checks, token-gated `/__loom/bootstrap.js` and `POST /rpc`, CSP/nosniff/no-referrer response headers, and canonical asset serving that rejects traversal, backslashes, and symlink/reparse escapes (`403`/`404`). Native WebView2 requires absolute `LOOM_WEBVIEW_USER_DATA_DIR`, rejects any `WEBVIEW2_*` override, loads `<exe_dir>\WebView2Loader.dll`, allowlists only `https://app.loom.test`, cancels popups, keeps DevTools off unless `devtools_port` is `1024..65535`, and tears down tracked Job Object children by PID+create-time. Full architecture, RPC method table, security contract, and exact startup errors are specified in [docs/M5_DESKTOP_DESIGN.md](./M5_DESKTOP_DESIGN.md).

## 3. CLI contract (`loomc`)

All commands operate on UTF-8 `.lm` source files. A path argument may be a `.lm` file or a project directory; directories resolve `<dir>/<project>.lm` when exactly one root file exists and no `main.lm`, otherwise `main.lm`, loading all transitive imports.

| Command | Purpose | Exit codes |
| :--- | :--- | :--- |
| `loomc --version` | Print compiler version, embedded git revision, and source fingerprint (`loomc <ver> (rev <rev>, fp <16-hex>)`). Current version string: `loomc 1.1.0-m5 (rev <rev>, fp <16-hex>)`. | `0` |
| `loomc doctor [--json]` | Read-only environment check for `loomc` (including `git_rev`, 64-hex `source_fingerprint`, and `"milestone":"m5"`), C11 compiler, and sanitizer capabilities. | `0` healthy, `2` missing C11 compiler or broken toolchain |
| `loomc check [--format text\|json] [--runtime webview2\|headless-rpc]... <file.lm\|dir>` | Lex, parse, load transitive modules, check visibility/cycles (`E0601`–`E0603`), typecheck, and run MVS ownership, exclusivity, escape, and definite-initialization analysis. | `0` valid, `1` compile diagnostic, `2` CLI or I/O error |
| `loomc emit-c [--format text\|json] [--runtime webview2\|headless-rpc]... <file.lm\|dir> [-o <out.c>]` | Check and emit deterministic C11 source for all reachable modules (dependencies first, root last) to `-o` or stdout. | `0` valid, `1` compile diagnostic, `2` CLI or I/O error |
| `loomc build [--format text\|json] [--cc <path>] [--sanitize <mode>] [--link-c <file.c>]... [--link-lib <name>]... [--lib-dir <dir>]... [--include-dir <dir>]... [--subsystem console\|windows] [--runtime webview2\|headless-rpc]... <file.lm\|dir> -o <out_bin>` | Check, emit C11, compile with strict C11 flags into `<out_bin>`, and clean temp files. Repeatable `--link-c` extra C11 sources and linker/include/subsystem/runtime flags are applied under MSVC or GCC/Clang; invalid flags or FFI signatures are `E0604`, desktop misconfiguration is `E0605`. | `0` built, `1` compile diagnostic, `2` CLI, I/O, or C toolchain error |
| `loomc run [--format text\|json] [--cc <path>] [--sanitize <mode>] [--link-c <file.c>]... [--link-lib <name>]... [--lib-dir <dir>]... [--include-dir <dir>]... [--subsystem console\|windows] [--runtime webview2\|headless-rpc]... <file.lm\|dir> [-- <args...>]` | Build in a disposable temp directory (including any `--link-c` sources and desktop runtimes), run the binary forwarding stdout and stderr, clean temp files, and return the program's exit code. | Program exit code on run (`102` on Loom runtime trap), `1` compile diagnostic, `2` CLI, I/O, or C toolchain error |
| `loomc fmt [--check] <path...>` | Format `.lm` files (or directories recursively) in place, or with `--check` report files whose formatted output differs without modifying them. Import lines format as `import "<path>"`. | `0` formatted/already clean, `1` `--check` found unformatted files, `2` CLI or I/O error |
| `loomc test [--format text\|json] <path...>` | Extract and run every top-level `test "name" { ... }` block from `.lm` files (or directories recursively) without requiring `main`; tests in imported modules are deduplicated per canonical module and reported as `<module>::<test name>`. | `0` all tests passed, `1` any test failed, `2` CLI or I/O error |

`--sanitize <mode>` accepts `none`, `address`, `undefined`, `thread`, or `rtc`. If the host C compiler does not support the requested sanitizer mode, `loomc build` and `loomc run` exit `2` with an explicit diagnostic and never silently downgrade to `none`.

Exit code `101` indicates an unhandled Rust compiler panic and is always a compiler bug. Exit code `102` indicates a defined Loom runtime safety trap (integer overflow, division by zero, null box access, out-of-bounds `Vec`/`Bytes`/`args_get` access, failed `assert`, float-to-int out of range, byte/string slice/separator/negative-sleep traps, or out-of-memory). Compile diagnostics `E0601`–`E0605` exit `1`; CLI/I/O and toolchain failures exit `2`.

## 4. Diagnostic format

Text format:

```text
error[E0201]: use of moved value 'b'
  --> path/to/file.lm:9:17
```

JSON format (`--format json`):

```json
{
  "ok": false,
  "diagnostics": [
    {
      "code": "E0201",
      "severity": "error",
      "message": "use of moved value 'b'",
      "file": "path/to/file.lm",
      "line": 9,
      "column": 17
    }
  ]
}
```

## 5. Error code registry

- `E0001`: Lexer error (invalid character, invalid UTF-8, or malformed/unknown string escape).
- `E0002`: Parser syntax error, nesting depth guard, `break`/`continue` outside a loop, or `return` inside `defer`.
- `E0101`: Type or call arity mismatch, invalid field/struct literal type.
- `E0102`: Undefined variable, function, struct, field, or method.
- `E0103`: Duplicate function, struct, method, field, or binding definition in the same scope.
- `E0104`: Missing `main` function or invalid `main` signature (`fn main() -> int` or `fn main()`).
- `E0201`: Use of moved value (read, borrow, or second move after `sink`/`move`, partial-field move, or move assignment).
- `E0202`: Law of Exclusivity violation (conflicting `inout`/`inout`, `in`/`inout`, `move`/`in` accesses across overlapping path prefixes or active `for`-loop borrows).
- `E0203`: Escaping borrow (storing or returning an `in` or `inout` reference, storing or returning an interface value, or moving out of a borrowed parameter or borrowed parameter field).
- `E0204`: Read, borrow, move, or field assignment of a possibly uninitialized binding.
- `E0205`: Mutation or `inout` borrow of an immutable `let` binding, immutable struct field, or `in` parameter.
- `E0206`: Call-site mode marker mismatch (missing `inout` or `move`, or forbidden marker for an `in` parameter), or non-variable receiver for a mutable operation.
- `E0301`: Non-exhaustive `match` expression (M2).
- `E0302`: Unreachable `match` arm (M2).
- `E0303`: Type does not satisfy required `interface` (M3).
- `E0401`: Concurrent data-race violation (illegal borrow capture in `spawn` or non-owned send on `chan`) (M3).
- `E0501`: Reserved post-v1 keyword `async` encountered by the compiler; emits a milestone-gate diagnostic instead of silently treating it as an identifier. All M0–M5 language features, including `extern "C"`, are implemented.
- `E0601`: Import cycle (including self-import) reported at the import site with the cycle chain (M5.1).
- `E0602`: Cross-module access to a non-`pub` function, type, enum, interface, variant, or method (M5.1).
- `E0603`: Missing/unreadable module file or invalid import path form (absolute, drive prefix, backslash, explicit extension, empty segment, `..` escape outside project root, case-colliding module paths) (M5.1).
- `E0604`: Forbidden linker or FFI option: shell metacharacters or invalid forms in `--link-lib`/`--lib-dir`/`--include-dir`, `--subsystem windows` on a non-Windows target, or invalid `extern "C"` signature (`sink` parameter, owned `String` return, unknown type) (M5.3).
- `E0605`: Desktop builtin used without `--runtime webview2`/`--runtime headless-rpc`, or desktop runtime requested for an unsupported target (M5.4).

## 6. Staged milestones

| Milestone | Scope | Verification status |
| :--- | :--- | :--- |
| **M0 (Bootstrap)** | `loomc` CLI (`--version`, `doctor`, `check`, `emit-c`, `build`, `run`, `fmt`, `test`), `fn`, `int`, `bool`, `BoxInt` (owned heap linear type with deterministic `drop`), `let`/`var`, `in`/`inout`/`sink`, `if`/`else`/`while`/`return`, `print_int`, `E0001`–`E0104`, `E0201`, `E0202`, `E0205`, `E0206`, `E0501`, deterministic C11 emission, strict C11 native build. | Implemented and live-verified |
| **M1 (Composites & Ownership)** | `struct` values and literals, fields, `impl` methods (`self`/`inout self`/`sink self`), reverse-field recursive `drop`, path-based disjoint field exclusivity (`inout pair.a`/`inout pair.b`, `inout p.x`, `move p.a`), `E0203` borrow escape in fields/returns/borrowed fields, `E0204` definite initialization, `defer` LIFO on block/return/break/continue, loop-condition temporary cleanup, `String` (escapes, methods, `+`, `==`/`!=`, `println`), `Vec[T]` (`int`, `bool`, `BoxInt`, `String`, structs; push/index/set/for, drops, bounds traps), `break`/`continue`. | Implemented and live-verified |
| **M2 (ADTs & Generics)** | `enum` tagged unions, exhaustive `match` (`E0301`/`E0302`), `Option[T]`, `Result[T, E]`, `?` propagation with drop/defer unwinding, `[T]` generic monomorphization. | Implemented; verified by the M2 suite |
| **M3 (Interfaces & Concurrency)** | Implicit `interface` (static bounds and non-escaping fat pointers), `scope`, `spawn`, `chan[T]`, `select`, `E0303`, `E0401`, TSan race checks. | Implemented; verified by the M3 suite and WSL GCC TSan/ASan |
| **M4 (Tooling & FFI)** | `extern "C"` FFI and repeatable `--link-c`, `Map[K, V]`, `Pool[T]`/`Id[T]` generational arena, CLI args (`args_len`/`args_get`), `file_read`/`file_write`, `assert`, `int_to_string`, `loomc fmt [--check]`, and `loomc test` (`test "..."` blocks). | Implemented and live-verified |
| **M5 (Modules, Stdlib, FFI & Desktop)** | M5.1 multi-file `import`/visibility/deterministic mangling, M5.2 `f64`/`Bytes`/`String`/`JsonValue`/`fs`/`time`, M5.3 linker flags and extended `extern "C"` (`f64`/`RawPtr`), M5.4 desktop builtins and `webview2`/`headless-rpc` transports; full architecture and security contract in [docs/M5_DESKTOP_DESIGN.md](./M5_DESKTOP_DESIGN.md). | Implemented and live-verified (M5.1–M5.4); `verify-loom-desktop` 33-case suite passes on Windows (32 PASS, 1 host-gated `SKIPPED_ENV`) |

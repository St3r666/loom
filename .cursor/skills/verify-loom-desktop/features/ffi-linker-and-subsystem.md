# FFI, linker flags, and subsystem

M5 extends the M4 toolchain with `--link-lib`, `--lib-dir`, `--include-dir`, and `--subsystem`, and extends `extern "C"` with `f64` and opaque `RawPtr`. Linker arguments must never pass through a shell: metacharacters, leading option dashes, and invalid signatures are rejected with `E0604`.

## Sub-features

- `link-lib` maps `--link-lib <name>` to `<name>.lib` on MSVC and `-l<name>` on GCC/Clang with an allowlist of `^[A-Za-z0-9_.+][A-Za-z0-9_.+-]*$` (rejecting leading `-` or `/` and path separators).
- `lib-and-include-dirs` maps `--lib-dir` and `--include-dir` to `/LIBPATH:` and `/I` on MSVC and `-L` and `-I` on GCC/Clang.
- `arg-injection-reject` rejects shell metacharacters and leading `-` or `/` in linker options with `E0604` and exit `1`.
- `ffi-f64-rawptr` allows `f64` and `RawPtr` parameters and returns in `extern "C"`, plus `raw_is_null`.
- `ffi-signature-reject` rejects `sink` parameters and owned `String` returns in `extern "C"` with `E0604`.
- `subsystem-select` selects the console or GUI PE subsystem via `--subsystem console` and `--subsystem windows`.
- `subsystem-platform-gate` rejects `--subsystem windows` on non-Windows hosts with `E0604`.

## How to get to it (user POV)

- Run `loomc build --link-lib ws2_32 <root.lm> -o <out.exe>` or add `--lib-dir <dir> --include-dir <dir>` with `--link-c`.
- Declare `extern "C" { fn helper(x: f64, h: RawPtr) -> f64; }` and call it through Loom with checked types.
- Build a GUI executable with `--subsystem windows` for release and keep `console` for tests and headless RPC.
- Pass invalid flag values such as `--link-lib "kernel32&calc"` and read the `E0604` diagnostic.

## Driving it with loom_desktop_verify

Preconditions:

- `loomc doctor --json` reports `"milestone": "m5"` and a working C11 compiler and linker.
- For `--link-lib` and `--lib-dir`, the case builds a tiny static library from C inside the run scratch directory with the host compiler, so no system library version is assumed.
- For the non-Windows subsystem gate, the host must be Linux or WSL; on Windows that case records `SKIPPED_ENV`.

- **FFI with f64 and RawPtr.** Case `m5_ffi_f64_rawptr` compiles a C helper exporting `double loom_m5_scale(double value, void *handle)` and `void *loom_m5_make(int n)` with `--link-c`, links through the built executable, prints the result and `raw_is_null` checks, and runs it. Exit code is `0` and stdout matches the expected numbers and booleans.
- **Link library and directories.** Case `m5_link_lib_and_dirs` builds a static archive in scratch, writes an `include` header included by a `--link-c` source, and builds with `--include-dir <inc> --lib-dir <libdir> --link-lib loom_m5_helper`. Build and run exit `0` and the call returns the library value.
- **Metacharacter rejection.** Case `m5_link_reject_metachar_e0604` runs `loomc build` with `--link-lib "kernel32&calc"`, with a leading-dash value `--link-lib "-lfoo"`, and with `--lib-dir "C:/tmp&rem"`. Each exits `1`, JSON diagnostics contain `E0604`, and no output binary is created.
- **Subsystem selection.** Case `m5_subsystem_console_and_windows` (Windows only; records `SKIPPED_ENV` on Linux/WSL) builds the same program twice with `--subsystem console` and `--subsystem windows`. Both builds exit `0`; the console executable runs and prints stdout, and the runner parses the PE optional header of both binaries asserting `Subsystem == 2` (WINDOWS_GUI) for `--subsystem windows` and `== 3` (WINDOWS_CUI) for `--subsystem console`.
- **Non-Windows rejection.** Case `m5_subsystem_reject_nonwindows_e0604` (Linux/WSL only; records `SKIPPED_ENV` on Windows) runs `loomc build --subsystem windows` and expects exit `1` with `E0604`.
- **Feature driver.** Run `python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py run-feature ffi-linker-and-subsystem --run-id <run-id>`. On either Windows or Linux/WSL, four cases record `PASS` plus one symmetric platform-gated `SKIPPED_ENV`; at `m4` all five record `UNMET_PRECONDITION` and the command exits `1`.

## Gotchas

- `--link-lib` takes a bare library name. Passing `foo.lib` is normalized, but passing `-lfoo`, `/DEFAULTLIB:foo`, or a path is `E0604`, not a linker error.
- MSVC needs `/ENTRY:mainCRTStartup` with `/SUBSYSTEM:WINDOWS` because Loom emits `int main(int argc, char **argv)`. Dropping that linker flag makes the windows subsystem build fail with an unresolved WinMain error.
- A windows subsystem executable has no attached console; stdout may be discarded. Assert stdout only on the console build and verify subsystem with the PE header on the windows build.
- `loomc` must spawn `cl.exe` and `link.exe` directly with an argv list. If a change reintroduces `cmd /C` around user flags, a value like `foo&calc` executes a second command even when the Loom diagnostic would have rejected it later. Reject before spawning.
- `RawPtr` cannot be cast from `int` or dereferenced in Loom. Tests that need a pointer must obtain it from an extern C return value.
- `extern "C"` `String` parameters are borrowed `const char *`. Returning `String` by value is `E0604`; the error is a Loom diagnostic exit `1`, not a C compiler error.
- On WSL, `--subsystem console` is accepted as a no-op and the built binary is an ELF executable. Do not look for a PE header there.

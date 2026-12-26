# Loom Agent Guidelines

## Canonical sources

- Language, CLI, and diagnostic contract: `docs/SPEC.md`
- Verification skill and feature map: `.cursor/skills/verify-loom/SKILL.md`
- Error code registry: `.cursor/skills/verify-loom/references/error-codes.md`
- M5 desktop design and verification skill: `docs/M5_DESKTOP_DESIGN.md`, `.cursor/skills/verify-loom-desktop/SKILL.md`

## Mandatory verification rule

Before reporting any compiler change as complete, read `.cursor/skills/verify-loom/SKILL.md` and run the verification suite via `python .cursor/skills/verify-loom/scripts/loom_verify.py`. For M5 desktop, module, stdlib, FFI, or WebView2 runtime changes, also read `.cursor/skills/verify-loom-desktop/SKILL.md` and run `python .cursor/skills/verify-loom-desktop/scripts/loom_desktop_verify.py`. Never mark an unimplemented milestone or a skipped sanitizer/environment check as passed.

## Toolchain notes (Windows)

- If `rustc` reports no configured default toolchain, check whether `RUSTUP_HOME` and `CARGO_HOME` point to a custom install directory (for example `D:\rust\rustup` and `D:\rust\cargo`).
- `loomc` discovers `clang`, `gcc`, `cc`, `zig cc`, or Visual Studio `cl.exe` (via `vswhere.exe` and `vcvars64.bat`).

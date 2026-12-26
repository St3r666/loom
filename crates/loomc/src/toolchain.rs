use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::desktop::DesktopRuntimes;
use crate::ffi::{LinkOptions, Subsystem};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SanitizeMode {
    None,
    Address,
    Undefined,
    Thread,
    Rtc,
}

impl SanitizeMode {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "none" => Ok(SanitizeMode::None),
            "address" => Ok(SanitizeMode::Address),
            "undefined" => Ok(SanitizeMode::Undefined),
            "thread" => Ok(SanitizeMode::Thread),
            "rtc" => Ok(SanitizeMode::Rtc),
            other => Err(format!(
                "invalid --sanitize value '{}': expected one of none, address, undefined, thread, rtc",
                other
            )),
        }
    }
}

#[derive(Debug, Clone)]
pub enum CCompiler {
    GnuLike {
        program: String,
        extra_prefix: Vec<String>,
        kind: &'static str,
    },
    Msvc {
        vcvars64: PathBuf,
    },
}

impl CCompiler {
    pub fn kind_name(&self) -> &'static str {
        match self {
            CCompiler::GnuLike { kind, .. } => kind,
            CCompiler::Msvc { .. } => "msvc-cl",
        }
    }

    pub fn display_path(&self) -> String {
        match self {
            CCompiler::GnuLike { program, extra_prefix, .. } => {
                if extra_prefix.is_empty() {
                    program.clone()
                } else {
                    format!("{} {}", program, extra_prefix.join(" "))
                }
            }
            CCompiler::Msvc { vcvars64 } => vcvars64.display().to_string(),
        }
    }
}

pub fn discover_c_compiler(override_cc: Option<&str>) -> Option<CCompiler> {
    if let Some(raw) = override_cc {
        return compiler_from_override(raw);
    }
    if let Ok(env_cc) = env::var("LOOM_CC") {
        let trimmed = env_cc.trim();
        if !trimmed.is_empty() {
            return compiler_from_override(trimmed);
        }
    }

    for (cmd, kind) in [("clang", "clang"), ("gcc", "gcc"), ("cc", "cc")] {
        if command_exists(cmd) {
            return Some(CCompiler::GnuLike {
                program: cmd.to_string(),
                extra_prefix: Vec::new(),
                kind,
            });
        }
    }
    if command_exists("zig") {
        return Some(CCompiler::GnuLike {
            program: "zig".to_string(),
            extra_prefix: vec!["cc".to_string()],
            kind: "zig-cc",
        });
    }

    if cfg!(windows) {
        if let Some(vc) = find_msvc_vcvars64() {
            return Some(CCompiler::Msvc { vcvars64: vc });
        }
    }
    None
}

fn compiler_from_override(raw: &str) -> Option<CCompiler> {
    if raw.eq_ignore_ascii_case("zig cc") {
        return Some(CCompiler::GnuLike {
            program: "zig".to_string(),
            extra_prefix: vec!["cc".to_string()],
            kind: "zig-cc",
        });
    }
    let p = Path::new(raw);
    if raw.to_ascii_lowercase().ends_with("vcvars64.bat") && p.is_file() {
        return Some(CCompiler::Msvc {
            vcvars64: p.to_path_buf(),
        });
    }
    let lower = raw.to_ascii_lowercase();
    let kind = if lower.contains("clang") {
        "clang"
    } else if lower.contains("gcc") {
        "gcc"
    } else {
        "cc"
    };
    Some(CCompiler::GnuLike {
        program: raw.to_string(),
        extra_prefix: Vec::new(),
        kind,
    })
}

fn command_exists(cmd: &str) -> bool {
    Command::new(cmd)
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn find_msvc_vcvars64() -> Option<PathBuf> {
    let vswhere = Path::new(r"C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe");
    if vswhere.is_file() {
        if let Ok(output) = Command::new(vswhere)
            .args([
                "-latest",
                "-products",
                "*",
                "-requires",
                "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
                "-property",
                "installationPath",
            ])
            .output()
        {
            if output.status.success() {
                let root = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !root.is_empty() {
                    let cand = PathBuf::from(root).join(r"VC\Auxiliary\Build\vcvars64.bat");
                    if cand.is_file() {
                        return Some(cand);
                    }
                }
            }
        }
    }
    for fallback in [
        r"D:\BuildTools2022\VC\Auxiliary\Build\vcvars64.bat",
        r"C:\Program Files\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat",
        r"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat",
    ] {
        let p = PathBuf::from(fallback);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

pub fn find_runtime_dir() -> Result<PathBuf, String> {
    let is_runtime = |p: &Path| {
        p.join("loom_webview_common.c").is_file() && p.join("loom_webview_common.h").is_file()
    };
    if let Ok(raw) = env::var("LOOM_RUNTIME_DIR") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if is_runtime(&p) {
                return Ok(p);
            }
            return Err(format!(
                "LOOM_RUNTIME_DIR '{}' does not contain loom_webview_common.c/.h",
                trimmed
            ));
        }
    }
    if let Ok(exe) = env::current_exe() {
        let mut cur = exe.parent().map(|p| p.to_path_buf());
        while let Some(dir) = cur {
            let cand = dir.join("runtime");
            if is_runtime(&cand) {
                return Ok(cand);
            }
            cur = dir.parent().map(|p| p.to_path_buf());
        }
    }
    let rel = PathBuf::from("runtime");
    if is_runtime(&rel) {
        return Ok(rel);
    }
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("runtime");
    if is_runtime(&manifest) {
        return Ok(manifest);
    }
    Err(
        "could not locate Loom runtime directory (set LOOM_RUNTIME_DIR or run from the repository)"
            .to_string(),
    )
}

#[derive(Debug, Clone)]
pub struct DesktopCfg {
    pub include_dir: PathBuf,
    pub c_sources: Vec<PathBuf>,
    pub defines: Vec<String>,
    pub libs: Vec<String>,
    pub loader_dll: Option<PathBuf>,
}

pub fn desktop_build_cfg(runtimes: &DesktopRuntimes) -> Result<Option<DesktopCfg>, String> {
    if !runtimes.any() {
        return Ok(None);
    }
    if runtimes.webview2 && !cfg!(windows) {
        return Err("--runtime webview2 is only supported on Windows hosts".to_string());
    }
    let dir = find_runtime_dir()?;
    let mut c_sources = vec![dir.join("loom_webview_common.c")];
    let mut defines: Vec<String> = Vec::new();
    let mut libs: Vec<String> = Vec::new();
    if runtimes.webview2 {
        c_sources.push(dir.join("loom_webview_win32.c"));
        defines.push("LOOM_HAS_WEBVIEW2=1".to_string());
        libs.extend(
            ["user32", "ole32", "shell32", "advapi32"]
                .iter()
                .map(|s| s.to_string()),
        );
    }
    if runtimes.headless_rpc {
        c_sources.push(dir.join("loom_webview_headless.c"));
        defines.push("LOOM_HAS_HEADLESS_RPC=1".to_string());
        if cfg!(windows) {
            libs.push("ws2_32".to_string());
        }
    }
    if cfg!(windows) && runtimes.any() {
        libs.push("bcrypt".to_string());
    }
    let mut seen = std::collections::BTreeSet::new();
    libs.retain(|l| seen.insert(l.clone()));
    for s in &c_sources {
        if !s.is_file() {
            return Err(format!(
                "Loom desktop runtime source not found: {}",
                s.display()
            ));
        }
    }
    let loader_dll = if runtimes.webview2 && cfg!(windows) {
        let dll = dir
            .join("third_party")
            .join("webview2")
            .join("WebView2Loader.dll");
        if !dll.is_file() {
            return Err(format!(
                "WebView2Loader.dll not found in runtime directory: {}",
                dll.display()
            ));
        }
        Some(dll)
    } else {
        None
    };
    Ok(Some(DesktopCfg {
        include_dir: dir,
        c_sources,
        defines,
        libs,
        loader_dll,
    }))
}

fn copy_loader_dll(desktop: Option<&DesktopCfg>, out_bin: &Path) -> Result<(), String> {
    let Some(dll) = desktop.and_then(|d| d.loader_dll.as_ref()) else {
        return Ok(());
    };
    let Some(parent) = out_bin.parent() else {
        return Ok(());
    };
    let dst = parent.join("WebView2Loader.dll");
    fs::copy(dll, &dst).map_err(|e| {
        format!(
            "failed to copy WebView2Loader.dll to '{}': {}",
            dst.display(),
            e
        )
    })?;
    Ok(())
}

pub fn compile_c11(
    cc: &CCompiler,
    c_path: &Path,
    extra_c: &[PathBuf],
    out_bin: &Path,
    scratch_dir: &Path,
    sanitize: SanitizeMode,
    link: &LinkOptions,
    desktop: Option<&DesktopCfg>,
) -> Result<(), String> {
    match cc {
        CCompiler::GnuLike {
            program,
            extra_prefix,
            ..
        } => {
            if link.subsystem == Subsystem::Windows {
                return Err("--subsystem windows is only supported with MSVC cl.exe".to_string());
            }
            let mut cmd = Command::new(program);
            cmd.args(extra_prefix);
            cmd.args(["-std=c11", "-Wall", "-Wextra", "-Werror", "-pedantic-errors"]);
            match sanitize {
                SanitizeMode::None => {}
                SanitizeMode::Address => {
                    cmd.args(["-fsanitize=address", "-fno-omit-frame-pointer", "-g"]);
                }
                SanitizeMode::Undefined => {
                    cmd.args(["-fsanitize=undefined", "-fno-sanitize-recover=all", "-g"]);
                }
                SanitizeMode::Thread => {
                    cmd.args(["-fsanitize=thread", "-g"]);
                }
                SanitizeMode::Rtc => {
                    return Err("sanitizer mode 'rtc' is MSVC-only and unsupported by this C compiler".to_string());
                }
            }
            if cfg!(unix) {
                cmd.arg("-pthread");
            }
            if let Some(d) = desktop {
                for def in &d.defines {
                    cmd.arg(format!("-D{}", def));
                }
                cmd.arg(format!("-I{}", d.include_dir.display()));
            }
            for dir in &link.include_dirs {
                cmd.arg(format!("-I{}", dir));
            }
            cmd.arg(c_path);
            for extra in extra_c {
                cmd.arg(extra);
            }
            if let Some(d) = desktop {
                for extra in &d.c_sources {
                    cmd.arg(extra);
                }
            }
            for dir in &link.lib_dirs {
                cmd.arg(format!("-L{}", dir));
            }
            for lib in &link.link_libs {
                cmd.arg(LinkOptions::gnu_lib_arg(lib));
            }
            if let Some(d) = desktop {
                for lib in &d.libs {
                    cmd.arg(LinkOptions::gnu_lib_arg(lib));
                }
            }
            cmd.arg("-o").arg(out_bin);
            let output = cmd
                .output()
                .map_err(|e| format!("failed to invoke C compiler '{}': {}", program, e))?;
            if output.status.success() {
                copy_loader_dll(desktop, out_bin)?;
                Ok(())
            } else {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let stdout = String::from_utf8_lossy(&output.stdout);
                Err(format!(
                    "C11 compilation failed (exit {:?}): {}{}",
                    output.status.code(),
                    stdout.trim(),
                    stderr.trim()
                ))
            }
        }
        CCompiler::Msvc { vcvars64 } => {
            let obj_dir = scratch_dir.join("loom_obj");
            if let Err(e) = fs::create_dir_all(&obj_dir) {
                return Err(format!("failed to create MSVC object dir: {}", e));
            }
            let mut args: Vec<String> = vec![
                "/nologo".to_string(),
                "/std:c11".to_string(),
                "/W4".to_string(),
                "/WX".to_string(),
            ];
            match sanitize {
                SanitizeMode::None => args.push("/O2".to_string()),
                SanitizeMode::Address => {
                    args.push("/Od".to_string());
                    args.push("/Zi".to_string());
                    args.push("/fsanitize=address".to_string());
                }
                SanitizeMode::Rtc => {
                    args.push("/Od".to_string());
                    args.push("/RTC1".to_string());
                }
                SanitizeMode::Undefined => {
                    return Err("sanitizer mode 'undefined' (UBSan) is not supported by MSVC cl.exe".to_string());
                }
                SanitizeMode::Thread => {
                    return Err("sanitizer mode 'thread' (TSan) is not supported by MSVC cl.exe".to_string());
                }
            }
            args.push(format!("/Fe:{}", out_bin.display()));
            args.push(format!("/Fo:{}\\", obj_dir.display()));
            if let Some(d) = desktop {
                for def in &d.defines {
                    args.push(format!("/D{}", def));
                }
                args.push(format!("/I{}", d.include_dir.display()));
            }
            for dir in &link.include_dirs {
                args.push(format!("/I{}", dir));
            }
            args.push(c_path.display().to_string());
            for extra in extra_c {
                args.push(extra.display().to_string());
            }
            if let Some(d) = desktop {
                for extra in &d.c_sources {
                    args.push(extra.display().to_string());
                }
            }
            args.push("/link".to_string());
            for dir in &link.lib_dirs {
                args.push(format!("/LIBPATH:{}", dir));
            }
            match link.subsystem {
                Subsystem::Console => args.push("/SUBSYSTEM:CONSOLE".to_string()),
                Subsystem::Windows => {
                    args.push("/SUBSYSTEM:WINDOWS".to_string());
                    args.push("/ENTRY:mainCRTStartup".to_string());
                }
            }
            for lib in &link.link_libs {
                args.push(LinkOptions::msvc_lib_arg(lib));
            }
            if let Some(d) = desktop {
                for lib in &d.libs {
                    args.push(LinkOptions::msvc_lib_arg(lib));
                }
            }

            // Fixed env-capture script: no user-controlled linker values touch cmd.exe.
            let env_bat = scratch_dir.join("loom_msvc_env.bat");
            let bat_content = format!("@call \"{}\" >nul && set\r\n", vcvars64.display());
            fs::write(&env_bat, bat_content)
                .map_err(|e| format!("failed to write MSVC env capture script: {}", e))?;
            let env_out = Command::new("cmd")
                .arg("/C")
                .arg(&env_bat)
                .current_dir(scratch_dir)
                .output()
                .map_err(|e| format!("failed to capture MSVC environment: {}", e))?;
            if !env_out.status.success() {
                let stderr = String::from_utf8_lossy(&env_out.stderr);
                return Err(format!(
                    "MSVC environment setup failed (exit {:?}): {}",
                    env_out.status.code(),
                    stderr.trim()
                ));
            }
            let env_text = String::from_utf8_lossy(&env_out.stdout);
            let mut vc_env: Vec<(String, String)> = Vec::new();
            for line in env_text.lines() {
                if let Some((k, v)) = line.split_once('=') {
                    if !k.is_empty() {
                        vc_env.push((k.to_string(), v.to_string()));
                    }
                }
            }
            let cl_program = find_cl_in_env(&vc_env).unwrap_or_else(|| "cl.exe".to_string());
            let mut cmd = Command::new(&cl_program);
            cmd.envs(vc_env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
            cmd.args(&args);
            let output = cmd
                .output()
                .map_err(|e| format!("failed to invoke MSVC cl.exe directly: {}", e))?;
            if output.status.success() {
                copy_loader_dll(desktop, out_bin)?;
                Ok(())
            } else {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let stdout = String::from_utf8_lossy(&output.stdout);
                Err(format!(
                    "MSVC C11 compilation failed (exit {:?}):\n{}\n{}",
                    output.status.code(),
                    stdout.trim(),
                    stderr.trim()
                ))
            }
        }
    }
}

fn find_cl_in_env(vc_env: &[(String, String)]) -> Option<String> {
    let path_val = vc_env
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
        .map(|(_, v)| v.as_str())?;
    for entry in path_val.split(';') {
        let trimmed = entry.trim().trim_matches('"');
        if trimmed.is_empty() {
            continue;
        }
        let cand = Path::new(trimmed).join("cl.exe");
        if cand.is_file() {
            return Some(cand.display().to_string());
        }
    }
    None
}

pub fn make_scratch_dir(prefix: &str) -> Result<PathBuf, String> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    let dir = env::temp_dir().join(format!("loom_{}_{}_{}", prefix, pid, nanos));
    fs::create_dir_all(&dir).map_err(|e| format!("failed to create scratch dir: {}", e))?;
    Ok(dir)
}

#[derive(Debug, Clone)]
pub struct SanitizerProbes {
    pub c11_strict: bool,
    pub address: bool,
    pub undefined: bool,
    pub thread: bool,
    pub rtc: bool,
}

pub fn probe_capabilities(cc: &CCompiler) -> SanitizerProbes {
    let probe_src = "#include <stdint.h>\n#include <stdio.h>\nint main(void) { int64_t x = 1; printf(\"%lld\\n\", (long long)x); return 0; }\n";
    let run_probe = |mode: SanitizeMode| -> bool {
        let Ok(dir) = make_scratch_dir("probe") else {
            return false;
        };
        let c_file = dir.join("probe.c");
        let bin_name = if cfg!(windows) { "probe.exe" } else { "probe" };
        let bin_file = dir.join(bin_name);
        let ok = fs::write(&c_file, probe_src).is_ok()
            && compile_c11(
                cc,
                &c_file,
                &[],
                &bin_file,
                &dir,
                mode,
                &LinkOptions::default(),
                None,
            )
            .is_ok()
            && Command::new(&bin_file)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
        let _ = fs::remove_dir_all(&dir);
        ok
    };

    let c11_strict = run_probe(SanitizeMode::None);
    if !c11_strict {
        return SanitizerProbes {
            c11_strict: false,
            address: false,
            undefined: false,
            thread: false,
            rtc: false,
        };
    }

    SanitizerProbes {
        c11_strict: true,
        address: run_probe(SanitizeMode::Address),
        undefined: run_probe(SanitizeMode::Undefined),
        thread: run_probe(SanitizeMode::Thread),
        rtc: run_probe(SanitizeMode::Rtc),
    }
}

mod specialize;
mod ast;
#[allow(dead_code)]
mod data_m5_spec;
mod desktop;
mod ffi;
#[allow(dead_code)]
mod stdlib_m5_spec;
mod checker;
mod codegen;
mod concurrency;
mod fmt;
mod lexer;
mod modules;
mod parser;
mod stdlib;
mod test_runner;
mod toolchain;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use ast::{diagnostics_to_json, json_escape, Diagnostic};
use ffi::Subsystem;
use toolchain::{compile_c11, discover_c_compiler, make_scratch_dir, probe_capabilities, CCompiler, SanitizeMode};

const VERSION: &str = "1.1.0-m5";
const GIT_REV: &str = env!("LOOM_GIT_REV");
const SRC_FINGERPRINT: &str = env!("LOOM_SRC_FINGERPRINT");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Text,
    Json,
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        print_usage();
        return ExitCode::from(2);
    }

    match args[0].as_str() {
        "--version" | "-V" | "version" => {
            let short_fp = &SRC_FINGERPRINT[..SRC_FINGERPRINT.len().min(16)];
            println!("loomc {} (rev {}, fp {})", VERSION, GIT_REV, short_fp);
            ExitCode::SUCCESS
        }
        "--help" | "-h" | "help" => {
            print_usage();
            ExitCode::SUCCESS
        }
        "doctor" => cmd_doctor(&args[1..]),
        "check" => cmd_check(&args[1..]),
        "emit-c" => cmd_emit_c(&args[1..]),
        "build" => cmd_build(&args[1..]),
        "run" => cmd_run(&args[1..]),
        "fmt" => fmt::cmd_fmt(&args[1..]),
        "test" => {
            let exe = env::current_exe().unwrap_or_else(|_| PathBuf::from("loomc"));
            test_runner::cmd_test(&args[1..], &exe)
        }
        other => {
            eprintln!("error: unknown command '{}'\n", other);
            print_usage();
            ExitCode::from(2)
        }
    }
}

fn print_usage() {
    eprintln!(
        "Usage: loomc <command> [options]\n\
         \n\
         Commands:\n\
           --version                                        Print compiler version\n\
           doctor [--json] [--cc <path>]                    Inspect compiler and C11 toolchain\n\
           check [--format text|json] [--runtime <name>] <file.lm>  Parse, typecheck, and verify MVS safety\n\
           emit-c [--format text|json] [--runtime <name>] <file.lm> [-o out.c] Emit deterministic C11\n\
           build [options] [--runtime <name>] <file.lm> -o <out_bin>  Compile .lm to a native executable\n\
           run [options] [--runtime <name>] <file.lm> [-- <args...>]  Compile and run in a disposable temp dir\n\
           fmt [--check] <path...>                          Format .lm source files in place or check\n\
           test [--format text|json] <path...>              Run test blocks in .lm files"
    );
}

fn parse_runtime_flag(
    args: &[String],
    i: usize,
    runtimes: &mut desktop::DesktopRuntimes,
) -> Result<usize, ExitCode> {
    if i + 1 >= args.len() {
        eprintln!("error: --runtime requires 'webview2' or 'headless-rpc'");
        return Err(ExitCode::from(2));
    }
    match desktop::DesktopRuntime::parse(&args[i + 1]) {
        Ok(r) => {
            runtimes.add(r);
            Ok(i + 2)
        }
        Err(e) => {
            eprintln!("error: {}", e);
            Err(ExitCode::from(2))
        }
    }
}

fn cmd_doctor(args: &[String]) -> ExitCode {
    let mut json = false;
    let mut cc_override: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => {
                json = true;
                i += 1;
            }
            "--cc" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --cc requires a path");
                    return ExitCode::from(2);
                }
                cc_override = Some(args[i + 1].clone());
                i += 2;
            }
            other => {
                eprintln!("error: unexpected flag '{}' for doctor", other);
                return ExitCode::from(2);
            }
        }
    }

    let exe = env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "loomc".to_string());
    let cc = discover_c_compiler(cc_override.as_deref());

    let (healthy, cc_kind, cc_path, probes) = match &cc {
        Some(c) => {
            let p = probe_capabilities(c);
            (p.c11_strict, c.kind_name(), c.display_path(), p)
        }
        None => (
            false,
            "none",
            String::new(),
            toolchain::SanitizerProbes {
                c11_strict: false,
                address: false,
                undefined: false,
                thread: false,
                rtc: false,
            },
        ),
    };

    if json {
        println!(
            "{{\"version\":\"{}\",\"git_rev\":\"{}\",\"source_fingerprint\":\"{}\",\"milestone\":\"m5\",\"loomc_exe\":\"{}\",\"ok\":{},\"c_compiler\":{{\"found\":{},\"kind\":\"{}\",\"path\":\"{}\",\"c11_strict\":{}}},\"sanitizers\":{{\"address\":{},\"undefined\":{},\"thread\":{},\"rtc\":{}}}}}",
            json_escape(VERSION),
            json_escape(GIT_REV),
            json_escape(SRC_FINGERPRINT),
            json_escape(&exe),
            healthy,
            cc.is_some(),
            json_escape(cc_kind),
            json_escape(&cc_path),
            probes.c11_strict,
            probes.address,
            probes.undefined,
            probes.thread,
            probes.rtc
        );
    } else {
        let short_fp = &SRC_FINGERPRINT[..SRC_FINGERPRINT.len().min(16)];
        println!("loomc: {} (rev {}, fp {}, exe={})", VERSION, GIT_REV, short_fp, exe);
        println!(
            "c_compiler: {} ({}) c11_strict={}",
            cc_kind,
            if cc_path.is_empty() { "not found" } else { &cc_path },
            probes.c11_strict
        );
        println!(
            "sanitizers: address={} undefined={} thread={} rtc={}",
            probes.address, probes.undefined, probes.thread, probes.rtc
        );
        println!("status: {}", if healthy { "ok" } else { "degraded" });
    }

    if healthy {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}

fn absolute_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

#[derive(Clone, Default)]
struct CompileContext {
    project_root: Option<PathBuf>,
    relative_base: Option<PathBuf>,
    resolve_directory: bool,
}

fn resolve_input_path(
    input: &Path,
    cwd: &Path,
) -> Result<Result<PathBuf, Vec<Diagnostic>>, (ExitCode, String)> {
    let abs = if input.is_absolute() {
        input.to_path_buf()
    } else {
        cwd.join(input)
    };
    let meta = match fs::metadata(&abs) {
        Ok(m) => m,
        Err(e) => {
            return Err((
                ExitCode::from(2),
                format!("error: failed to read '{}': {}", input.display(), e),
            ));
        }
    };
    if meta.is_file() {
        return Ok(Ok(abs));
    }
    if !meta.is_dir() {
        let d = Diagnostic::new(
            "E0603",
            format!("'{}' is neither a .lm file nor a project directory", input.display()),
            modules::display_rel(&abs, cwd),
            ast::Span { line: 1, col: 1 },
        );
        return Ok(Err(vec![d]));
    }
    let main_path = abs.join("main.lm");
    if main_path.is_file() {
        return Ok(Ok(main_path));
    }
    let mut root_files: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = fs::read_dir(&abs) {
        for ent in entries.flatten() {
            let p = ent.path();
            if p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("lm") {
                root_files.push(p);
            }
        }
    }
    if root_files.len() == 1 {
        return Ok(Ok(root_files.remove(0)));
    }
    let message = if root_files.is_empty() {
        format!(
            "directory '{}' has no main.lm and no root .lm module",
            input.display()
        )
    } else {
        format!(
            "directory '{}' has no main.lm and multiple root .lm modules",
            input.display()
        )
    };
    let d = Diagnostic::new(
        "E0603",
        message,
        modules::display_rel(&abs, cwd),
        ast::Span { line: 1, col: 1 },
    );
    Ok(Err(vec![d]))
}

fn compile_source_ctx(
    file_path: &Path,
    ctx: &CompileContext,
    runtimes: &desktop::DesktopRuntimes,
) -> Result<(String, Vec<Diagnostic>), (ExitCode, String)> {
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let resolved = if ctx.resolve_directory {
        match resolve_input_path(file_path, &cwd)? {
            Ok(p) => p,
            Err(diags) => return Ok((String::new(), diags)),
        }
    } else if file_path.is_absolute() {
        file_path.to_path_buf()
    } else {
        cwd.join(file_path)
    };
    let display_name = modules::display_rel(&resolved, &cwd);
    if let Some(d) = desktop::unsupported_target_diag(runtimes, &display_name) {
        return Ok((String::new(), vec![d]));
    }
    let project_root = match &ctx.project_root {
        Some(p) => p.clone(),
        None => match fs::canonicalize(&resolved) {
            Ok(p) => p
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| cwd.clone()),
            Err(e) => {
                return Err((
                    ExitCode::from(2),
                    format!("error: failed to read '{}': {}", file_path.display(), e),
                ));
            }
        },
    };
    let opts = modules::ResolveOptions {
        project_root: &project_root,
        root_relative_base: ctx.relative_base.as_deref(),
    };
    let loaded = match modules::load_project(&resolved, &cwd, opts) {
        Ok(l) => l,
        Err(modules::LoadFailure::Cli(msg)) => return Err((ExitCode::from(2), msg)),
        Err(modules::LoadFailure::Diagnostics(diags)) => {
            return Ok((String::new(), diags));
        }
    };
    let root_file = loaded
        .modules
        .get(loaded.root_id)
        .map(|m| m.display.clone())
        .unwrap_or_else(|| display_name.clone());
    let merged = match modules::merge(&loaded) {
        Ok(p) => p,
        Err(diags) => return Ok((String::new(), diags)),
    };
    let program = match specialize::lower(merged, &root_file) {
        Ok(p) => p,
        Err(diags) => return Ok((String::new(), diags)),
    };
    if let Some(d) = desktop::missing_runtime_diag(&program, runtimes) {
        return Ok((String::new(), vec![d]));
    }
    let info = match checker::check(&program, &root_file) {
        Ok(s) => s,
        Err(diags) => return Ok((String::new(), diags)),
    };
    let c_code = codegen::emit_c11(&program, &info);
    Ok((c_code, Vec::new()))
}

fn compile_source(
    file_path: &Path,
    runtimes: &desktop::DesktopRuntimes,
) -> Result<(String, Vec<Diagnostic>), (ExitCode, String)> {
    let ctx = CompileContext {
        resolve_directory: true,
        ..CompileContext::default()
    };
    compile_source_ctx(file_path, &ctx, runtimes)
}

fn emit_diagnostics(diags: &[Diagnostic], format: OutputFormat) {
    match format {
        OutputFormat::Text => {
            for d in diags {
                eprintln!("{}", d.format_text());
            }
        }
        OutputFormat::Json => {
            println!("{}", diagnostics_to_json(diags));
        }
    }
}

fn parse_format_flag(val: &str) -> Result<OutputFormat, String> {
    match val {
        "text" => Ok(OutputFormat::Text),
        "json" => Ok(OutputFormat::Json),
        other => Err(format!("invalid --format '{}': expected 'text' or 'json'", other)),
    }
}

fn cmd_check(args: &[String]) -> ExitCode {
    let mut format = OutputFormat::Text;
    let mut file: Option<PathBuf> = None;
    let mut runtimes = desktop::DesktopRuntimes::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--runtime" => match parse_runtime_flag(args, i, &mut runtimes) {
                Ok(next) => i = next,
                Err(code) => return code,
            },
            "--format" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --format requires 'text' or 'json'");
                    return ExitCode::from(2);
                }
                match parse_format_flag(&args[i + 1]) {
                    Ok(f) => format = f,
                    Err(e) => {
                        eprintln!("error: {}", e);
                        return ExitCode::from(2);
                    }
                }
                i += 2;
            }
            arg if arg.starts_with('-') => {
                eprintln!("error: unknown option '{}' for check", arg);
                return ExitCode::from(2);
            }
            arg => {
                if file.is_some() {
                    eprintln!("error: unexpected extra argument '{}'", arg);
                    return ExitCode::from(2);
                }
                file = Some(PathBuf::from(arg));
                i += 1;
            }
        }
    }
    let Some(file_path) = file else {
        eprintln!("error: check requires a <file.lm> path");
        return ExitCode::from(2);
    };

    match compile_source(&file_path, &runtimes) {
        Err((code, msg)) => {
            eprintln!("{}", msg);
            code
        }
        Ok((_, diags)) => {
            if diags.is_empty() {
                if format == OutputFormat::Json {
                    println!("{{\"ok\":true,\"diagnostics\":[]}}");
                }
                ExitCode::SUCCESS
            } else {
                emit_diagnostics(&diags, format);
                ExitCode::from(1)
            }
        }
    }
}

fn cmd_emit_c(args: &[String]) -> ExitCode {
    let mut format = OutputFormat::Text;
    let mut file: Option<PathBuf> = None;
    let mut out_path: Option<PathBuf> = None;
    let mut runtimes = desktop::DesktopRuntimes::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--runtime" => match parse_runtime_flag(args, i, &mut runtimes) {
                Ok(next) => i = next,
                Err(code) => return code,
            },
            "--format" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --format requires 'text' or 'json'");
                    return ExitCode::from(2);
                }
                match parse_format_flag(&args[i + 1]) {
                    Ok(f) => format = f,
                    Err(e) => {
                        eprintln!("error: {}", e);
                        return ExitCode::from(2);
                    }
                }
                i += 2;
            }
            "-o" => {
                if i + 1 >= args.len() {
                    eprintln!("error: -o requires an output path");
                    return ExitCode::from(2);
                }
                out_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            arg if arg.starts_with('-') => {
                eprintln!("error: unknown option '{}' for emit-c", arg);
                return ExitCode::from(2);
            }
            arg => {
                if file.is_some() {
                    eprintln!("error: unexpected extra argument '{}'", arg);
                    return ExitCode::from(2);
                }
                file = Some(PathBuf::from(arg));
                i += 1;
            }
        }
    }
    let Some(file_path) = file else {
        eprintln!("error: emit-c requires a <file.lm> path");
        return ExitCode::from(2);
    };

    match compile_source(&file_path, &runtimes) {
        Err((code, msg)) => {
            eprintln!("{}", msg);
            code
        }
        Ok((c_code, diags)) => {
            if !diags.is_empty() {
                emit_diagnostics(&diags, format);
                return ExitCode::from(1);
            }
            if let Some(p) = out_path {
                if let Some(parent) = p.parent() {
                    if !parent.as_os_str().is_empty() {
                        if let Err(e) = fs::create_dir_all(parent) {
                            eprintln!("error: failed to create output directory: {}", e);
                            return ExitCode::from(2);
                        }
                    }
                }
                if let Err(e) = fs::write(&p, c_code) {
                    eprintln!("error: failed to write '{}': {}", p.display(), e);
                    return ExitCode::from(2);
                }
            } else {
                print!("{}", c_code);
            }
            ExitCode::SUCCESS
        }
    }
}

fn cmd_build(args: &[String]) -> ExitCode {
    let mut format = OutputFormat::Text;
    let mut file: Option<PathBuf> = None;
    let mut out_bin: Option<PathBuf> = None;
    let mut cc_override: Option<String> = None;
    let mut sanitize = SanitizeMode::None;
    let mut link_c: Vec<PathBuf> = Vec::new();
    let mut link_libs: Vec<String> = Vec::new();
    let mut lib_dirs: Vec<String> = Vec::new();
    let mut include_dirs: Vec<String> = Vec::new();
    let mut subsystem = Subsystem::Console;
    let mut runtimes = desktop::DesktopRuntimes::default();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--runtime" => match parse_runtime_flag(args, i, &mut runtimes) {
                Ok(next) => i = next,
                Err(code) => return code,
            },
            "--format" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --format requires 'text' or 'json'");
                    return ExitCode::from(2);
                }
                match parse_format_flag(&args[i + 1]) {
                    Ok(f) => format = f,
                    Err(e) => {
                        eprintln!("error: {}", e);
                        return ExitCode::from(2);
                    }
                }
                i += 2;
            }
            "-o" => {
                if i + 1 >= args.len() {
                    eprintln!("error: -o requires an output binary path");
                    return ExitCode::from(2);
                }
                out_bin = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--cc" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --cc requires a compiler path");
                    return ExitCode::from(2);
                }
                cc_override = Some(args[i + 1].clone());
                i += 2;
            }
            "--sanitize" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --sanitize requires a mode");
                    return ExitCode::from(2);
                }
                match SanitizeMode::parse(&args[i + 1]) {
                    Ok(m) => sanitize = m,
                    Err(e) => {
                        eprintln!("error: {}", e);
                        return ExitCode::from(2);
                    }
                }
                i += 2;
            }
            "--link-c" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --link-c requires a C source path");
                    return ExitCode::from(2);
                }
                link_c.push(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--link-lib" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --link-lib requires a library name");
                    return ExitCode::from(2);
                }
                link_libs.push(args[i + 1].clone());
                i += 2;
            }
            "--lib-dir" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --lib-dir requires a directory");
                    return ExitCode::from(2);
                }
                lib_dirs.push(args[i + 1].clone());
                i += 2;
            }
            "--include-dir" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --include-dir requires a directory");
                    return ExitCode::from(2);
                }
                include_dirs.push(args[i + 1].clone());
                i += 2;
            }
            "--subsystem" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --subsystem requires 'console' or 'windows'");
                    return ExitCode::from(2);
                }
                match Subsystem::parse(&args[i + 1]) {
                    Ok(s) => subsystem = s,
                    Err(e) => {
                        eprintln!("error: {}", e);
                        return ExitCode::from(2);
                    }
                }
                i += 2;
            }
            arg if arg.starts_with('-') => {
                eprintln!("error: unknown option '{}' for build", arg);
                return ExitCode::from(2);
            }
            arg => {
                if file.is_some() {
                    eprintln!("error: unexpected extra argument '{}'", arg);
                    return ExitCode::from(2);
                }
                file = Some(PathBuf::from(arg));
                i += 1;
            }
        }
    }

    let Some(file_path) = file else {
        eprintln!("error: build requires a <file.lm> path");
        return ExitCode::from(2);
    };
    let Some(out_bin_path) = out_bin else {
        eprintln!("error: build requires -o <out_bin>");
        return ExitCode::from(2);
    };
    let file_display = file_path.display().to_string();
    let link_opts = match ffi::validate_link_options(
        &link_libs,
        &lib_dirs,
        &include_dirs,
        subsystem,
        &file_display,
    ) {
        Ok(o) => o,
        Err(d) => {
            emit_diagnostics(&[d], format);
            return ExitCode::from(1);
        }
    };

    let c_code = match compile_source(&file_path, &runtimes) {
        Err((code, msg)) => {
            eprintln!("{}", msg);
            return code;
        }
        Ok((c, diags)) => {
            if !diags.is_empty() {
                emit_diagnostics(&diags, format);
                return ExitCode::from(1);
            }
            c
        }
    };

    let Some(cc) = discover_c_compiler(cc_override.as_deref()) else {
        eprintln!("error: no supported C11 compiler found (run 'loomc doctor' for details)");
        return ExitCode::from(2);
    };
    if let Err(d) = ffi::validate_subsystem_for_compiler(
        &link_opts,
        matches!(cc, CCompiler::Msvc { .. }),
        &file_display,
    ) {
        emit_diagnostics(&[d], format);
        return ExitCode::from(1);
    }
    let desktop_cfg = match toolchain::desktop_build_cfg(&runtimes) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {}", e);
            return ExitCode::from(2);
        }
    };

    if let Some(parent) = out_bin_path.parent() {
        if !parent.as_os_str().is_empty() {
            if let Err(e) = fs::create_dir_all(parent) {
                eprintln!("error: failed to create output directory: {}", e);
                return ExitCode::from(2);
            }
        }
    }

    let scratch = match make_scratch_dir("build") {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error: {}", e);
            return ExitCode::from(2);
        }
    };
    let c_path = scratch.join("main.c");
    if let Err(e) = fs::write(&c_path, c_code) {
        let _ = fs::remove_dir_all(&scratch);
        eprintln!("error: failed to write temporary C file: {}", e);
        return ExitCode::from(2);
    }

    let out_bin_abs = absolute_path(&out_bin_path);
    let extra_c: Vec<PathBuf> = link_c.iter().map(|p| absolute_path(p)).collect();
    let res = compile_c11(
        &cc,
        &c_path,
        &extra_c,
        &out_bin_abs,
        &scratch,
        sanitize,
        &link_opts,
        desktop_cfg.as_ref(),
    );
    let _ = fs::remove_dir_all(&scratch);
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {}", e);
            ExitCode::from(2)
        }
    }
}

fn cmd_run(args: &[String]) -> ExitCode {
    let mut format = OutputFormat::Text;
    let mut file: Option<PathBuf> = None;
    let mut cc_override: Option<String> = None;
    let mut sanitize = SanitizeMode::None;
    let mut link_c: Vec<PathBuf> = Vec::new();
    let mut link_libs: Vec<String> = Vec::new();
    let mut lib_dirs: Vec<String> = Vec::new();
    let mut include_dirs: Vec<String> = Vec::new();
    let mut subsystem = Subsystem::Console;
    let mut prog_args: Vec<String> = Vec::new();
    let mut hidden_project_root: Option<PathBuf> = None;
    let mut hidden_base_dir: Option<PathBuf> = None;
    let mut runtimes = desktop::DesktopRuntimes::default();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--" => {
                prog_args.extend_from_slice(&args[i + 1..]);
                break;
            }
            "--runtime" => match parse_runtime_flag(args, i, &mut runtimes) {
                Ok(next) => i = next,
                Err(code) => return code,
            },
            "--format" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --format requires 'text' or 'json'");
                    return ExitCode::from(2);
                }
                match parse_format_flag(&args[i + 1]) {
                    Ok(f) => format = f,
                    Err(e) => {
                        eprintln!("error: {}", e);
                        return ExitCode::from(2);
                    }
                }
                i += 2;
            }
            "--cc" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --cc requires a compiler path");
                    return ExitCode::from(2);
                }
                cc_override = Some(args[i + 1].clone());
                i += 2;
            }
            "--sanitize" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --sanitize requires a mode");
                    return ExitCode::from(2);
                }
                match SanitizeMode::parse(&args[i + 1]) {
                    Ok(m) => sanitize = m,
                    Err(e) => {
                        eprintln!("error: {}", e);
                        return ExitCode::from(2);
                    }
                }
                i += 2;
            }
            "--link-c" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --link-c requires a C source path");
                    return ExitCode::from(2);
                }
                link_c.push(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--link-lib" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --link-lib requires a library name");
                    return ExitCode::from(2);
                }
                link_libs.push(args[i + 1].clone());
                i += 2;
            }
            "--lib-dir" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --lib-dir requires a directory");
                    return ExitCode::from(2);
                }
                lib_dirs.push(args[i + 1].clone());
                i += 2;
            }
            "--include-dir" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --include-dir requires a directory");
                    return ExitCode::from(2);
                }
                include_dirs.push(args[i + 1].clone());
                i += 2;
            }
            "--subsystem" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --subsystem requires 'console' or 'windows'");
                    return ExitCode::from(2);
                }
                match Subsystem::parse(&args[i + 1]) {
                    Ok(s) => subsystem = s,
                    Err(e) => {
                        eprintln!("error: {}", e);
                        return ExitCode::from(2);
                    }
                }
                i += 2;
            }
            "--import-project-root" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --import-project-root requires a directory");
                    return ExitCode::from(2);
                }
                hidden_project_root = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--import-base-dir" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --import-base-dir requires a directory");
                    return ExitCode::from(2);
                }
                hidden_base_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            arg if arg.starts_with('-') => {
                eprintln!("error: unknown option '{}' for run", arg);
                return ExitCode::from(2);
            }
            arg => {
                if file.is_some() {
                    eprintln!("error: unexpected extra argument '{}'", arg);
                    return ExitCode::from(2);
                }
                file = Some(PathBuf::from(arg));
                i += 1;
            }
        }
    }

    let Some(file_path) = file else {
        eprintln!("error: run requires a <file.lm> path");
        return ExitCode::from(2);
    };

    let file_display = file_path.display().to_string();
    let link_opts = match ffi::validate_link_options(
        &link_libs,
        &lib_dirs,
        &include_dirs,
        subsystem,
        &file_display,
    ) {
        Ok(o) => o,
        Err(d) => {
            emit_diagnostics(&[d], format);
            return ExitCode::from(1);
        }
    };

    let hidden_mode = hidden_project_root.is_some() || hidden_base_dir.is_some();
    let ctx = CompileContext {
        project_root: hidden_project_root,
        relative_base: hidden_base_dir,
        resolve_directory: !hidden_mode,
    };
    let c_code = match compile_source_ctx(&file_path, &ctx, &runtimes) {
        Err((code, msg)) => {
            eprintln!("{}", msg);
            return code;
        }
        Ok((c, diags)) => {
            if !diags.is_empty() {
                emit_diagnostics(&diags, format);
                return ExitCode::from(1);
            }
            c
        }
    };

    let Some(cc) = discover_c_compiler(cc_override.as_deref()) else {
        eprintln!("error: no supported C11 compiler found (run 'loomc doctor' for details)");
        return ExitCode::from(2);
    };
    if let Err(d) = ffi::validate_subsystem_for_compiler(
        &link_opts,
        matches!(cc, CCompiler::Msvc { .. }),
        &file_display,
    ) {
        emit_diagnostics(&[d], format);
        return ExitCode::from(1);
    }
    let desktop_cfg = match toolchain::desktop_build_cfg(&runtimes) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {}", e);
            return ExitCode::from(2);
        }
    };

    let scratch = match make_scratch_dir("run") {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error: {}", e);
            return ExitCode::from(2);
        }
    };
    let c_path = scratch.join("main.c");
    let bin_name = if cfg!(windows) { "loom_prog.exe" } else { "loom_prog" };
    let bin_path = scratch.join(bin_name);

    if let Err(e) = fs::write(&c_path, c_code) {
        let _ = fs::remove_dir_all(&scratch);
        eprintln!("error: failed to write temporary C file: {}", e);
        return ExitCode::from(2);
    }

    let extra_c: Vec<PathBuf> = link_c.iter().map(|p| absolute_path(p)).collect();
    if let Err(e) = compile_c11(
        &cc,
        &c_path,
        &extra_c,
        &bin_path,
        &scratch,
        sanitize,
        &link_opts,
        desktop_cfg.as_ref(),
    ) {
        let _ = fs::remove_dir_all(&scratch);
        eprintln!("error: {}", e);
        return ExitCode::from(2);
    }

    let status = Command::new(&bin_path).args(&prog_args).status();
    let _ = fs::remove_dir_all(&scratch);

    match status {
        Ok(s) => {
            let code = s.code().unwrap_or(1);
            ExitCode::from((code & 0xff) as u8)
        }
        Err(e) => {
            eprintln!("error: failed to execute compiled binary: {}", e);
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_str(src: &str) -> Result<String, Vec<Diagnostic>> {
        let tokens = lexer::lex(src, "test.lm")?;
        let program = parser::parse(&tokens, "test.lm")?;
        let info = checker::check(&program, "test.lm")?;
        Ok(codegen::emit_c11(&program, &info))
    }

    #[test]
    fn interface_dispatch_and_bounds() {
        let c = check_str(
            r#"interface Counter { fn get(self) -> int; fn add(inout self, delta: int) }
struct Count { n: int }
impl Count {
 fn get(self) -> int { return self.n }
 fn add(inout self, d: int) { self.n = self.n + d }
}
fn read[T: Counter](x: T) -> int { return x.get() }
fn dynread(x: Counter) -> int { return x.get() }
fn bump(x: inout Counter) { x.add(2) print_int(dynread(x)) }
fn main() { var c = Count { n: 40 } print_int(read(c)) bump(inout c) print_int(c.get()) }
"#,
        )
        .unwrap();
        assert!(c.contains("->vtable->m_get"));
        assert!(c.contains("loom_m_Count_get"));
        assert!(!c.contains("malloc("));
    }

    #[test]
    fn interface_errors() {
        let prefix =
            "interface I { fn f(inout self) } struct S { n: int } impl S { fn f(self) {} } ";
        for (src, code) in [
            ("fn use_i(x: I) {} fn main(){use_i(S{n:1})}", "E0303"),
            ("fn g[T:I](x:T) {} fn main(){g(S{n:1})}", "E0303"),
            ("struct Bad { x:I } fn main(){}", "E0203"),
            ("fn leak(x:I)->I{return x} fn main(){}", "E0203"),
            ("fn leak(x:I){let y=x} fn main(){}", "E0203"),
        ] {
            assert_eq!(
                check_str(&format!("{prefix}{src}")).unwrap_err()[0].code,
                code
            );
        }
    }

    #[test]
    fn spawn_rejects_races_and_live_moves() {
        for (src,code) in [
            ("fn main(){var x=1 scope |s|{s.spawn(||{print_int(x)})}}","E0401"),
            ("fn f(x:inout int){scope |s|{s.spawn(||{print_int(x)})}} fn main(){}","E0401"),
            ("fn main(){s.spawn(||{})}","E0401"),
            ("fn main(){let q=chan[BoxInt](1) let b=box_new(2) q.send(move b) print_int(box_get(b))}","E0201"),
            ("fn main(){let q=chan[BoxInt](1) let b=box_new(2) scope |s|{s.spawn(||{print_int(box_get(b))}) q.send(move b)}}","E0202"),
            ("fn main(){let q=chan[int](1) select { q.recv()=>{} default=>{} default=>{} }}","E0302"),
        ] {
            let errors=check_str(src).unwrap_err();
            assert!(errors.iter().any(|e|e.code==code),"{src}: {errors:?}");
        }
    }

    #[test]
    fn concurrency_lowering_is_deterministic() {
        let src = r#"fn main(){
            let q=chan[BoxInt](1)
            scope |s|{
                s.spawn(||{let tx: Sender[BoxInt]=q.sender() tx.send(box_new(12))})
                select { value=q.recv()=>{match value {Some(x)=>{print_int(box_get(x))},None=>{}}} }
                return
            }
        }"#;
        let c = check_str(src).unwrap();
        assert_eq!(c, check_str(src).unwrap());
        assert!(c.contains("loom_join(loom_"));
        assert!(c.contains("loom_take("));
    }

    #[test]
    fn valid_borrow_inout_and_move() {
        let src = r#"
fn read_b(b: BoxInt) -> int {
    return box_get(b)
}
fn add_b(b: inout BoxInt, delta: int) {
    let cur = box_get(b)
    box_set(inout b, cur + delta)
}
fn take_b(b: sink BoxInt) -> int {
    return box_get(b)
}
fn main() -> int {
    var b = box_new(10)
    let x = read_b(b)
    add_b(inout b, 5)
    let y = take_b(move b)
    print_int(x + y)
    return 0
}
"#;
        let c = check_str(src).expect("should compile");
        assert!(c.contains("loom_box_int_drop"));
    }

    #[test]
    fn rejects_use_after_move() {
        let src = r#"
fn consume(b: sink BoxInt) -> int { return box_get(b) }
fn main() -> int {
    let b = box_new(1)
    let a = consume(move b)
    let c = box_get(b)
    return a + c
}
"#;
        let err = check_str(src).unwrap_err();
        assert!(err.iter().any(|d| d.code == "E0201"), "got {:?}", err);
    }

    #[test]
    fn rejects_exclusivity_violation() {
        let src = r#"
fn both(a: inout BoxInt, b: inout BoxInt) {
    box_set(inout a, 1)
    box_set(inout b, 2)
}
fn main() -> int {
    var x = box_new(0)
    both(inout x, inout x)
    return 0
}
"#;
        let err = check_str(src).unwrap_err();
        assert!(err.iter().any(|d| d.code == "E0202"), "got {:?}", err);
    }

    #[test]
    fn rejects_in_and_inout_alias() {
        let src = r#"
fn mix(a: BoxInt, b: inout BoxInt) {
    let v = box_get(a)
    box_set(inout b, v + 1)
}
fn main() -> int {
    var x = box_new(1)
    mix(x, inout x)
    return 0
}
"#;
        let err = check_str(src).unwrap_err();
        assert!(err.iter().any(|d| d.code == "E0202"), "got {:?}", err);
    }

    #[test]
    fn rejects_immutable_inout() {
        let src = r#"
fn main() -> int {
    let x = box_new(1)
    box_set(inout x, 2)
    return 0
}
"#;
        let err = check_str(src).unwrap_err();
        assert!(err.iter().any(|d| d.code == "E0205"), "got {:?}", err);
    }

    #[test]
    fn rejects_missing_move_marker() {
        let src = r#"
fn take(b: sink BoxInt) -> int { return box_get(b) }
fn main() -> int {
    let x = box_new(1)
    return take(x)
}
"#;
        let err = check_str(src).unwrap_err();
        assert!(err.iter().any(|d| d.code == "E0206"), "got {:?}", err);
    }

    #[test]
    fn match_checks_all_edges() {
        let src = "enum E { A, B } fn pick(e: E) -> int {
            match e { A => { return 1 }, B => { return 2 } }
        } fn main() { print_int(pick(E.A)) }";
        let c = check_str(src).unwrap();
        assert!(c.contains("union {"));
        let terminal = check_str(&src.replace("match e", "return match e")).unwrap();
        assert!(!terminal.contains("= ;"));
        for (arms, code) in [
            ("A => {}", "E0301"),
            ("A => {}, A => {}", "E0302"),
            ("_ => {}, B => {}", "E0302"),
            ("A => 1, B => false", "E0101"),
        ] {
            let src = format!("enum E {{ A, B }} fn main() {{ let x: int = match E.A {{ {arms} }} }}");
            assert!(check_str(&src).unwrap_err().iter().any(|d| d.code == code));
        }
    }

    #[test]
    fn owned_match_merges_outer_moves() {
        let src = "fn main() {
            let a = box_new(5)
            match Some(true) { Some(v) => { let b = a }, None => {} }
            print_int(box_get(a))
        }";
        assert!(check_str(src).unwrap_err().iter().any(|d| d.code == "E0201"));
    }

    #[test]
    fn propagation_checks_deferred_reads() {
        let src = "fn f() -> Option[int] {
            let a = box_new(5)
            defer print_int(box_get(a))
            let b = a
            let v: Option[int] = None
            let x = v?
            return Some(x)
        } fn main() {}";
        assert!(check_str(src).unwrap_err().iter().any(|d| d.code == "E0201"));
    }

    #[test]
    fn monomorphization_is_deterministic_and_reuses_instances() {
        let src = "fn id[T](x: T) -> T { return x }
            fn main() { if id(true) { print_int(id[int](id(5))) } }";
        let c = check_str(src).unwrap();
        assert_eq!(c, check_str(src).unwrap());
        for name in ["LoomGen2_id_3_int", "LoomGen2_id_4_bool"] {
            assert_eq!(c.matches(&format!("loom_fn_{name}(")).count(),
                       if name.ends_with("int") { 4 } else { 3 });
        }
    }

    #[test]
    fn owned_generic_result_changes_success_type() {
        let src = "fn take[T](x: sink T) -> T { return x }
            fn f(x: sink Result[BoxInt, String]) -> Result[int, String] {
                let b = x?
                return Ok(box_get(b))
            }
            fn main() { let r = f(take[Result[BoxInt, String]](Ok(box_new(7)))) }";
        let c = check_str(src).unwrap();
        assert!(c.contains("switch (v->f_tag)"));
    }

    #[test]
    fn match_argument_respects_lexical_exclusivity() {
        let src = "fn pair(x: inout int, y: int) {}
            fn main() {
                var x = 0
                pair(inout x, match Some(1) { Some(x) => x, None => 0 })
            }";
        check_str(src).unwrap();
        let conflict = src.replace("Some(x) => x", "Some(y) => { x = 2; y }");
        assert!(check_str(&conflict).unwrap_err().iter().any(|d| d.code == "E0202"));
    }

    #[test]
    fn map_codegen_and_checks() {
        let src = r#"
struct Pair { n: int, label: String }
fn main() {
    var m: Map[String, String] = Map[String, String].new()
    let k = "red".clone()
    let v = "one".clone()
    m.set(move k, move v)
    match m.get("red") { Some(s) => { println(s) } None => {} }
    let had = m.contains("red")
    let gone = m.remove("red")
    let n = m.len()
    let e = m.is_empty()
    var p: Map[int, Pair] = Map[int, Pair].new()
    p.set(1, Pair { n: 2, label: "x".clone() })
    return
}
"#;
        let c = check_str(src).expect("map should compile");
        assert_eq!(c, check_str(src).unwrap());
        assert!(c.contains("loom_hashmap"));
        assert!(c.contains("loom_map_desc_"));
        for (body, code) in [
            ("let m: Map[String, String] = Map[String, String].new() let s = \"a\".clone() let v = \"b\".clone() m.set(move s, v)", "E0206"),
            ("let m: Map[bool, int] = Map[bool, int].new()", "E0101"),
            ("var m: Map[String, String] = Map[String, String].new() let s = \"a\".clone() let v = \"b\".clone() m.set(move s, v)", "E0206"),
            ("struct Big { v: Vec[int] } var m: Map[int, Big] = Map[int, Big].new() let g = m.get(1)", "E0101"),
            ("var m: Map[int, int] = Map[int, int].new() m.bogus()", "E0102"),
        ] {
            let src = if body.starts_with("struct Big") {
                format!("{} fn main() {{ {} }}", &body[..body.find(" var m").unwrap()], &body[body.find(" var m").unwrap() + 1..])
            } else {
                format!("fn main() {{ {} }}", body)
            };
            let errors = check_str(&src).unwrap_err();
            assert!(errors.iter().any(|d| d.code == code), "{src}: {errors:?}");
        }
    }

    #[test]
    fn pool_id_codegen_and_checks() {
        let src = r#"
struct Node { value: int, name: String }
fn main() {
    var p: Pool[int] = Pool[int].new()
    let id: Id[int] = p.insert(5)
    let same = id == id
    let diff = id != id
    let ok = p.set(id, 6)
    let has = p.contains(id)
    match p.get(id) { Some(v) => { print_int(v) } None => {} }
    match p.remove(id) { Some(v) => { print_int(v) } None => {} }
    let n = p.len()
    let e = p.is_empty()
    var q: Pool[Node] = Pool[Node].new()
    let nid: Id[Node] = q.insert(Node { value: 1, name: "a".clone() })
    return
}
"#;
        let c = check_str(src).expect("pool should compile");
        assert_eq!(c, check_str(src).unwrap());
        assert!(c.contains("loom_pool"));
        assert!(c.contains("loom_pool_desc_"));
        assert!(c.contains("f_index") && c.contains("f_gen"));
        for (src, code) in [
            ("fn main() { let p: Pool[int] = Pool[int].new() let i = p.insert(1) }", "E0205"),
            ("fn main() { var p: Pool[String] = Pool[String].new() let s = \"a\".clone() let i = p.insert(s) }", "E0206"),
            ("fn main() { var p: Pool[int] = Pool[int].new() let i = p.insert(1) let x: Id[String] = i }", "E0101"),
            ("fn main() { var p: Map[int, Map[int, int]] = Map[int, Map[int, int]].new() }", "E0101"),
            ("struct Big { v: Vec[int] } fn main() { var p: Pool[Big] = Pool[Big].new() let i: Id[Big] = p.insert(Big { v: Vec[int].new() }) let g = p.get(i) }", "E0101"),
            ("fn main() { var p: Pool[int] = Pool[int].new() let i = p.insert(1) p.nope() }", "E0102"),
        ] {
            let errors = check_str(src).unwrap_err();
            assert!(errors.iter().any(|d| d.code == code), "{src}: {errors:?}");
        }
    }

    #[test]
    fn pool_and_map_clone_structs_with_enum_fields() {
        let src = r#"
struct EdgeNode { label: int, name: String, next: Option[Id[EdgeNode]] }
fn main() {
    var p: Pool[EdgeNode] = Pool[EdgeNode].new()
    let a: Id[EdgeNode] = p.insert(EdgeNode { label: 1, name: "a".clone(), next: None })
    let b: Id[EdgeNode] = p.insert(EdgeNode { label: 2, name: "b".clone(), next: Some(a) })
    match p.get(b) {
        Some(n) => {
            println(n.name)
            match n.next { Some(_) => { print_int(n.label) }, None => {} }
        },
        None => {}
    }
    var m: Map[int, EdgeNode] = Map[int, EdgeNode].new()
    m.set(1, EdgeNode { label: 3, name: "c".clone(), next: Some(a) })
    match m.get(1) {
        Some(n) => { print_int(n.label) },
        None => {}
    }
    return
}
"#;
        let c = check_str(src).expect("enum fields should be cloneable in Pool/Map");
        assert_eq!(c, check_str(src).unwrap());
        assert!(c.contains("loom_clone_s_"));
    }

    #[test]
    fn extern_c_parsing_and_codegen() {
        let src = r#"
extern "C" {
    fn ext_add(a: int, b: int) -> int;
    fn ext_flag(x: bool) -> bool
    fn ext_puts(s: String) -> int
    fn ext_noop(x: int)
}
fn main() {
    let s = "hi".clone()
    let r = ext_add(1, 2)
    let b = ext_flag(true)
    let p = ext_puts(s)
    ext_noop(r)
}
"#;
        let c = check_str(src).expect("extern should compile");
        assert_eq!(c, check_str(src).unwrap());
        assert!(c.contains("extern int64_t ext_add(int64_t, int64_t);"));
        assert!(c.contains("extern bool ext_flag(bool);"));
        assert!(c.contains("extern int64_t ext_puts(const char *);"));
        assert!(c.contains("extern void ext_noop(int64_t);"));
        assert!(c.matches("ext_add(").count() >= 2);
        let libc = check_str("extern \"C\" { fn abs(n: int) -> int }\nfn main() { let x = abs(-5) }").unwrap();
        assert!(!libc.contains("extern int64_t abs"));
        for (src, code) in [
            ("extern \"C\" { fn main() -> int } fn main() {}", "E0101"),
            ("extern \"C\" { fn f(x: int) } extern \"C\" { fn f(y: int) } fn main() {}", "E0103"),
            ("extern \"C\" { fn f(x: Vec[int]) } fn main() {}", "E0604"),
            ("extern \"C\" { fn f[T](x: T) } fn main() {}", "E0002"),
            ("extern \"C\" { fn f(x: int) -> int } fn f(x: int) -> int { return x } fn main() {}", "E0103"),
            ("extern \"C\" { fn f(x: int) -> int } fn main() { f(1, 2) }", "E0101"),
            ("extern \"C\" { fn f(x: int) -> int } fn main() { f(true) }", "E0101"),
        ] {
            let errors = match check_str(src) {
                Err(e) => e,
                Ok(_) => panic!("expected {code} for {src}"),
            };
            assert!(errors.iter().any(|d| d.code == code), "{src}: {errors:?}");
        }
    }

    #[test]
    fn io_args_assert_and_int_to_string() {
        let src = r#"
fn roundtrip() -> Result[(), String] {
    file_write("tmp.txt", "abc")?
    return Ok(())
}
fn load() -> Result[String, String] {
    let s = file_read("tmp.txt")?
    return Ok(s)
}
fn main() {
    let n = args_len()
    let first = args_get(0)
    assert(n > 0)
    let t = int_to_string(-42)
    println(t)
    let r = roundtrip()
    return
}
"#;
        let c = check_str(src).expect("io builtins should compile");
        assert_eq!(c, check_str(src).unwrap());
        assert!(c.contains("loom_argc") && c.contains("loom_argv"));
        assert!(c.contains("loom_args_get") && c.contains("loom_int_to_string"));
        assert!(c.contains("loom: assertion failed"));
        assert!(c.contains("fopen_s") && c.contains("fopen("));
        for (src, code) in [
            ("fn main() { assert(1) }", "E0101"),
            ("fn main() { let s = args_get(\"x\") }", "E0101"),
            ("fn main() { let x: bool = args_len() }", "E0101"),
            ("fn main() { let r = file_write(\"p\") }", "E0101"),
            ("fn main() { let r = file_read(1) }", "E0101"),
            ("fn main() { let s: String = int_to_string(true) }", "E0101"),
            ("fn main() { let x: int = file_read(\"p\") }", "E0101"),
        ] {
            let errors = check_str(src).unwrap_err();
            assert!(errors.iter().any(|d| d.code == code), "{src}: {errors:?}");
        }
    }

    #[test]
    fn m5_f64_and_scalar_codegen() {
        let src = r#"
fn main() {
    let a: f64 = 1.5
    let b = 2.5e-3
    var c = a * b + 1.0 / 0.0 - -0.0
    if c > 1.0 && c <= 2.0 { print_int(f64_to_int(c)) }
    let nan = 0.0 / 0.0
    if f64_is_nan(nan) { println(f64_to_string(c)) }
    if f64_is_finite(a) { let q: f64 = f64_from_int(3) }
    match parse_f64("3.5") {
        Ok(x) => { print_int(f64_to_int(x)) },
        Err(e) => { println(e) },
    }
    match parse_int("42") {
        Ok(n) => { print_int(n) },
        Err(e) => { println(e) },
    }
}
"#;
        let c = check_str(src).expect("f64 program should compile");
        assert!(c.contains("Generated by loomc 1.1.0-m5"));
        for sym in [
            "loom_f64_div",
            "loom_f64_to_int",
            "loom_f64_from_int",
            "loom_f64_is_nan",
            "loom_f64_is_finite",
            "loom_f64_to_string",
            "loom_parse_f64",
            "loom_parse_int",
            "loom_ryu_d2s",
        ] {
            assert!(c.contains(sym), "missing runtime symbol {sym}");
        }
        assert!(c.starts_with("#ifndef _WIN32\n#ifndef _POSIX_C_SOURCE\n#define _POSIX_C_SOURCE 200809L\n#endif\n#endif\n"));
        for (bad, code) in [
            ("fn main() { let x: f64 = 1 }", "E0101"),
            ("fn main() { let x: int = 1.0 }", "E0101"),
            ("fn main() { let x = 1.0 % 2.0 }", "E0101"),
            ("fn main() { let x = f64_from_int(1.0) }", "E0101"),
            ("fn main() { let x = f64_to_int(1) }", "E0101"),
        ] {
            let errors = check_str(bad).unwrap_err();
            assert!(errors.iter().any(|d| d.code == code), "{bad}: {errors:?}");
        }
    }

    #[test]
    fn m5_bytes_and_string_extensions_codegen() {
        let src = r#"
fn main() {
    var b = Bytes.new()
    b.push(65)
    b[0] = 66
    let c = b.clone()
    let n = c.len()
    if c.is_empty() { print_int(0) } else { print_int(n) }
    for x in c { print_int(x) }
    match file_write_bytes("p.bin", c) {
        Ok(_) => {},
        Err(e) => { println(e) },
    }
    match file_read_bytes("p.bin") {
        Ok(d) => {
            match bytes_to_string(d) {
                Ok(s) => { println(s) },
                Err(e) => { println(e) },
            }
        },
        Err(e) => { println(e) },
    }
    let raw = bytes_from_string("abc")
    print_int(raw.len())
    let s = "  hi,there  "
    println(s.trim())
    if s.contains("there") { print_int(1) }
    if s.starts_with("  hi") { print_int(1) }
    if s.ends_with("  ") { print_int(1) }
    println(s.replace("there", "loom"))
    let parts = "a,b,".split(",")
    for p in parts { println(p) }
    println("abc".slice(1, 3))
}
"#;
        let c = check_str(src).expect("bytes/string program should compile");
        for sym in [
            "loom_bytes_new",
            "loom_bytes_push",
            "loom_bytes_get",
            "loom_bytes_set",
            "loom_bytes_clone",
            "loom_bytes_len",
            "loom_bytes_is_empty",
            "loom_file_write_bytes",
            "loom_file_read_bytes",
            "loom_bytes_to_string",
            "loom_bytes_from_string",
            "loom_str_trim",
            "loom_str_contains",
            "loom_str_starts_with",
            "loom_str_ends_with",
            "loom_str_replace",
            "loom_str_split",
            "loom_str_slice",
        ] {
            assert!(c.contains(sym), "missing runtime symbol {sym}");
        }
        assert!(c.starts_with("#ifndef _WIN32\n#ifndef _POSIX_C_SOURCE\n#define _POSIX_C_SOURCE 200809L\n#endif\n#endif\n"));
        for (bad, code) in [
            ("fn main() { let b = Bytes.new() b.push(1) }", "E0205"),
            ("fn main() { var b = Bytes.new() var c = b print_int(b.len()) }", "E0201"),
            ("fn main() { var b = Bytes.new() b[0] = 1.0 }", "E0101"),
            ("fn main() { let x: int = Bytes.new() }", "E0101"),
            ("fn main() { let xs = BoxInt }", "E0002"),
        ] {
            let errors = match check_str(bad) {
                Err(e) => e,
                Ok(_) => panic!("expected {code} for {bad}"),
            };
            assert!(errors.iter().any(|d| d.code == code), "{bad}: {errors:?}");
        }
    }

    #[test]
    fn m5_json_codegen_and_accessors() {
        let src = r#"
fn main() {
    match json_parse("{\"a\":1}") {
        Ok(v) => {
            if json_type_name(v) == "object" { println(json_stringify(v)) }
            match json_get(v, "a") {
                Some(x) => {
                    match json_as_int(x) {
                        Some(n) => { print_int(n) },
                        None => {},
                    }
                },
                None => {},
            }
            match json_at(v, 0) {
                Some(x) => { println(json_type_name(x)) },
                None => {},
            }
            match json_as_f64(v) {
                Some(f) => { println(f64_to_string(f)) },
                None => { println("nof") },
            }
            match json_as_bool(v) {
                Some(b) => { if b { print_int(1) } },
                None => {},
            }
            match json_as_string(v) {
                Some(s) => { println(s) },
                None => {},
            }
            match json_as_array(v) {
                Some(arr) => { print_int(arr.len()) },
                None => {},
            }
        },
        Err(e) => { println(e) },
    }
    var items = Vec[JsonValue].new()
    items.push(JsonValue.Int(7))
    items.push(JsonValue.Str("x"))
    items.push(JsonValue.Null)
    var entries = Vec[JsonEntry].new()
    entries.push(JsonEntry { key: "k", value: JsonValue.Arr(move items) })
    var obj = JsonValue.Obj(entries)
    match obj {
        JsonValue.Obj(es) => { print_int(es.len()) },
        _ => {},
    }
}
"#;
        let c = check_str(src).expect("json program should compile");
        for sym in [
            "loom_json_parse",
            "loom_json_stringify",
            "loom_json_get",
            "loom_json_at",
            "loom_json_as_int",
            "loom_json_as_f64",
            "loom_json_as_bool",
            "loom_json_as_string",
            "loom_json_as_array",
            "loom_json_type_name",
            "loom_json_value_drop",
            "loom_json_value_clone",
            "LoomVec_JsonValue",
            "LoomVec_JsonEntry",
        ] {
            assert!(c.contains(sym), "missing json runtime symbol {sym}");
        }
        let lf = c.replace("\r\n", "\n");
        assert_eq!(lf.matches("\nstruct LoomJsonValue {\n    int64_t f_tag;").count(), 1);
        assert_eq!(lf.matches("\nstruct LoomJsonEntry {\n    loom_string key;").count(), 1);
    }

    #[test]
    fn m5_fs_time_codegen() {
        let src = r#"
fn main() {
    if fs_exists("x") { println("exists") }
    if fs_is_dir("x") { println("dir") }
    match fs_mkdir_all("x/y") {
        Ok(_) => {},
        Err(e) => { println(e) },
    }
    match fs_list_dir("x") {
        Ok(xs) => { for x in xs { println(x) } },
        Err(e) => { println(e) },
    }
    match fs_remove_file("x/y/z") {
        Ok(_) => {},
        Err(e) => { println(e) },
    }
    match fs_remove_dir_all("x") {
        Ok(_) => {},
        Err(e) => { println(e) },
    }
    let u = time_unix_ms()
    let m = time_monotonic_ms()
    time_sleep_ms(1)
    print_int(u)
    print_int(m)
}
"#;
        let c = check_str(src).expect("fs/time program should compile");
        for sym in [
            "loom_fs_exists",
            "loom_fs_is_dir",
            "loom_fs_mkdir_all",
            "loom_fs_list_dir",
            "loom_fs_remove_file",
            "loom_fs_remove_dir_all",
            "loom_time_unix_ms",
            "loom_time_monotonic_ms",
            "loom_time_sleep_ms",
            "loom: negative sleep",
        ] {
            assert!(c.contains(sym), "missing fs/time runtime symbol {sym}");
        }
        assert!(c.starts_with("#ifndef _WIN32\n#ifndef _POSIX_C_SOURCE\n#define _POSIX_C_SOURCE 200809L\n#endif\n#endif\n"));
    }

    #[test]
    fn m5_ffi_rawptr_f64_and_rejections() {
        let src = r#"
extern "C" {
    fn helper_f64(x: f64, p: RawPtr, s: String) -> f64
    fn helper_bool(p: RawPtr) -> bool
    fn helper_ptr(n: int) -> RawPtr
}
struct Wrap { p: RawPtr, x: f64 }
fn main() {
    let p = helper_ptr(1)
    if raw_is_null(p) { println("null") }
    let w = Wrap { p: p, x: helper_f64(1.0, p, "hi") }
    println(f64_to_string(w.x))
    if helper_bool(w.p) { print_int(1) }
}
"#;
        let c = check_str(src).expect("extended extern C should compile");
        assert!(c.contains("extern double helper_f64(double, void *, const char *);"));
        assert!(c.contains("extern bool helper_bool(void *);"));
        assert!(c.contains("extern void * helper_ptr(int64_t);"));
        assert!(c.contains("== NULL"), "raw_is_null wrapper should compare against NULL");
        for (bad, msg) in [
            ("extern \"C\" { fn h(s: sink String) } fn main() {}", "parameters cannot use"),
            ("extern \"C\" { fn h(s: inout int) } fn main() {}", "parameters cannot use"),
            ("extern \"C\" { fn h() -> String } fn main() {}", "owned String return"),
            ("extern \"C\" { fn h(x: Vec[int]) } fn main() {}", "unsupported extern parameter type"),
            ("extern \"C\" { fn h() -> Vec[int] } fn main() {}", "unsupported extern return type"),
            ("extern \"C\" { fn h(x: Bytes) } fn main() {}", "unsupported extern parameter type"),
        ] {
            let errors = match check_str(bad) {
                Err(e) => e,
                Ok(_) => panic!("expected E0604 for {bad}"),
            };
            assert!(
                errors.iter().any(|d| d.code == "E0604" && d.message.contains(msg)),
                "{bad}: {errors:?}"
            );
        }
    }

    const M5_DESKTOP_VALID: &str = r#"
fn main() {
    let cfg = DesktopConfig {
        title: "T",
        asset_root: "assets",
        entry: "index.html",
        width: 800,
        height: 600,
        devtools_port: 0,
        headless_rpc: true,
        rpc_timeout_ms: 100,
    }
    match desktop_start(move cfg) {
        Ok(app) => {
            var handle = app
            match handle.next_request() {
                Some(req) => {
                    let resp = RpcResponse { id: req.id, ok: true, result: req.params, error: "" }
                    handle.reply(move resp)
                },
                None => {},
            }
            handle.close()
        },
        Err(message) => {
            eprintln(message)
        },
    }
}
"#;

    fn compile_desktop_src(
        src: &str,
        runtimes: &desktop::DesktopRuntimes,
    ) -> Result<(String, Vec<Diagnostic>), (ExitCode, String)> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "loom_m5_desktop_test_{}_{}.lm",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::write(&path, src).unwrap();
        let ctx = CompileContext {
            resolve_directory: false,
            ..CompileContext::default()
        };
        let res = compile_source_ctx(&path, &ctx, runtimes);
        let _ = std::fs::remove_file(&path);
        res
    }

    #[test]
    fn m5_desktop_runtime_flag_cli_parsing() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut rt = desktop::DesktopRuntimes::default();
        assert!(!rt.any());
        assert_eq!(
            parse_runtime_flag(&args(&["--runtime", "webview2"]), 0, &mut rt).ok(),
            Some(2)
        );
        assert!(rt.webview2 && !rt.headless_rpc);
        assert_eq!(
            parse_runtime_flag(&args(&["--runtime", "headless-rpc"]), 0, &mut rt).ok(),
            Some(2)
        );
        assert!(rt.webview2 && rt.headless_rpc);
        let mut bad = desktop::DesktopRuntimes::default();
        assert!(parse_runtime_flag(&args(&["--runtime", "nope"]), 0, &mut bad).is_err());
        assert!(parse_runtime_flag(&args(&["--runtime"]), 0, &mut bad).is_err());
        assert!(!bad.any());
    }

    #[test]
    fn m5_desktop_missing_runtime_reports_e0605() {
        let rt = desktop::DesktopRuntimes::default();
        let (code, diags) = compile_desktop_src(M5_DESKTOP_VALID, &rt).unwrap();
        assert!(code.is_empty());
        assert_eq!(diags.len(), 1, "{diags:?}");
        assert_eq!(diags[0].code, "E0605");
        assert!(diags[0].message.contains("requires --runtime webview2 or --runtime headless-rpc"));
        let mut hl = desktop::DesktopRuntimes::default();
        hl.add(desktop::DesktopRuntime::HeadlessRpc);
        let (c, diags) = compile_desktop_src(M5_DESKTOP_VALID, &hl).unwrap();
        assert!(diags.is_empty(), "{diags:?}");
        for sym in [
            "#include \"loom_webview_common.h\"",
            "loom_desktop_start",
            "loom_trace_alloc(1)",
            "loom_desktop_next_request",
            "loom_json_parse",
            "loom_desktop_free_buf",
            "loom_desktop_reply",
            "loom_json_stringify",
            "loom_desktop_close",
            "loom_desktop_drop",
        ] {
            assert!(c.contains(sym), "missing emitted desktop symbol {sym}");
        }
    }

    #[test]
    fn m5_desktop_handle_non_copy_and_move_checked() {
        let moved = M5_DESKTOP_VALID.replace(
            "handle.reply(move resp)",
            "handle.reply(move resp)\n                    print_int(resp.id)",
        );
        let mut hl = desktop::DesktopRuntimes::default();
        hl.add(desktop::DesktopRuntime::HeadlessRpc);
        let (code, diags) = compile_desktop_src(&moved, &hl).unwrap();
        assert!(code.is_empty());
        assert!(
            diags.iter().any(|d| d.code == "E0201" && d.message.contains("resp")),
            "{diags:?}"
        );
        // DesktopApp is an owned non-Copy handle: cloning it must be rejected.
        let cloned = M5_DESKTOP_VALID.replace("var handle = app", "let dup = app\n            var handle = app");
        let (_, diags) = compile_desktop_src(&cloned, &hl).unwrap();
        assert!(!diags.is_empty(), "expected move error for DesktopApp");
        assert!(
            diags.iter().any(|d| d.code == "E0201" || d.code == "E0101"),
            "{diags:?}"
        );
    }
}

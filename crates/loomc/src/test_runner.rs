//! Built-in `loomc test` runner and top-level `test "name" { ... }` extractor.
//!
//! Self-contained: only uses `std`. Each test is compiled and run in its own
//! disposable temp directory through `loomc run`, with a bounded timeout.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TEST_TIMEOUT: Duration = Duration::from_secs(30);
const TIMEOUT_POLL: Duration = Duration::from_millis(10);

#[derive(Debug, Clone)]
struct TestCase {
    name: String,
    body: String,
}

#[derive(Debug, Clone)]
struct Extracted {
    shared_decls: String,
    tests: Vec<TestCase>,
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn skip_line_comment(b: &[u8], i: usize) -> usize {
    let mut j = i + 2;
    while j < b.len() && b[j] != b'\n' {
        j += 1;
    }
    j
}

fn skip_block_comment(b: &[u8], i: usize) -> Result<usize, String> {
    let mut j = i + 2;
    while j + 1 < b.len() {
        if b[j] == b'*' && b[j + 1] == b'/' {
            return Ok(j + 2);
        }
        j += 1;
    }
    Err(format!("unterminated block comment at byte {}", i))
}

fn skip_string(b: &[u8], i: usize) -> Result<usize, String> {
    let mut j = i + 1;
    while j < b.len() {
        match b[j] {
            b'"' => return Ok(j + 1),
            b'\n' => break,
            b'\\' => {
                if j + 1 >= b.len() || b[j + 1] == b'\n' {
                    break;
                }
                j += 2;
            }
            _ => j += 1,
        }
    }
    Err(format!("unterminated string literal at byte {}", i))
}

fn skip_trivia(b: &[u8], mut i: usize) -> Result<usize, String> {
    loop {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i + 1 < b.len() && b[i] == b'/' && b[i + 1] == b'/' {
            i = skip_line_comment(b, i);
            continue;
        }
        if i + 1 < b.len() && b[i] == b'/' && b[i + 1] == b'*' {
            i = skip_block_comment(b, i)?;
            continue;
        }
        break;
    }
    Ok(i)
}

fn word_at(b: &[u8], i: usize, word: &str) -> bool {
    let w = word.as_bytes();
    if i + w.len() > b.len() || &b[i..i + w.len()] != w {
        return false;
    }
    if i > 0 && is_ident_byte(b[i - 1]) {
        return false;
    }
    let end = i + w.len();
    if end < b.len() && is_ident_byte(b[end]) {
        return false;
    }
    true
}

fn find_matching_brace(b: &[u8], open: usize) -> Result<usize, String> {
    if b.get(open) != Some(&b'{') {
        return Err(format!("expected '{{' at byte {}", open));
    }
    let mut depth = 1usize;
    let mut i = open + 1;
    while i < b.len() {
        match b[i] {
            b'/' if i + 1 < b.len() && b[i + 1] == b'/' => i = skip_line_comment(b, i),
            b'/' if i + 1 < b.len() && b[i + 1] == b'*' => i = skip_block_comment(b, i)?,
            b'"' => i = skip_string(b, i)?,
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Ok(i);
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    Err(format!("missing closing '}}' for '{{' at byte {}", open))
}

fn parse_test_at(src: &str, start: usize) -> Result<(TestCase, usize), String> {
    let b = src.as_bytes();
    let mut i = skip_trivia(b, start + "test".len())?;
    if b.get(i) != Some(&b'"') {
        return Err("expected string literal after 'test'".to_string());
    }
    let name_start = i;
    let after_string = skip_string(b, i)?;
    let name = src[name_start + 1..after_string - 1].to_string();
    i = skip_trivia(b, after_string)?;
    if b.get(i) != Some(&b'{') {
        return Err(format!("expected '{{' after test \"{}\"", name));
    }
    let open = i;
    let close = find_matching_brace(b, open)?;
    let body = src[open + 1..close].to_string();
    Ok((TestCase { name, body }, close + 1))
}

fn function_name(src: &str, start: usize) -> Result<Option<&str>, String> {
    let b = src.as_bytes();
    let mut i = skip_trivia(b, start + "fn".len())?;
    let s = i;
    while i < b.len() && is_ident_byte(b[i]) {
        i += 1;
    }
    if i > s {
        Ok(Some(&src[s..i]))
    } else {
        Ok(None)
    }
}

fn is_top_level_decl_word(b: &[u8], i: usize) -> bool {
    ["fn", "struct", "enum", "impl", "interface", "extern", "test", "import", "pub"]
        .iter()
        .any(|w| word_at(b, i, w))
}

fn find_decl_end(src: &str, start: usize, kind: &str) -> Result<usize, String> {
    let b = src.as_bytes();
    let mut i = start;
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut saw_close_paren = false;
    while i < b.len() {
        match b[i] {
            b'/' if i + 1 < b.len() && b[i + 1] == b'/' => {
                i = skip_line_comment(b, i);
                continue;
            }
            b'/' if i + 1 < b.len() && b[i + 1] == b'*' => {
                i = skip_block_comment(b, i)?;
                continue;
            }
            b'"' => {
                i = skip_string(b, i)?;
                continue;
            }
            b'(' => paren += 1,
            b')' => {
                paren = paren.saturating_sub(1);
                if paren == 0 {
                    saw_close_paren = true;
                }
            }
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b'{' if paren == 0 && bracket == 0 => {
                let close = find_matching_brace(b, i)?;
                return Ok(close + 1);
            }
            b';' if paren == 0 && bracket == 0 => return Ok(i + 1),
            b'\n' if kind == "extern" && paren == 0 && bracket == 0 => return Ok(i),
            _ => {
                if kind == "extern"
                    && paren == 0
                    && bracket == 0
                    && saw_close_paren
                    && is_top_level_decl_word(b, i)
                {
                    return Ok(i);
                }
            }
        }
        i += 1;
    }
    if kind == "extern" {
        Ok(b.len())
    } else {
        Err(format!(
            "top-level '{}' declaration at byte {} is missing a body",
            kind, start
        ))
    }
}

fn extract_tests(src: &str) -> Result<Extracted, String> {
    let b = src.as_bytes();
    let mut i = 0usize;
    let mut tests = Vec::new();
    let mut removed: Vec<(usize, usize)> = Vec::new();

    while i < b.len() {
        match b[i] {
            b'/' if i + 1 < b.len() && b[i + 1] == b'/' => {
                i = skip_line_comment(b, i);
            }
            b'/' if i + 1 < b.len() && b[i + 1] == b'*' => {
                i = skip_block_comment(b, i)?;
            }
            b'"' => {
                i = skip_string(b, i)?;
            }
            _ => {
                if word_at(b, i, "test") {
                    let (tc, end) = parse_test_at(src, i)?;
                    tests.push(tc);
                    removed.push((i, end));
                    i = end;
                } else if word_at(b, i, "pub") {
                    let j = skip_trivia(b, i + 3)?;
                    if word_at(b, j, "fn") {
                        let end = find_decl_end(src, j, "fn")?;
                        if function_name(src, j)? == Some("main") {
                            removed.push((i, end));
                        }
                        i = end;
                    } else if word_at(b, j, "struct") {
                        i = find_decl_end(src, j, "struct")?;
                    } else if word_at(b, j, "enum") {
                        i = find_decl_end(src, j, "enum")?;
                    } else if word_at(b, j, "interface") {
                        i = find_decl_end(src, j, "interface")?;
                    } else if word_at(b, j, "extern") {
                        i = find_decl_end(src, j, "extern")?;
                    } else {
                        i += 1;
                    }
                } else if word_at(b, i, "fn") {
                    let end = find_decl_end(src, i, "fn")?;
                    if function_name(src, i)? == Some("main") {
                        removed.push((i, end));
                    }
                    i = end;
                } else if word_at(b, i, "struct") {
                    i = find_decl_end(src, i, "struct")?;
                } else if word_at(b, i, "enum") {
                    i = find_decl_end(src, i, "enum")?;
                } else if word_at(b, i, "impl") {
                    i = find_decl_end(src, i, "impl")?;
                } else if word_at(b, i, "interface") {
                    i = find_decl_end(src, i, "interface")?;
                } else if word_at(b, i, "extern") {
                    i = find_decl_end(src, i, "extern")?;
                } else {
                    i += 1;
                }
            }
        }
    }

    removed.sort_by_key(|(s, _)| *s);
    let mut shared = String::new();
    let mut cursor = 0usize;
    for (s, e) in removed {
        if s > cursor {
            shared.push_str(&src[cursor..s]);
        }
        if e > cursor {
            cursor = e;
        }
    }
    if cursor < src.len() {
        shared.push_str(&src[cursor..]);
    }

    Ok(Extracted {
        shared_decls: shared,
        tests,
    })
}

fn synthesize_program(shared_decls: &str, test_body: &str) -> String {
    let shared = shared_decls.trim();
    let body = test_body.trim();
    let mut out = String::new();
    if !shared.is_empty() {
        out.push_str(shared);
        out.push_str("\n\n");
    }
    out.push_str("fn main() -> int {\n");
    if !body.is_empty() {
        out.push_str(body);
        out.push('\n');
    }
    out.push_str("    return 0\n}\n");
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReportFormat {
    Text,
    Json,
}

#[derive(Debug)]
struct Cli {
    format: ReportFormat,
    paths: Vec<PathBuf>,
}

fn parse_cli(args: &[String]) -> Result<Cli, String> {
    let mut format = ReportFormat::Text;
    let mut paths = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--format" => {
                if i + 1 >= args.len() {
                    return Err("--format requires 'text' or 'json'".to_string());
                }
                format = match args[i + 1].as_str() {
                    "text" => ReportFormat::Text,
                    "json" => ReportFormat::Json,
                    other => {
                        return Err(format!(
                            "invalid --format '{}': expected 'text' or 'json'",
                            other
                        ))
                    }
                };
                i += 2;
            }
            arg if arg.starts_with('-') => {
                return Err(format!("unknown option '{}' for test", arg));
            }
            arg => {
                paths.push(PathBuf::from(arg));
                i += 1;
            }
        }
    }
    if paths.is_empty() {
        return Err(
            "usage: loomc test [--format text|json] <file.lm|dir> [...]".to_string(),
        );
    }
    Ok(Cli { format, paths })
}

fn collect_lm_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let rd = fs::read_dir(dir)
        .map_err(|e| format!("failed to read directory '{}': {}", dir.display(), e))?;
    let mut entries = Vec::new();
    for entry in rd {
        let entry =
            entry.map_err(|e| format!("failed to read directory '{}': {}", dir.display(), e))?;
        entries.push(entry.path());
    }
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_lm_files(&path, out)?;
        } else if path.is_file()
            && path.extension().and_then(|e| e.to_str()) == Some("lm")
        {
            out.push(path);
        }
    }
    Ok(())
}

fn discover_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    for path in paths {
        if path.is_dir() {
            collect_lm_files(path, &mut files)?;
        } else if path.is_file() {
            files.push(path.clone());
        } else {
            return Err(format!(
                "path '{}' does not exist or is not a file/directory",
                path.display()
            ));
        }
    }
    files.sort();
    files.dedup();
    Ok(files)
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn make_temp_dir() -> Result<PathBuf, String> {
    let base = std::env::temp_dir();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    for _ in 0..100 {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("loom-test-{}-{}-{}", pid, stamp, n));
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(format!(
                    "failed to create temp dir '{}': {}",
                    dir.display(),
                    e
                ))
            }
        }
    }
    Err("failed to create a unique temp dir".to_string())
}

#[derive(Debug, Clone)]
struct TestOutcome {
    file: String,
    name: String,
    ok: bool,
    exit_code: Option<i32>,
    timed_out: bool,
    stdout: String,
    stderr: String,
}

#[cfg(windows)]
fn kill_process_tree(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(unix)]
fn kill_process_tree(pid: u32) {
    let _ = Command::new("kill")
        .args(["-KILL", &format!("-{}", pid)])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(any(windows, unix)))]
fn kill_process_tree(_pid: u32) {}

fn read_lossy(path: &Path) -> String {
    match File::open(path) {
        Ok(mut f) => {
            let mut buf = Vec::new();
            if f.read_to_end(&mut buf).is_ok() {
                String::from_utf8_lossy(&buf).into_owned()
            } else {
                String::new()
            }
        }
        Err(_) => String::new(),
    }
}

fn run_test_with_timeout(
    loomc_exe: &Path,
    file_label: &str,
    test: &TestCase,
    shared_decls: &str,
    project_root: &Path,
    relative_base: &Path,
    timeout: Duration,
) -> Result<TestOutcome, String> {
    let dir = make_temp_dir()?;
    let result = (|| -> Result<TestOutcome, String> {
        let program = synthesize_program(shared_decls, &test.body);
        let test_path = dir.join("test.lm");
        fs::write(&test_path, program)
            .map_err(|e| format!("failed to write '{}': {}", test_path.display(), e))?;
        let stdout_path = dir.join("stdout.txt");
        let stderr_path = dir.join("stderr.txt");
        let stdout_file = File::create(&stdout_path)
            .map_err(|e| format!("failed to create '{}': {}", stdout_path.display(), e))?;
        let stderr_file = File::create(&stderr_path)
            .map_err(|e| format!("failed to create '{}': {}", stderr_path.display(), e))?;

        let mut cmd = Command::new(loomc_exe);
        cmd.arg("run")
            .arg("--import-project-root")
            .arg(project_root)
            .arg("--import-base-dir")
            .arg(relative_base)
            .arg(&test_path)
            .stdin(Stdio::null())
            .stdout(Stdio::from(stdout_file))
            .stderr(Stdio::from(stderr_file));
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to run '{}': {}", loomc_exe.display(), e))?;

        let start = Instant::now();
        let mut timed_out = false;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {
                    if start.elapsed() >= timeout {
                        timed_out = true;
                        // Best-effort tree kill so an infinite Loom program
                        // does not outlive its `loomc run` parent.
                        kill_process_tree(child.id());
                        let _ = child.kill();
                        match child.wait() {
                            Ok(status) => break Some(status),
                            Err(e) => {
                                return Err(format!("failed to wait for test process: {}", e))
                            }
                        }
                    }
                    thread::sleep(TIMEOUT_POLL);
                }
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("failed to wait for test process: {}", e));
                }
            }
        };

        let exit_code = status.and_then(|s| s.code());
        let stdout = read_lossy(&stdout_path);
        let stderr = read_lossy(&stderr_path);
        let ok = !timed_out && exit_code == Some(0);
        Ok(TestOutcome {
            file: file_label.to_string(),
            name: test.name.clone(),
            ok,
            exit_code,
            timed_out,
            stdout,
            stderr,
        })
    })();
    let _ = fs::remove_dir_all(&dir);
    result
}

#[derive(Debug)]
struct SuiteRun {
    format: ReportFormat,
    outcomes: Vec<TestOutcome>,
}

#[derive(Debug, Clone)]
struct ModuleJob {
    disk: PathBuf,
    label: String,
    project_root: PathBuf,
    relative_base: PathBuf,
}

fn collect_all_lm(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let mut entries = Vec::new();
    let rd = fs::read_dir(dir)
        .map_err(|e| format!("failed to read directory '{}': {}", dir.display(), e))?;
    for entry in rd {
        let entry =
            entry.map_err(|e| format!("failed to read directory '{}': {}", dir.display(), e))?;
        entries.push(entry.path());
    }
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_all_lm(&path, out)?;
        } else if path.is_file()
            && path.extension().and_then(|e| e.to_str()) == Some("lm")
        {
            out.push(path);
        }
    }
    Ok(())
}

fn canonical_rel_of(path: &Path, root: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn scan_deps(
    disk: &Path,
    importer_canonical: &str,
    project_root: &Path,
    relative_base: Option<&Path>,
) -> Vec<(String, PathBuf)> {
    let src = match fs::read_to_string(disk) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let display = disk.display().to_string();
    let imports = match crate::modules::scan_imports(&src, &display) {
        Ok(i) => i,
        Err(_) => return Vec::new(),
    };
    let mut out = Vec::new();
    for imp in imports {
        if let Ok((target_disk, canonical)) = crate::modules::resolve_test_import(
            &imp.path,
            importer_canonical,
            project_root,
            relative_base,
        ) {
            out.push((canonical, target_disk));
        }
    }
    out
}

struct Graph {
    deps: std::collections::BTreeMap<String, Vec<String>>,
    disks: std::collections::BTreeMap<String, PathBuf>,
}

fn visit_graph(
    g: &mut Graph,
    key: &str,
    disk: &Path,
    importer_canonical: &str,
    project_root: &Path,
    relative_base: Option<&Path>,
) {
    if g.deps.contains_key(key) {
        return;
    }
    g.deps.insert(key.to_string(), Vec::new());
    g.disks.insert(key.to_string(), disk.to_path_buf());
    let found = scan_deps(disk, importer_canonical, project_root, relative_base);
    let mut deps = Vec::new();
    for (canonical, target_disk) in found {
        deps.push(canonical.clone());
        let base = target_disk.parent().map(|p| p.to_path_buf());
        visit_graph(g, &canonical, &target_disk, &canonical, project_root, base.as_deref());
    }
    g.deps.insert(key.to_string(), deps);
}

fn collect_jobs(paths: &[PathBuf]) -> Result<Vec<ModuleJob>, String> {
    let _ = discover_files(paths)?;
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut jobs: Vec<ModuleJob> = Vec::new();
    let mut seen_disk: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    for arg in paths {
        let abs = if arg.is_absolute() {
            arg.clone()
        } else {
            std::env::current_dir()
                .map(|c| c.join(arg))
                .unwrap_or_else(|_| arg.clone())
        };
        let canon_arg = fs::canonicalize(&abs).unwrap_or(abs.clone());
        if canon_arg.is_dir() {
            let project_root = canon_arg.clone();
            let mut files = Vec::new();
            collect_all_lm(&project_root, &mut files)?;
            let mut g = Graph {
                deps: std::collections::BTreeMap::new(),
                disks: std::collections::BTreeMap::new(),
            };
            for file in &files {
                let canon_file = fs::canonicalize(file).unwrap_or_else(|_| file.clone());
                let Some(key) = canonical_rel_of(&canon_file, &project_root) else {
                    continue;
                };
                visit_graph(&mut g, &key, &canon_file, &key, &project_root, None);
            }
            let main_key = g.disks.contains_key("main.lm").then(|| "main.lm".to_string());
            let root_entry = if main_key.is_some() {
                main_key
            } else {
                let roots: Vec<String> = g
                    .disks
                    .keys()
                    .filter(|k| !k.contains('/'))
                    .cloned()
                    .collect();
                if roots.len() == 1 {
                    Some(roots[0].clone())
                } else {
                    None
                }
            };
            let keys: Vec<String> = g.disks.keys().cloned().collect();
            let roots: Vec<String> = root_entry.clone().into_iter().collect();
            let order = crate::modules::order_modules(&keys, &g.deps, &roots);
            for key in order {
                let Some(disk) = g.disks.get(&key).cloned() else {
                    continue;
                };
                if !seen_disk.insert(disk.clone()) {
                    continue;
                }
                let label = if Some(&key) == root_entry.as_ref() {
                    crate::modules::display_rel(&disk, &cwd)
                } else {
                    key.clone()
                };
                let relative_base = disk
                    .parent()
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|| project_root.clone());
                jobs.push(ModuleJob {
                    disk,
                    label,
                    project_root: project_root.clone(),
                    relative_base,
                });
            }
        } else if canon_arg.is_file() {
            let project_root = canon_arg
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| canon_arg.clone());
            let mut g = Graph {
                deps: std::collections::BTreeMap::new(),
                disks: std::collections::BTreeMap::new(),
            };
            visit_graph(
                &mut g,
                "<root>",
                &canon_arg,
                "<root>",
                &project_root,
                Some(&project_root),
            );
            let keys: Vec<String> = g.disks.keys().cloned().collect();
            let order = crate::modules::order_modules(&keys, &g.deps, &["<root>".to_string()]);
            let root_label = arg.display().to_string();
            for key in order {
                let Some(disk) = g.disks.get(&key).cloned() else {
                    continue;
                };
                if !seen_disk.insert(disk.clone()) {
                    continue;
                }
                let label = if key == "<root>" {
                    root_label.clone()
                } else {
                    key.clone()
                };
                let relative_base = disk
                    .parent()
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|| project_root.clone());
                jobs.push(ModuleJob {
                    disk,
                    label,
                    project_root: project_root.clone(),
                    relative_base,
                });
            }
        } else {
            return Err(format!(
                "path '{}' does not exist or is not a file/directory",
                arg.display()
            ));
        }
    }
    Ok(jobs)
}

fn run_suite(args: &[String], loomc_exe: &Path) -> Result<SuiteRun, String> {
    let cli = parse_cli(args)?;
    let jobs = collect_jobs(&cli.paths)?;
    let mut outcomes = Vec::new();
    for job in jobs {
        if !job.disk.is_file() {
            continue;
        }
        let src = match fs::read(&job.disk) {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(s) => s,
                Err(_) => {
                    return Err(format!(
                        "source file '{}' is not valid UTF-8",
                        job.disk.display()
                    ))
                }
            },
            Err(e) => {
                return Err(format!("failed to read '{}': {}", job.disk.display(), e));
            }
        };
        let extracted = extract_tests(&src)
            .map_err(|e| format!("failed to parse tests in '{}': {}", job.label, e))?;
        for test in &extracted.tests {
            let outcome = run_test_with_timeout(
                loomc_exe,
                &job.label,
                test,
                &extracted.shared_decls,
                &job.project_root,
                &job.relative_base,
                TEST_TIMEOUT,
            )?;
            outcomes.push(outcome);
        }
    }
    Ok(SuiteRun {
        format: cli.format,
        outcomes,
    })
}

fn counts(outcomes: &[TestOutcome]) -> (usize, usize) {
    let passed = outcomes.iter().filter(|t| t.ok).count();
    (passed, outcomes.len() - passed)
}

fn exit_code_for(outcomes: &[TestOutcome]) -> i32 {
    if outcomes.is_empty() {
        2
    } else if outcomes.iter().all(|t| t.ok) {
        0
    } else {
        1
    }
}

fn render_text(outcomes: &[TestOutcome]) -> String {
    let mut out = String::new();
    for t in outcomes {
        out.push_str(&format!(
            "test {}::{} ... {}\n",
            t.file,
            t.name,
            if t.ok { "ok" } else { "FAILED" }
        ));
    }
    let (passed, failed) = counts(outcomes);
    let status = if !outcomes.is_empty() && failed == 0 {
        "ok"
    } else {
        "FAILED"
    };
    out.push_str(&format!(
        "test result: {}. {} passed; {} failed\n",
        status, passed, failed
    ));
    out
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    out.push_str(&json_escape(s));
    out.push('"');
    out
}

fn render_json(outcomes: &[TestOutcome]) -> String {
    let (passed, failed) = counts(outcomes);
    let ok = !outcomes.is_empty() && failed == 0;
    let mut out = String::new();
    out.push_str(&format!(
        "{{\"ok\":{},\"passed\":{},\"failed\":{},\"tests\":[",
        ok, passed, failed
    ));
    for (idx, t) in outcomes.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str("{\"file\":");
        out.push_str(&json_string(&t.file));
        out.push_str(",\"name\":");
        out.push_str(&json_string(&t.name));
        out.push_str(&format!(",\"ok\":{},\"exit_code\":", t.ok));
        match t.exit_code {
            Some(code) => out.push_str(&code.to_string()),
            None => out.push_str("null"),
        }
        out.push_str(&format!(",\"timed_out\":{},\"stdout\":", t.timed_out));
        out.push_str(&json_string(&t.stdout));
        out.push_str(",\"stderr\":");
        out.push_str(&json_string(&t.stderr));
        out.push('}');
    }
    out.push_str("]}\n");
    out
}

/// CLI entry point for `loomc test [--format text|json] <file.lm|dir> [...]`.
pub fn cmd_test(args: &[String], loomc_exe: &Path) -> ExitCode {
    let run = match run_suite(args, loomc_exe) {
        Ok(r) => r,
        Err(msg) => {
            eprintln!("error: {}", msg);
            return ExitCode::from(2);
        }
    };
    let output = match run.format {
        ReportFormat::Text => render_text(&run.outcomes),
        ReportFormat::Json => render_json(&run.outcomes),
    };
    print!("{}", output);
    if run.outcomes.is_empty() {
        eprintln!("error: no tests found");
    }
    ExitCode::from(exit_code_for(&run.outcomes) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    static TEST_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let n = TEST_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "loom-testmod-{}-{}-{}",
            std::process::id(),
            tag,
            n
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn outcome(file: &str, name: &str, ok: bool, code: Option<i32>) -> TestOutcome {
        TestOutcome {
            file: file.to_string(),
            name: name.to_string(),
            ok,
            exit_code: code,
            timed_out: false,
            stdout: String::new(),
            stderr: String::new(),
        }
    }

    #[test]
    fn extracts_multiple_tests_and_preserves_shared_declarations() {
        let src = r#"struct Pair { a: int, b: int }
fn helper(x: int) -> int { return x + 1 }

fn main() -> int {
    return 99
}

test "first" {
    let s = "}"
    assert(helper(1) == 2)
}

test "second" {
    /* } comment } */
    // } line comment
    let p = Pair { a: 1, b: 2 }
    assert(p.a == 1)
}
"#;
        let ex = extract_tests(src).unwrap();
        assert_eq!(ex.tests.len(), 2);
        assert_eq!(ex.tests[0].name, "first");
        assert!(ex.tests[0].body.contains("let s = \"}\""));
        assert_eq!(ex.tests[1].name, "second");
        assert!(ex.tests[1].body.contains("/* } comment } */"));
        assert!(ex.tests[1].body.contains("// } line comment"));
        assert!(ex.tests[1].body.contains("let p = Pair { a: 1, b: 2 }"));
        assert!(ex.shared_decls.contains("struct Pair { a: int, b: int }"));
        assert!(ex.shared_decls.contains("fn helper(x: int) -> int { return x + 1 }"));
        assert!(!ex.shared_decls.contains("test \"first\""));
        assert!(!ex.shared_decls.contains("test \"second\""));
        assert!(!ex.shared_decls.contains("fn main() -> int"));
        assert!(!ex.shared_decls.contains("return 99"));
    }

    #[test]
    fn handles_nested_braces_strings_comments_and_extern() {
        let src = r#"extern "C" fn external(x: int) -> int
enum E { A, B }
impl E {
    fn f(self) -> int { return 1 }
}
interface I { fn f(self) -> int; }
struct S { v: int }
fn main() {
    let s = "fn main() { } /* not a comment */"
}
test "nested } in string" {
    let a = "brace } and quote \" still string"
    if true {
        /* } */
        let e = E.A
        let x = match e { E.A => 1, E.B => 2 }
        assert(x == 1)
    }
}
test "second } name" {
    assert(1 == 1)
}
"#;
        let ex = extract_tests(src).unwrap();
        assert_eq!(ex.tests.len(), 2);
        assert_eq!(ex.tests[0].name, "nested } in string");
        assert!(ex.tests[0].body.contains("brace } and quote \\\" still string"));
        assert!(ex.tests[0].body.contains("match e { E.A => 1, E.B => 2 }"));
        assert_eq!(ex.tests[1].name, "second } name");
        assert!(ex.shared_decls.contains("extern \"C\" fn external(x: int) -> int"));
        assert!(ex.shared_decls.contains("enum E { A, B }"));
        assert!(ex.shared_decls.contains("impl E {"));
        assert!(ex.shared_decls.contains("interface I"));
        assert!(ex.shared_decls.contains("struct S"));
        assert!(!ex.shared_decls.contains("fn main()"));
        // No top-level declarations outside tests were dropped.
        let program = synthesize_program(&ex.shared_decls, &ex.tests[0].body);
        assert!(program.contains("extern \"C\" fn external(x: int) -> int"));
        assert!(program.contains("enum E { A, B }"));
        assert!(program.contains("interface I"));
    }

    #[test]
    fn extracts_tests_without_any_decls_or_main() {
        let ex = extract_tests("test \"a\" { assert(1 == 1) }\ntest \"b\" {}\n").unwrap();
        assert_eq!(ex.tests.len(), 2);
        assert_eq!(ex.tests[0].name, "a");
        assert_eq!(ex.tests[1].name, "b");
        assert!(ex.shared_decls.trim().is_empty());
        let program = synthesize_program(&ex.shared_decls, &ex.tests[0].body);
        assert_eq!(
            program,
            "fn main() -> int {\nassert(1 == 1)\n    return 0\n}\n"
        );
    }

    #[test]
    fn ignores_test_like_text_in_comments_and_strings_at_top_level() {
        let src = "// test \"fake\" { }\nfn helper() {}\n/* test \"fake2\" { } */\ntest \"real\" { assert(1 == 1) }\n";
        let ex = extract_tests(src).unwrap();
        assert_eq!(ex.tests.len(), 1);
        assert_eq!(ex.tests[0].name, "real");
        assert!(ex.shared_decls.contains("fn helper() {}"));
    }

    #[test]
    fn preserves_main_helpers_and_removes_only_user_main() {
        let src = "fn main_helper() {}\nfn main() {}\ntest \"t\" { main_helper() }\n";
        let ex = extract_tests(src).unwrap();
        assert!(ex.shared_decls.contains("fn main_helper() {}"));
        assert!(!ex.shared_decls.contains("fn main() {}"));
        let program = synthesize_program(&ex.shared_decls, &ex.tests[0].body);
        assert!(program.contains("fn main_helper() {}"));
        assert!(program.contains("fn main() -> int {"));
        assert_eq!(program.matches("fn main()").count(), 1);
        assert!(program.ends_with("    return 0\n}\n"));
    }

    #[test]
    fn handles_same_line_extern_then_main_and_comment_before_main_name() {
        let src = "extern \"C\" fn ext(x: int) -> int fn main() { return 1 }\ntest \"same line\" { let y = 1 }\n";
        let ex = extract_tests(src).unwrap();
        assert_eq!(ex.tests.len(), 1);
        assert_eq!(ex.tests[0].name, "same line");
        assert!(ex.shared_decls.contains("extern \"C\" fn ext(x: int) -> int"));
        assert!(!ex.shared_decls.contains("return 1"));
        let program = synthesize_program(&ex.shared_decls, &ex.tests[0].body);
        assert_eq!(program.matches("fn main()").count(), 1);

        let ex2 = extract_tests("fn /* doc */ main() {}\ntest \"a\" {}\n").unwrap();
        assert!(!ex2.shared_decls.contains("main()"));
        assert_eq!(synthesize_program(&ex2.shared_decls, &ex2.tests[0].body).matches("fn main()").count(), 1);
    }

    #[test]
    fn reports_malformed_tests_and_declarations() {
        assert!(extract_tests("test { }").unwrap_err().contains("string literal"));
        assert!(extract_tests("test \"a\" ( )").is_err());
        assert!(extract_tests("test \"a\" { let x = \"unterminated }").is_err());
        assert!(extract_tests("fn broken() {").is_err());
        assert!(extract_tests("/* unterminated").is_err());
    }

    #[test]
    fn parses_cli_and_rejects_bad_options() {
        let cli = parse_cli(&[
            "--format".into(),
            "json".into(),
            "a.lm".into(),
            "dir".into(),
        ])
        .unwrap();
        assert_eq!(cli.format, ReportFormat::Json);
        assert_eq!(cli.paths, vec![PathBuf::from("a.lm"), PathBuf::from("dir")]);
        assert_eq!(
            parse_cli(&["--format".into(), "text".into(), "a.lm".into()])
                .unwrap()
                .format,
            ReportFormat::Text
        );
        assert!(parse_cli(&[]).unwrap_err().contains("usage"));
        assert!(parse_cli(&["--format".into()]).unwrap_err().contains("--format"));
        assert!(parse_cli(&["--format".into(), "xml".into(), "a.lm".into()])
            .unwrap_err()
            .contains("invalid --format"));
        assert!(parse_cli(&["--bogus".into(), "a.lm".into()])
            .unwrap_err()
            .contains("unknown option"));
    }

    #[test]
    fn discovers_files_deterministically_and_filters_lm() {
        let dir = temp_dir("discover");
        let sub = dir.join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(dir.join("b.lm"), "test \"b\" {}\n").unwrap();
        fs::write(dir.join("a.lm"), "test \"a\" {}\n").unwrap();
        fs::write(dir.join("ignore.txt"), "test \"x\" {}\n").unwrap();
        fs::write(sub.join("c.lm"), "test \"c\" {}\n").unwrap();
        fs::write(sub.join("d.LM"), "test \"d\" {}\n").unwrap();

        let files = discover_files(&[dir.clone()]).unwrap();
        assert_eq!(files, vec![dir.join("a.lm"), dir.join("b.lm"), sub.join("c.lm")]);
        let dup = discover_files(&[dir.join("b.lm"), dir.clone(), dir.join("a.lm")]).unwrap();
        assert_eq!(dup, vec![dir.join("a.lm"), dir.join("b.lm"), sub.join("c.lm")]);
        assert!(discover_files(&[dir.join("missing.lm")])
            .unwrap_err()
            .contains("does not exist"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn text_report_and_exit_codes() {
        let outcomes = vec![
            outcome("a.lm", "one", true, Some(0)),
            outcome("b.lm", "two", false, Some(1)),
        ];
        assert_eq!(
            render_text(&outcomes),
            "test a.lm::one ... ok\ntest b.lm::two ... FAILED\ntest result: FAILED. 1 passed; 1 failed\n"
        );
        assert_eq!(exit_code_for(&outcomes), 1);
        assert_eq!(exit_code_for(&outcomes[..1]), 0);
        assert_eq!(exit_code_for(&[]), 2);

        let all_ok = vec![outcome("a.lm", "one", true, Some(0))];
        assert_eq!(
            render_text(&all_ok),
            "test a.lm::one ... ok\ntest result: ok. 1 passed; 0 failed\n"
        );
        assert_eq!(
            render_text(&[]),
            "test result: FAILED. 0 passed; 0 failed\n"
        );
    }

    #[test]
    fn json_report_is_valid_and_escapes_content() {
        let outcomes = vec![
            TestOutcome {
                file: "dir\\a.lm".to_string(),
                name: "quotes \" and \\ slash".to_string(),
                ok: true,
                exit_code: Some(0),
                timed_out: false,
                stdout: "hi \"x\"\t\n".to_string(),
                stderr: String::new(),
            },
            TestOutcome {
                file: "b.lm".to_string(),
                name: "fails".to_string(),
                ok: false,
                exit_code: None,
                timed_out: true,
                stdout: String::new(),
                stderr: "ctrl\u{01}\r\n".to_string(),
            },
        ];
        let json = render_json(&outcomes);
        assert_eq!(
            json,
            "{\"ok\":false,\"passed\":1,\"failed\":1,\"tests\":[{\"file\":\"dir\\\\a.lm\",\"name\":\"quotes \\\" and \\\\ slash\",\"ok\":true,\"exit_code\":0,\"timed_out\":false,\"stdout\":\"hi \\\"x\\\"\\t\\n\",\"stderr\":\"\"},{\"file\":\"b.lm\",\"name\":\"fails\",\"ok\":false,\"exit_code\":null,\"timed_out\":true,\"stdout\":\"\",\"stderr\":\"ctrl\\u0001\\r\\n\"}]}\n"
        );
        assert!(!json.contains("\n\n"));

        let all_ok = vec![outcome("a.lm", "ok", true, Some(0))];
        let json_ok = render_json(&all_ok);
        assert!(json_ok.starts_with("{\"ok\":true,\"passed\":1,\"failed\":0,\"tests\":["));
        assert_eq!(
            render_json(&[]),
            "{\"ok\":false,\"passed\":0,\"failed\":0,\"tests\":[]}\n"
        );
    }

    #[test]
    fn run_suite_with_no_tests_never_spawns_loomc() {
        let dir = temp_dir("notests");
        let file = dir.join("empty.lm");
        fs::write(&file, "fn helper() {}\nfn main() {}\n").unwrap();
        let run = run_suite(
            &[file.to_string_lossy().to_string()],
            Path::new("this-loomc-does-not-exist"),
        )
        .unwrap();
        assert_eq!(run.format, ReportFormat::Text);
        assert!(run.outcomes.is_empty());
        assert_eq!(exit_code_for(&run.outcomes), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn run_suite_reports_missing_paths_and_malformed_sources() {
        let dir = temp_dir("errors");
        let bad = dir.join("bad.lm");
        fs::write(&bad, "test \"a\" { let x = \"unterminated }\n").unwrap();
        assert!(run_suite(
            &[bad.to_string_lossy().to_string()],
            Path::new("this-loomc-does-not-exist")
        )
        .unwrap_err()
        .contains("failed to parse tests"));
        assert!(run_suite(
            &[dir.join("missing.lm").to_string_lossy().to_string()],
            Path::new("this-loomc-does-not-exist")
        )
        .unwrap_err()
        .contains("does not exist"));
        let _ = fs::remove_dir_all(&dir);
    }
}

//! Multi-file module loader, name resolution, visibility checks, and
//! deterministic module-name mangling (M5.1).

use crate::ast::{
    Diagnostic, Expr, ExternDecl, Func, ImportDecl, ModuleMeta, Program, Span, Stmt, Type,
};
use crate::lexer;
use crate::parser;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// SHA-256 (self-contained; loomc has no external crates)
// ---------------------------------------------------------------------------

const K256: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
    0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
    0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
    0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
    0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
    0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
    0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
    0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
    0xc67178f2,
];

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c,
        0x1f83d9ab, 0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K256[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = String::with_capacity(64);
    for v in h {
        out.push_str(&format!("{:08x}", v));
    }
    out
}

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

pub fn display_rel(path: &Path, cwd: &Path) -> String {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    };
    let canon_abs = fs::canonicalize(&abs).unwrap_or(abs);
    let canon_cwd = fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let rel = match canon_abs.strip_prefix(&canon_cwd) {
        Ok(r) => r.to_path_buf(),
        Err(_) => canon_abs.clone(),
    };
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    let joined = parts.join("/");
    if canon_abs.starts_with(&canon_cwd) {
        return joined;
    }
    let raw = canon_abs.to_string_lossy().replace('\\', "/");
    let trimmed = raw.strip_prefix("//?/").unwrap_or(&raw);
    if trimmed.len() >= 2 && trimmed.as_bytes()[1] == b':' {
        trimmed.to_string()
    } else {
        joined
    }
}

fn is_drive_prefixed(raw: &str) -> bool {
    raw.contains(':')
}

/// Validate import path syntax and return (is_relative, segments).
/// Every returned segment is either "." / ".." (relative only) or a valid name.
fn validate_import_path(raw: &str) -> Result<(bool, Vec<String>), String> {
    if raw.is_empty() {
        return Err("empty import path".to_string());
    }
    if raw.contains('\\') {
        return Err("backslash separators are not allowed; use '/'".to_string());
    }
    if raw.contains('\0') {
        return Err("import path contains NUL".to_string());
    }
    if raw.starts_with('/') {
        return Err("absolute import paths are not allowed".to_string());
    }
    if is_drive_prefixed(raw) {
        return Err("drive-prefixed import paths are not allowed".to_string());
    }
    let relative = raw.starts_with("./") || raw.starts_with("../");
    let mut segs = Vec::new();
    let mut names = 0usize;
    for seg in raw.split('/') {
        if seg.is_empty() {
            return Err("empty path segment".to_string());
        }
        if seg == "." {
            if !relative {
                return Err("invalid '.' segment in project import".to_string());
            }
            continue;
        }
        if seg == ".." {
            if !relative {
                return Err("'..' segment is not allowed in project import".to_string());
            }
            segs.push("..".to_string());
            continue;
        }
        if seg.contains('.') {
            return Err("module paths omit the '.lm' extension and may not contain '.'".to_string());
        }
        names += 1;
        segs.push(seg.to_string());
    }
    if names == 0 {
        return Err("import path has no module name".to_string());
    }
    Ok((relative, segs))
}

fn local_name_from_path(raw: &str) -> String {
    raw.rsplit('/').next().unwrap_or(raw).to_string()
}

fn rel_components(canonical_rel: &str) -> Vec<String> {
    canonical_rel
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

pub struct ResolveOptions<'a> {
    pub project_root: &'a Path,
    /// Directory used to resolve relative imports of the root module when the
    /// root source lives outside the project tree (used by `loomc test`).
    pub root_relative_base: Option<&'a Path>,
}

/// Resolve an import path from an importer module.
/// Returns (canonical disk path, canonical module path relative to project root).
fn resolve_import(
    raw: &str,
    importer_canonical: &str,
    is_root: bool,
    opts: &ResolveOptions,
) -> Result<(PathBuf, String), String> {
    let (relative, segs) = validate_import_path(raw)?;
    let mut base: Vec<String> = Vec::new();
    if relative {
        if is_root {
            if let Some(base_abs) = opts.root_relative_base {
                let canon_root =
                    fs::canonicalize(opts.project_root).unwrap_or_else(|_| opts.project_root.to_path_buf());
                let canon_base = fs::canonicalize(base_abs).unwrap_or_else(|_| base_abs.to_path_buf());
                match canon_base.strip_prefix(&canon_root) {
                    Ok(rel) => {
                        let parts: Vec<String> = rel
                            .components()
                            .map(|c| c.as_os_str().to_string_lossy().to_string())
                            .collect();
                        base = parts;
                    }
                    Err(_) => {
                        return Err("relative import base escapes project root".to_string());
                    }
                }
            }
        } else {
            let comps = rel_components(importer_canonical);
            base = comps[..comps.len().saturating_sub(1)].to_vec();
        }
    }
    let mut out_comps: Vec<String> = Vec::new();
    if relative {
        out_comps.extend(base);
        for seg in &segs {
            if seg == ".." {
                if out_comps.pop().is_none() {
                    return Err("relative import escapes the project root".to_string());
                }
            } else if seg != "." {
                out_comps.push(seg.clone());
            }
        }
    } else {
        out_comps.extend(segs.iter().cloned());
    }
    if out_comps.is_empty() {
        return Err("import path has no module name".to_string());
    }
    let mut rel_path = out_comps.join("/");
    rel_path.push_str(".lm");
    let mut candidate = opts.project_root.to_path_buf();
    for c in &out_comps[..out_comps.len() - 1] {
        candidate.push(c);
    }
    let last = out_comps.last().unwrap();
    candidate.push(format!("{}.lm", last));
    let meta = match fs::metadata(&candidate) {
        Ok(m) => m,
        Err(_) => return Err(format!("module '{}' not found", raw)),
    };
    if !meta.is_file() {
        return Err(format!("module '{}' is not a regular file", raw));
    }
    let canon_root =
        fs::canonicalize(opts.project_root).unwrap_or_else(|_| opts.project_root.to_path_buf());
    let canon_target = match fs::canonicalize(&candidate) {
        Ok(p) => p,
        Err(e) => return Err(format!("cannot resolve module '{}': {}", raw, e)),
    };
    let stripped = match canon_target.strip_prefix(&canon_root) {
        Ok(r) => r,
        Err(_) => return Err(format!("module '{}' escapes the project root", raw)),
    };
    let canonical = stripped
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect::<Vec<_>>()
        .join("/");
    if canonical.is_empty() {
        return Err(format!("module '{}' has an invalid canonical path", raw));
    }
    Ok((canon_target, canonical))
}

// ---------------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ResolvedImport {
    pub local: String,
    pub target: usize,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ModuleUnit {
    pub id: usize,
    pub canonical: String,
    pub display: String,
    pub is_root: bool,
    pub program: Program,
    pub imports: Vec<ResolvedImport>,
    pub hash_prefix: String,
}

#[derive(Debug, Clone)]
pub struct Loaded {
    pub modules: Vec<ModuleUnit>,
    pub root_id: usize,
    pub hash_width: usize,
}

pub enum LoadFailure {
    Diagnostics(Vec<Diagnostic>),
    Cli(String),
}

struct RawModule {
    canonical: String,
    display: String,
    is_root: bool,
    program: Program,
    imports: Vec<ResolvedImport>,
}

struct Loader<'a> {
    opts: ResolveOptions<'a>,
    cwd: &'a Path,
    root_disk: PathBuf,
    modules: Vec<RawModule>,
    disk_to_id: HashMap<PathBuf, usize>,
    case_map: BTreeMap<String, String>,
    stack: Vec<usize>,
    state: Vec<u8>,
    root_relative_base_done: bool,
}

impl<'a> Loader<'a> {
    fn diag(
        &self,
        code: &'static str,
        msg: impl Into<String>,
        module_id: usize,
        span: Span,
    ) -> Diagnostic {
        Diagnostic::new(code, msg, &self.modules[module_id].display, span)
    }

    fn chain(&self, start_pos: usize, target: usize) -> String {
        let mut parts: Vec<String> = Vec::new();
        for &id in &self.stack[start_pos..] {
            parts.push(self.modules[id].canonical.clone());
        }
        parts.push(self.modules[target].canonical.clone());
        parts.join(" -> ")
    }

    fn load_one(
        &mut self,
        disk_path: PathBuf,
        canonical: String,
        is_root: bool,
        display: String,
        import_site: Option<(String, Span, String)>,
    ) -> Result<usize, LoadFailure> {
        let bytes = match fs::read(&disk_path) {
            Ok(b) => b,
            Err(e) => {
                if is_root {
                    return Err(LoadFailure::Cli(format!(
                        "error: failed to read '{}': {}",
                        display, e
                    )));
                }
                if let Some((pfile, span, raw)) = import_site {
                    let d = Diagnostic::new(
                        "E0603",
                        format!("cannot import \"{}\": failed to read module: {}", raw, e),
                        pfile,
                        span,
                    );
                    return Err(LoadFailure::Diagnostics(vec![d]));
                }
                return Err(LoadFailure::Cli(format!(
                    "error: failed to read module '{}': {}",
                    display, e
                )));
            }
        };
        let source = match String::from_utf8(bytes) {
            Ok(s) => s,
            Err(_) => {
                let d = Diagnostic::new(
                    "E0001",
                    "source file is not valid UTF-8",
                    &display,
                    Span { line: 1, col: 1 },
                );
                return Err(LoadFailure::Diagnostics(vec![d]));
            }
        };
        let tokens = match lexer::lex(&source, &display) {
            Ok(t) => t,
            Err(diags) => return Err(LoadFailure::Diagnostics(diags)),
        };
        let program = match parser::parse_raw_module(&tokens, &display, 0) {
            Ok(p) => p,
            Err(diags) => return Err(LoadFailure::Diagnostics(diags)),
        };
        let id = self.modules.len();
        self.modules.push(RawModule {
            canonical: canonical.clone(),
            display,
            is_root,
            program,
            imports: Vec::new(),
        });
        self.state.push(1);
        self.stack.push(id);
        self.disk_to_id.insert(disk_path, id);

        let imports = self.modules[id].program.imports.clone();
        let mut resolved: Vec<ResolvedImport> = Vec::new();
        let mut local_targets: BTreeMap<String, (usize, Span)> = BTreeMap::new();
        for imp in &imports {
            let raw = imp.path.as_str();
            let local = local_name_from_path(raw);
            let (target_disk, target_canonical) = match resolve_import(
                raw,
                &canonical,
                is_root,
                &self.opts,
            ) {
                Ok(v) => v,
                Err(msg) => {
                    return Err(LoadFailure::Diagnostics(vec![self.diag(
                        "E0603",
                        format!("cannot import \"{}\": {}", raw, msg),
                        id,
                        imp.span,
                    )]));
                }
            };
            // Case collision across distinct canonical module paths.
            let lower = target_canonical.to_ascii_lowercase();
            if let Some(prev) = self.case_map.get(&lower) {
                if prev != &target_canonical {
                    return Err(LoadFailure::Diagnostics(vec![self.diag(
                        "E0603",
                        format!(
                            "module path case collision: '{}' and '{}'",
                            prev, target_canonical
                        ),
                        id,
                        imp.span,
                    )]));
                }
            }
            let root_disk_identity = self.root_disk.clone();
            let target_id = if target_disk == root_disk_identity {
                self.disk_to_id[&root_disk_identity]
            } else if let Some(&existing) = self.disk_to_id.get(&target_disk) {
                if self.state[existing] == 1 {
                    let pos = self.stack.iter().position(|&x| x == existing).unwrap_or(0);
                    let chain = self.chain(pos, existing);
                    return Err(LoadFailure::Diagnostics(vec![self.diag(
                        "E0601",
                        format!("import cycle detected: {}", chain),
                        id,
                        imp.span,
                    )]));
                }
                existing
            } else {
                self.case_map
                    .entry(lower.clone())
                    .or_insert_with(|| target_canonical.clone());
                let display = display_rel(&target_disk, self.cwd);
                let parent_display = self.modules[id].display.clone();
                let child = self.load_one(
                    target_disk,
                    target_canonical.clone(),
                    false,
                    display,
                    Some((parent_display, imp.span, raw.to_string())),
                )?;
                if self.state[id] != 1 {
                    // defensive: current node is still on stack
                }
                child
            };
            // Cycle back-edge to any module still on the DFS stack.
            if self.state[target_id] == 1 {
                let pos = self.stack.iter().position(|&x| x == target_id).unwrap_or(0);
                let chain = self.chain(pos, target_id);
                return Err(LoadFailure::Diagnostics(vec![self.diag(
                    "E0601",
                    format!("import cycle detected: {}", chain),
                    id,
                    imp.span,
                )]));
            }
            if let Some((prev, _)) = local_targets.get(&local) {
                if *prev != target_id {
                    return Err(LoadFailure::Diagnostics(vec![self.diag(
                        "E0103",
                        format!(
                            "duplicate import binding '{}' resolves to two modules",
                            local
                        ),
                        id,
                        imp.span,
                    )]));
                }
                continue;
            }
            local_targets.insert(local.clone(), (target_id, imp.span));
            resolved.push(ResolvedImport {
                local,
                target: target_id,
                span: imp.span,
            });
        }
        self.modules[id].imports = resolved;
        self.stack.pop();
        self.state[id] = 2;
        Ok(id)
    }
}

fn compute_emission_order(modules: &[RawModule], root_id: usize) -> Vec<usize> {
    let n = modules.len();
    let mut emitted = vec![false; n];
    let mut order = Vec::with_capacity(n);
    while order.len() < n {
        let mut best: Option<(usize, &[u8])> = None;
        for (i, m) in modules.iter().enumerate() {
            if emitted[i] || i == root_id {
                continue;
            }
            let deps_ok = m
                .imports
                .iter()
                .all(|imp| emitted[imp.target] || imp.target == i);
            if deps_ok {
                let key = m.canonical.as_bytes();
                if best.map(|(_, bk)| key < bk).unwrap_or(true) {
                    best = Some((i, key));
                }
            }
        }
        if let Some((i, _)) = best {
            emitted[i] = true;
            order.push(i);
        } else {
            // Should be unreachable when cycles were rejected; fall back to remaining order.
            for i in 0..n {
                if !emitted[i] && i != root_id {
                    emitted[i] = true;
                    order.push(i);
                }
            }
            break;
        }
    }
    emitted[root_id] = true;
    order.push(root_id);
    order
}

fn replace_module_ids(
    program: &mut Program,
    emit_id: usize,
    canonical: &str,
    display: &str,
    is_root: bool,
) {
    for f in &mut program.functions {
        f.module = emit_id;
    }
    for d in &mut program.structs {
        d.module = emit_id;
    }
    for m in &mut program.methods {
        m.func.module = emit_id;
    }
    for e in &mut program.externs {
        e.module = emit_id;
    }
    program.modules = vec![ModuleMeta {
        id: emit_id,
        canonical: canonical.to_string(),
        file: display.to_string(),
        is_root,
    }];
}

pub fn load_project(
    root_arg: &Path,
    cwd: &Path,
    opts: ResolveOptions,
) -> Result<Loaded, LoadFailure> {
    let root_abs = if root_arg.is_absolute() {
        root_arg.to_path_buf()
    } else {
        cwd.join(root_arg)
    };
    let root_disk = match fs::canonicalize(&root_abs) {
        Ok(p) => p,
        Err(e) => {
            return Err(LoadFailure::Cli(format!(
                "error: failed to read '{}': {}",
                root_arg.display(),
                e
            )));
        }
    };
    let root_display = display_rel(&root_disk, cwd);
    let mut loader = Loader {
        opts,
        cwd,
        root_disk: root_disk.clone(),
        modules: Vec::new(),
        disk_to_id: HashMap::new(),
        case_map: BTreeMap::new(),
        stack: Vec::new(),
        state: Vec::new(),
        root_relative_base_done: false,
    };
    let root_id = match loader.load_one(
        root_disk.clone(),
        "<root>".to_string(),
        true,
        root_display,
        None,
    ) {
        Ok(id) => id,
        Err(e) => return Err(e),
    };
    let _ = loader.root_relative_base_done;
    let order = compute_emission_order(&loader.modules, root_id);

    // Compute hash prefixes and widening.
    let mut widths = [12usize, 16, 24, 32, 64];
    let hashes: Vec<String> = loader
        .modules
        .iter()
        .map(|m| {
            if m.is_root {
                String::new()
            } else {
                sha256_hex(m.canonical.as_bytes())
            }
        })
        .collect();
    let mut hash_width = 12usize;
    let mut ok_width = false;
    for w in widths.iter().copied() {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut collide = false;
        for (i, m) in loader.modules.iter().enumerate() {
            if m.is_root {
                continue;
            }
            let p = &hashes[i][..w];
            if !seen.insert(p) {
                collide = true;
                break;
            }
        }
        if !collide {
            hash_width = w;
            ok_width = true;
            break;
        }
    }
    if !ok_width {
        hash_width = 64;
    }
    let _ = &mut widths;

    let old_to_new: HashMap<usize, usize> = order
        .iter()
        .enumerate()
        .map(|(new_id, &old_id)| (old_id, new_id))
        .collect();

    let mut modules = Vec::with_capacity(order.len());
    for (new_id, &old_id) in order.iter().enumerate() {
        let raw = &loader.modules[old_id];
        let hash_prefix = if raw.is_root {
            String::new()
        } else {
            hashes[old_id][..hash_width].to_string()
        };
        let mut program = raw.program.clone();
        replace_module_ids(
            &mut program,
            new_id,
            &raw.canonical,
            &raw.display,
            raw.is_root,
        );
        let imports = raw
            .imports
            .iter()
            .map(|r| ResolvedImport {
                local: r.local.clone(),
                target: old_to_new[&r.target],
                span: r.span,
            })
            .collect();
        modules.push(ModuleUnit {
            id: new_id,
            canonical: raw.canonical.clone(),
            display: raw.display.clone(),
            is_root: raw.is_root,
            program,
            imports,
            hash_prefix,
        });
    }
    let root_id_new = old_to_new[&root_id];
    Ok(Loaded {
        modules,
        root_id: root_id_new,
        hash_width,
    })
}

// ---------------------------------------------------------------------------
// Merge: name resolution, visibility, mangling
// ---------------------------------------------------------------------------

struct ModTables {
    types: BTreeMap<String, bool>,
    fns: BTreeMap<String, bool>,
    externs: BTreeMap<String, bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Want {
    Type,
    TypeOrFn,
    FnOrExtern,
}

struct Merger<'a> {
    loaded: &'a Loaded,
    tables: &'a [ModTables],
    module_idx: usize,
    imports: BTreeMap<String, usize>,
    app_key_map: BTreeMap<String, String>,
    diags: Vec<Diagnostic>,
}

impl<'a> Merger<'a> {
    fn module(&self, id: usize) -> &'a ModuleUnit {
        &self.loaded.modules[id]
    }

    fn gname(&self, module: usize, name: &str) -> String {
        let m = self.module(module);
        if m.is_root {
            name.to_string()
        } else {
            format!("loom_mod_{}_{}", m.hash_prefix, name)
        }
    }

    fn file(&self) -> &str {
        &self.module(self.module_idx).display
    }

    fn err(&mut self, code: &'static str, msg: impl Into<String>, span: Span) {
        let d = Diagnostic::new(code, msg, self.file(), span);
        self.diags.push(d);
    }

    fn resolve_qualified(&mut self, q: &str, want: Want, span: Span) -> Option<String> {
        let rest = q.strip_prefix("@mod:")?;
        let (local, sym) = rest.split_once('.')?;
        let target = match self.imports.get(local) {
            Some(&t) => t,
            None => {
                self.err(
                    "E0102",
                    format!("unknown module '{}'", local),
                    span,
                );
                return None;
            }
        };
        let table = &self.tables[target];
        let (exists, is_pub) = match want {
            Want::Type => match table.types.get(sym) {
                Some(p) => (true, *p),
                None => (false, false),
            },
            Want::TypeOrFn => {
                if let Some(p) = table.types.get(sym) {
                    (true, *p)
                } else if let Some(p) = table.fns.get(sym) {
                    (true, *p)
                } else {
                    (false, false)
                }
            }
            Want::FnOrExtern => {
                if let Some(p) = table.fns.get(sym) {
                    (true, *p)
                } else if let Some(p) = table.externs.get(sym) {
                    (true, *p)
                } else {
                    (false, false)
                }
            }
        };
        if !exists {
            let what = match want {
                Want::Type => "type",
                Want::TypeOrFn => "item",
                Want::FnOrExtern => "function",
            };
            self.err(
                "E0102",
                format!("undefined {} '{}.{}'", what, local, sym),
                span,
            );
            return None;
        }
        if !is_pub {
            let what = match want {
                Want::Type => "type",
                Want::TypeOrFn => "item",
                Want::FnOrExtern => "function",
            };
            self.err(
                "E0602",
                format!(
                    "{} '{}.{}' is private to module '{}'",
                    what, local, sym, self.module(target).canonical
                ),
                span,
            );
            return None;
        }
        if want == Want::FnOrExtern && table.fns.contains_key(sym) {
            Some(self.gname(target, sym))
        } else if want == Want::FnOrExtern && table.externs.contains_key(sym) {
            Some(sym.to_string())
        } else {
            Some(self.gname(target, sym))
        }
    }

    fn rewrite_type(&mut self, ty: &mut Type, typarams: &HashSet<String>, span: Span) {
        match ty {
            Type::Struct(name) => {
                if name.starts_with("@mod:") {
                    let q = name.clone();
                    if let Some(n) = self.resolve_qualified(&q, Want::Type, span) {
                        *name = n;
                    }
                } else if name.starts_with('@') {
                    if let Some(new_key) = self.app_key_map.get(name) {
                        *name = new_key.clone();
                    }
                } else if typarams.contains(name) {
                    // generic parameter
                } else if self.tables[self.module_idx].types.contains_key(name) {
                    *name = self.gname(self.module_idx, name);
                }
            }
            Type::Vec(inner) => self.rewrite_type(inner, typarams, span),
            Type::Borrow(_, inner) => self.rewrite_type(inner, typarams, span),
            _ => {}
        }
    }

    fn rewrite_bound(&mut self, bound: &mut String, span: Span) {
        if bound.starts_with("@mod:") {
            let q = bound.clone();
            if let Some(n) = self.resolve_qualified(&q, Want::Type, span) {
                *bound = n;
            }
        } else if self.tables[self.module_idx].types.contains_key(bound) {
            *bound = self.gname(self.module_idx, bound);
        }
    }

    fn rewrite_owner_name(&mut self, name: &mut String, typarams: &HashSet<String>, span: Span) {
        if name.starts_with("@mod:") {
            let q = name.clone();
            if let Some(n) = self.resolve_qualified(&q, Want::Type, span) {
                *name = n;
            }
        } else if name.starts_with('@') {
            if let Some(new_key) = self.app_key_map.get(name) {
                *name = new_key.clone();
            }
        } else if !typarams.contains(name) && self.tables[self.module_idx].types.contains_key(name)
        {
            *name = self.gname(self.module_idx, name);
        }
    }

    fn rewrite_expr(&mut self, e: &mut Expr, typarams: &HashSet<String>) {
        match e {
            Expr::Match { value, arms, .. } => {
                self.rewrite_expr(value, typarams);
                for arm in arms {
                    let sp = arm.span;
                    if let Some(owner) = &mut arm.owner {
                        self.rewrite_owner_name(owner, typarams, sp);
                    }
                    self.rewrite_stmts(&mut arm.body, typarams);
                }
            }
            Expr::Try { value, .. } => self.rewrite_expr(value, typarams),
            Expr::Block { body, .. } => self.rewrite_stmts(body, typarams),
            Expr::IntLit(_) | Expr::FloatLit(_) | Expr::BoolLit(_) | Expr::StringLit(_) | Expr::UnitLit => {}
            Expr::Ident(name, span) => {
                let sp = *span;
                if name.starts_with("@mod:") {
                    let q = name.clone();
                    if let Some(n) = self.resolve_qualified(&q, Want::TypeOrFn, sp) {
                        *name = n;
                    }
                } else if name.starts_with('@') {
                    if let Some(new_key) = self.app_key_map.get(name) {
                        *name = new_key.clone();
                    }
                } else if !typarams.contains(name)
                    && self.tables[self.module_idx].types.contains_key(name)
                {
                    // Enum type used as variant-constructor receiver.
                    *name = self.gname(self.module_idx, name);
                }
            }
            Expr::Unary { expr, .. } => self.rewrite_expr(expr, typarams),
            Expr::Binary { left, right, .. } => {
                self.rewrite_expr(left, typarams);
                self.rewrite_expr(right, typarams);
            }
            Expr::Call { callee, args, span } => {
                let sp = *span;
                if callee.starts_with("@mod:") {
                    let q = callee.clone();
                    if let Some(n) = self.resolve_qualified(&q, Want::FnOrExtern, sp) {
                        *callee = n;
                    }
                } else if callee.starts_with('@') {
                    if let Some(new_key) = self.app_key_map.get(callee) {
                        *callee = new_key.clone();
                    }
                } else if self.tables[self.module_idx].externs.contains_key(callee) {
                    // C symbol stays unchanged.
                } else if self.tables[self.module_idx].fns.contains_key(callee) {
                    *callee = self.gname(self.module_idx, callee);
                }
                for a in args {
                    self.rewrite_expr(&mut a.expr, typarams);
                }
            }
            Expr::Field { base, .. } => self.rewrite_expr(base, typarams),
            Expr::MethodCall { receiver, args, .. } => {
                self.rewrite_expr(receiver, typarams);
                for a in args {
                    self.rewrite_expr(&mut a.expr, typarams);
                }
            }
            Expr::StructLit { name, fields, span } => {
                let sp = *span;
                let needs_rewrite = name.starts_with("@mod:")
                    || name.starts_with('@')
                    || (!typarams.contains(name)
                        && self.tables[self.module_idx].types.contains_key(name));
                if needs_rewrite {
                    self.rewrite_owner_name(name, typarams, sp);
                }
                for (_, v, _) in fields {
                    self.rewrite_expr(v, typarams);
                }
            }
            Expr::Index { base, index, .. } => {
                self.rewrite_expr(base, typarams);
                self.rewrite_expr(index, typarams);
            }
            Expr::VecNew { elem, span } => {
                let sp = *span;
                self.rewrite_type(elem, typarams, sp);
            }
        }
    }

    fn rewrite_stmts(&mut self, stmts: &mut [Stmt], typarams: &HashSet<String>) {
        for stmt in stmts {
            match stmt {
                Stmt::Spawn { body, captures, span, .. } => {
                    let sp = *span;
                    for p in captures {
                        self.rewrite_type(&mut p.ty, typarams, sp);
                    }
                    self.rewrite_stmts(body, typarams);
                }
                Stmt::Select { arms, fallback, .. } => {
                    for arm in arms {
                        self.rewrite_stmts(&mut arm.body, typarams);
                    }
                    if let Some(fb) = fallback {
                        self.rewrite_stmts(fb, typarams);
                    }
                }
                Stmt::Let { ty, init, span, .. } => {
                    let sp = *span;
                    if let Some(t) = ty {
                        self.rewrite_type(t, typarams, sp);
                    }
                    if let Some(e) = init {
                        self.rewrite_expr(e, typarams);
                    }
                }
                Stmt::Assign { target, value, .. } => {
                    self.rewrite_expr(target, typarams);
                    self.rewrite_expr(value, typarams);
                }
                Stmt::Return { value, .. } => {
                    if let Some(e) = value {
                        self.rewrite_expr(e, typarams);
                    }
                }
                Stmt::If { cond, then_body, else_body, .. } => {
                    self.rewrite_expr(cond, typarams);
                    self.rewrite_stmts(then_body, typarams);
                    self.rewrite_stmts(else_body, typarams);
                }
                Stmt::While { cond, body, .. } => {
                    self.rewrite_expr(cond, typarams);
                    self.rewrite_stmts(body, typarams);
                }
                Stmt::For { iter, body, .. } => {
                    self.rewrite_expr(iter, typarams);
                    self.rewrite_stmts(body, typarams);
                }
                Stmt::Defer { body, .. } => self.rewrite_stmts(body, typarams),
                Stmt::Break { .. } | Stmt::Continue { .. } => {}
                Stmt::ExprStmt { expr, .. } => self.rewrite_expr(expr, typarams),
            }
        }
    }

    fn rewrite_func(&mut self, f: &mut Func, is_method: bool) {
        let typarams: HashSet<String> = f.generics.iter().cloned().collect();
        let span = f.span;
        if !is_method {
            f.name = self.gname(self.module_idx, &f.name);
        }
        for (_, bound) in &mut f.bounds {
            self.rewrite_bound(bound, span);
        }
        for p in &mut f.params {
            self.rewrite_type(&mut p.ty, &typarams, p.span);
        }
        self.rewrite_type(&mut f.ret, &typarams, span);
        self.rewrite_stmts(&mut f.body, &typarams);
    }
}

/// Merge all loaded modules into one validated Program with deterministic
/// mangled names. Returns E0602/E0103/E0104/E0102 diagnostics before typecheck.
pub fn merge(loaded: &Loaded) -> Result<Program, Vec<Diagnostic>> {
    let mut tables: Vec<ModTables> = Vec::new();
    for m in &loaded.modules {
        let mut t = ModTables {
            types: BTreeMap::new(),
            fns: BTreeMap::new(),
            externs: BTreeMap::new(),
        };
        for d in &m.program.structs {
            t.types.entry(d.name.clone()).or_insert(d.is_pub);
        }
        for f in &m.program.functions {
            t.fns.entry(f.name.clone()).or_insert(f.is_pub);
        }
        for e in &m.program.externs {
            t.externs.entry(e.name.clone()).or_insert(e.is_pub);
        }
        tables.push(t);
    }

    let mut diags: Vec<Diagnostic> = Vec::new();
    let mut functions: Vec<Func> = Vec::new();
    let mut structs: Vec<crate::ast::StructDecl> = Vec::new();
    let mut methods: Vec<crate::ast::MethodDecl> = Vec::new();
    let mut externs: Vec<ExternDecl> = Vec::new();
    let mut interfaces: BTreeSet<String> = BTreeSet::new();
    let mut applications: BTreeMap<String, (String, Vec<Type>, Span)> = BTreeMap::new();

    for (mid, munit) in loaded.modules.iter().enumerate() {
        // Local top-level names for import binding collision checks.
        let local_names: BTreeSet<String> = tables[mid]
            .types
            .keys()
            .chain(tables[mid].fns.keys())
            .chain(tables[mid].externs.keys())
            .cloned()
            .collect();
        let mut import_map: BTreeMap<String, usize> = BTreeMap::new();
        for imp in &munit.imports {
            if local_names.contains(&imp.local) {
                diags.push(Diagnostic::new(
                    "E0103",
                    format!(
                        "import binding '{}' collides with a local top-level item",
                        imp.local
                    ),
                    &munit.display,
                    imp.span,
                ));
            }
            import_map.entry(imp.local.clone()).or_insert(imp.target);
        }
        // Imports declared but dropped by duplicate resolution (same binding)
        // already collapse in munit.imports to one entry.
        let _ = &munit.program.imports;

        // Non-root modules may not define fn main.
        if !munit.is_root {
            for f in &munit.program.functions {
                if f.name == "main" {
                    diags.push(Diagnostic::new(
                        "E0104",
                        "only the root module may define 'fn main'",
                        &munit.display,
                        f.span,
                    ));
                }
            }
        }
        // Reserved runtime names (before prefixing hides them).
        for f in &munit.program.functions {
            if f.name.starts_with("LoomNative")
                || f.name.starts_with("LoomTask")
                || f.name == "chan"
            {
                diags.push(Diagnostic::new(
                    "E0101",
                    "reserved runtime name",
                    &munit.display,
                    f.span,
                ));
            }
            if tables[mid].externs.contains_key(&f.name) {
                diags.push(Diagnostic::new(
                    "E0103",
                    "duplicate function",
                    &munit.display,
                    f.span,
                ));
            }
        }
        for e in &munit.program.externs {
            if e.name.starts_with("LoomNative")
                || e.name.starts_with("LoomTask")
                || matches!(e.name.as_str(), "chan" | "main")
            {
                diags.push(Diagnostic::new(
                    "E0101",
                    "reserved runtime name",
                    &munit.display,
                    e.span,
                ));
            }
        }

        // Build rewritten applications map for this module.
        let mut app_key_map: BTreeMap<String, String> = BTreeMap::new();
        for (old_key, (base, args, span)) in munit.program.applications.clone() {
            let new_key = format!("@m{}:{}", mid, old_key.trim_start_matches('@'));
            app_key_map.insert(old_key.clone(), new_key.clone());
            // Reuse a merger shell to resolve base and args.
            let mut sh = Merger {
                loaded,
                tables: &tables,
                module_idx: mid,
                imports: import_map.clone(),
                app_key_map: BTreeMap::new(),
                diags: Vec::new(),
            };
            let mut new_base = base.clone();
            if base.starts_with("@mod:") {
                if let Some(n) = sh.resolve_qualified(&base, Want::TypeOrFn, span) {
                    new_base = n;
                }
            } else if tables[mid].types.contains_key(&base) {
                new_base = sh.gname(mid, &base);
            } else if tables[mid].fns.contains_key(&base) {
                new_base = sh.gname(mid, &base);
            }
            let mut new_args = args.clone();
            let empty = HashSet::new();
            for a in &mut new_args {
                sh.rewrite_type(a, &empty, span);
            }
            // Key-map references inside args are applied later in second pass.
            diags.extend(sh.diags);
            applications.insert(new_key, (new_base, new_args, span));
        }
        // Second pass over application args to remap application keys.
        let keys: Vec<String> = applications.keys().cloned().collect();
        for k in keys {
            if !k.starts_with(&format!("@m{}:", mid)) {
                continue;
            }
            if let Some((_, args, _)) = applications.get_mut(&k) {
                for a in args.iter_mut() {
                    remap_app_keys_type(a, &app_key_map);
                }
            }
        }

        let mut merger = Merger {
            loaded,
            tables: &tables,
            module_idx: mid,
            imports: import_map,
            app_key_map,
            diags: Vec::new(),
        };
        for d in &mut munit.program.structs.clone() {
            let mut d = d.clone();
            let typarams: HashSet<String> = d.generics.iter().cloned().collect();
            for f in &mut d.fields {
                let sp = f.span;
                merger.rewrite_type(&mut f.ty, &typarams, sp);
            }
            for v in &mut d.variants {
                let sp = v.span;
                for p in &mut v.payload {
                    merger.rewrite_type(p, &typarams, sp);
                }
            }
            d.name = merger.gname(mid, &d.name);
            structs.push(d);
        }
        for iface in &munit.program.interfaces {
            interfaces.insert(merger.gname(mid, iface));
        }
        for f in &munit.program.functions.clone() {
            let mut f = f.clone();
            merger.rewrite_func(&mut f, false);
            functions.push(f);
        }
        for md in &munit.program.methods.clone() {
            let mut md = md.clone();
            let sp = md.span;
            let empty: HashSet<String> = HashSet::new();
            if md.struct_name.starts_with("@mod:") {
                let q = md.struct_name.clone();
                if let Some(n) = merger.resolve_qualified(&q, Want::Type, sp) {
                    md.struct_name = n;
                }
            } else if md.struct_name.starts_with('@') {
                if let Some(new_key) = merger.app_key_map.get(&md.struct_name) {
                    md.struct_name = new_key.clone();
                }
            } else if !empty.contains(&md.struct_name)
                && tables[mid].types.contains_key(&md.struct_name)
            {
                md.struct_name = merger.gname(mid, &md.struct_name);
            }
            merger.rewrite_func(&mut md.func, true);
            methods.push(md);
        }
        for e in &munit.program.externs {
            let mut e = e.clone();
            let empty: HashSet<String> = HashSet::new();
            for p in &mut e.params {
                let sp = p.span;
                merger.rewrite_type(&mut p.ty, &empty, sp);
            }
            let sp = e.span;
            merger.rewrite_type(&mut e.ret, &empty, sp);
            externs.push(e);
        }
        diags.extend(merger.diags);
    }

    if !diags.is_empty() {
        return Err(diags);
    }

    // Deduplicate identical extern declarations across modules deterministically.
    let mut dedup_externs: Vec<ExternDecl> = Vec::new();
    for e in externs {
        let mut dup = false;
        for prev in &dedup_externs {
            if prev.name == e.name
                && prev.ret == e.ret
                && prev.params.len() == e.params.len()
                && prev
                    .params
                    .iter()
                    .zip(e.params.iter())
                    .all(|(a, b)| a.mode == b.mode && a.ty == b.ty)
            {
                dup = true;
                break;
            }
        }
        if !dup {
            dedup_externs.push(e);
        }
    }

    let modules: Vec<ModuleMeta> = loaded
        .modules
        .iter()
        .map(|m| ModuleMeta {
            id: m.id,
            canonical: m.canonical.clone(),
            file: m.display.clone(),
            is_root: m.is_root,
        })
        .collect();
    Ok(Program {
        channels: Default::default(),
        natives: Default::default(),
        interfaces,
        obligations: vec![],
        imports: Vec::new(),
        modules,
        hash_width: loaded.hash_width,
        applications,
        externs: dedup_externs,
        functions,
        structs,
        methods,
        desktop_use: None,
    })
}

fn remap_app_keys_type(ty: &mut Type, map: &BTreeMap<String, String>) {
    match ty {
        Type::Struct(name) => {
            if name.starts_with('@') && !name.starts_with("@mod:") {
                if let Some(k) = map.get(name) {
                    *name = k.clone();
                }
            }
        }
        Type::Vec(inner) => remap_app_keys_type(inner, map),
        Type::Borrow(_, inner) => remap_app_keys_type(inner, map),
        _ => {}
    }
}

/// Public helper for `loomc test`: scan imports textually using the lexer so
/// test files (which contain top-level `test` blocks parser does not parse)
/// can still resolve their module graph.
pub fn scan_imports(src: &str, display: &str) -> Result<Vec<ImportDecl>, Vec<Diagnostic>> {
    let tokens = lexer::lex(src, display)?;
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < tokens.len() {
        match &tokens[i].kind {
            crate::lexer::TokenKind::Semicolon => {
                i += 1;
            }
            crate::lexer::TokenKind::Import => {
                let sp_import = tokens[i].span;
                i += 1;
                if let Some(tok) = tokens.get(i) {
                    if let crate::lexer::TokenKind::StringLit(p) = &tok.kind {
                        out.push(ImportDecl {
                            path: p.clone(),
                            span: tok.span,
                        });
                        i += 1;
                        continue;
                    }
                }
                return Err(vec![Diagnostic::new(
                    "E0002",
                    "expected module path string after 'import'",
                    display,
                    sp_import,
                )]);
            }
            _ => break,
        }
    }
    Ok(out)
}

/// Public path resolution helper for the test runner.
pub fn resolve_test_import(
    raw: &str,
    importer_canonical: &str,
    project_root: &Path,
    root_relative_base: Option<&Path>,
) -> Result<(PathBuf, String), String> {
    let opts = ResolveOptions {
        project_root,
        root_relative_base,
    };
    let is_root = importer_canonical == "<root>";
    resolve_import(raw, importer_canonical, is_root, &opts)
}

/// Choose the emission order for a set of (canonical, deps) modules used by
/// the test runner. Dependencies precede dependents; ties by canonical path
/// bytes; requested roots last in request order.
pub fn order_modules(
    canonicals: &[String],
    deps: &BTreeMap<String, Vec<String>>,
    roots: &[String],
) -> Vec<String> {
    let root_set: BTreeSet<&String> = roots.iter().collect();
    let mut remaining: BTreeSet<String> = canonicals.iter().cloned().collect();
    let mut done: BTreeSet<String> = BTreeSet::new();
    let mut order = Vec::new();
    while !remaining.is_empty() {
        let mut pick: Option<String> = None;
        for c in &remaining {
            if root_set.contains(c) {
                continue;
            }
            let deps_ok = deps
                .get(c)
                .map(|ds| ds.iter().all(|d| done.contains(d) || d == c))
                .unwrap_or(true);
            if deps_ok {
                pick = Some(c.clone());
                break;
            }
        }
        if pick.is_none() {
            // Only roots (or cycles) remain.
            for c in roots {
                if remaining.contains(c) {
                    pick = Some(c.clone());
                    break;
                }
            }
        }
        let Some(c) = pick else { break };
        remaining.remove(&c);
        done.insert(c.clone());
        order.push(c);
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn validates_import_paths() {
        assert!(validate_import_path("math/geom").is_ok());
        assert!(validate_import_path("./local").is_ok());
        assert!(validate_import_path("../parent").is_ok());
        for bad in [
            "",
            "/abs",
            "C:/x",
            "C:x",
            "a\\\\b",
            "a.lm",
            "a//b",
            "a/",
            "..",
            "../",
            "./",
            "a/../b",
            ".",
        ] {
            assert!(validate_import_path(bad).is_err(), "expected reject: {:?}", bad);
        }
    }

    #[test]
    fn local_names() {
        assert_eq!(local_name_from_path("math/geom"), "geom");
        assert_eq!(local_name_from_path("./local"), "local");
        assert_eq!(local_name_from_path("../parent"), "parent");
    }
}

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::ast::{
    expr_path, format_path, paths_overlap, ArgMode, BinOp, Builtin, CallArg, Diagnostic, Expr,
    Func, ParamMode, Program, Span, Stmt, Type, UnaryOp,
};

#[derive(Debug, Clone)]
pub struct FnSig {
    pub params: Vec<(ParamMode, Type)>,
    pub ret: Type,
}

#[derive(Debug, Clone)]
pub struct StructDef {
    pub interface: bool,
    pub channel: bool,
    pub builtin: Option<Builtin>,
    pub variants: Vec<crate::ast::Variant>,
    pub fields: Vec<(String, Type)>,
    pub span: Span,
    pub module: usize,
    pub file: String,
}

#[derive(Debug, Clone)]
pub struct CheckInfo {
    pub sigs: BTreeMap<String, FnSig>,
    pub externs: BTreeMap<String, FnSig>,
    pub methods: BTreeMap<String, BTreeMap<String, FnSig>>,
    pub structs: BTreeMap<String, StructDef>,
    pub struct_order: Vec<String>,
}

impl CheckInfo {
    pub fn is_copy(&self, ty: &Type) -> bool {
        is_copy_ty(ty, &self.structs)
    }

    pub fn field_type(&self, struct_name: &str, field: &str) -> Option<Type> {
        self.structs
            .get(struct_name)
            .and_then(|s| s.fields.iter().find(|(n, _)| n == field))
            .map(|(_, t)| t.clone())
    }

    pub fn method_sig(&self, struct_name: &str, method: &str) -> Option<&FnSig> {
        self.methods.get(struct_name).and_then(|m| m.get(method))
    }
}

pub fn is_copy_ty(ty: &Type, structs: &BTreeMap<String, StructDef>) -> bool {
    let mut visiting = HashSet::new();
    is_copy_ty_rec(ty, structs, &mut visiting)
}

fn is_copy_ty_rec(
    ty: &Type,
    structs: &BTreeMap<String, StructDef>,
    visiting: &mut HashSet<String>,
) -> bool {
    match ty {
        Type::Int | Type::Bool | Type::Unit | Type::F64 | Type::RawPtr => true,
        Type::BoxInt | Type::String | Type::Vec(_) | Type::Bytes => false,
        Type::Borrow(_, _) => false,
        Type::Struct(name) => {
            if !visiting.insert(name.clone()) {
                return false;
            }
            let res = structs
                .get(name)
                .map(|d| match &d.builtin {
                    Some(Builtin::Id(_)) => true,
                    Some(_) => false,
                    None => {
                        !d.channel
                            && d.fields
                                .iter()
                                .all(|(_, t)| is_copy_ty_rec(t, structs, visiting))
                    }
                })
                .unwrap_or(false);
            visiting.remove(name);
            res
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TypeCtx {
    StructField,
    Return,
    Param,
    Let,
    VecElem,
}

fn validate_type(
    ty: &Type,
    span: Span,
    ctx: TypeCtx,
    struct_names: &BTreeSet<String>,
    file: &str,
    diags: &mut Vec<Diagnostic>,
) -> bool {
    match ty {
        Type::Int | Type::Bool | Type::BoxInt | Type::String | Type::F64 | Type::RawPtr | Type::Bytes => true,
        Type::Unit => {
            if matches!(ctx, TypeCtx::Return | TypeCtx::StructField) {
                true
            } else {
                diags.push(Diagnostic::new(
                    "E0101",
                    "unit type '()' is not allowed here",
                    file,
                    span,
                ));
                false
            }
        }
        Type::Borrow(mode, inner) => {
            let b = Type::Borrow(*mode, inner.clone());
            let msg = match ctx {
                TypeCtx::StructField => format!(
                    "non-escaping borrow '{}' cannot be stored in a struct field",
                    b
                ),
                TypeCtx::Return => format!("cannot return a borrow '{}' from a function", b),
                TypeCtx::Param => format!(
                    "borrow type '{}' is not allowed in parameter type position; use parameter mode syntax",
                    b
                ),
                TypeCtx::Let => format!(
                    "non-escaping borrow '{}' cannot be stored in a local binding",
                    b
                ),
                TypeCtx::VecElem => format!(
                    "non-escaping borrow '{}' cannot be stored in a Vec element type",
                    b
                ),
            };
            diags.push(Diagnostic::new("E0203", msg, file, span));
            false
        }
        Type::Struct(name) => {
            if !struct_names.contains(name) {
                diags.push(Diagnostic::new(
                    "E0102",
                    format!("undefined type '{}'", name),
                    file,
                    span,
                ));
                false
            } else {
                true
            }
        }
        Type::Vec(inner) => match inner.as_ref() {
            Type::Borrow(mode, inner2) => {
                let b = Type::Borrow(*mode, inner2.clone());
                diags.push(Diagnostic::new(
                    "E0203",
                    format!("non-escaping borrow '{}' cannot be stored in a Vec element type", b),
                    file,
                    span,
                ));
                false
            }
            Type::Unit => {
                diags.push(Diagnostic::new(
                    "E0101",
                    "Vec element type cannot be '()'",
                    file,
                    span,
                ));
                false
            }
            Type::Vec(_) => {
                diags.push(Diagnostic::new(
                    "E0101",
                    "Vec element type must be a concrete M1 type (int, bool, BoxInt, String, or a struct)",
                    file,
                    span,
                ));
                false
            }
            Type::Struct(name) => {
                if !struct_names.contains(name) {
                    diags.push(Diagnostic::new(
                        "E0102",
                        format!("undefined type '{}'", name),
                        file,
                        span,
                    ));
                    false
                } else {
                    true
                }
            }
            _ => true,
        },
    }
}

type Methods = BTreeMap<String, BTreeMap<String, FnSig>>;

fn satisfies(
    methods: &Methods,
    structs: &BTreeMap<String, StructDef>,
    actual: &Type,
    interface: &str,
) -> bool {
    let Type::Struct(n) = actual else {
        return false;
    };
    if !structs
        .get(n)
        .is_some_and(|d| !d.interface && d.variants.is_empty())
    {
        return false;
    }
    methods
        .get(interface)
        .into_iter()
        .flatten()
        .all(|(name, required)| {
            methods.get(n).and_then(|m| m.get(name)).is_some_and(|f| {
                f.ret == required.ret
                    && f.params[0].0 == required.params[0].0
                    && f.params[1..] == required.params[1..]
            })
        })
}

fn decl_file<'a>(decl_file: &'a str, fallback: &'a str) -> &'a str {
    if decl_file.is_empty() { fallback } else { decl_file }
}

pub fn check(program: &Program, file: &str) -> Result<CheckInfo, Vec<Diagnostic>> {
    let mut diags: Vec<Diagnostic> = Vec::new();
    let mut sigs: BTreeMap<String, FnSig> = BTreeMap::new();
    let mut externs: BTreeMap<String, FnSig> = BTreeMap::new();
    let mut methods: BTreeMap<String, BTreeMap<String, FnSig>> = BTreeMap::new();
    let mut structs: BTreeMap<String, StructDef> = BTreeMap::new();

    sigs.insert(
        "box_new".to_string(),
        FnSig {
            params: vec![(ParamMode::In, Type::Int)],
            ret: Type::BoxInt,
        },
    );
    sigs.insert(
        "box_get".to_string(),
        FnSig {
            params: vec![(ParamMode::In, Type::BoxInt)],
            ret: Type::Int,
        },
    );
    sigs.insert(
        "box_set".to_string(),
        FnSig {
            params: vec![(ParamMode::InOut, Type::BoxInt), (ParamMode::In, Type::Int)],
            ret: Type::Unit,
        },
    );
    sigs.insert(
        "print_int".to_string(),
        FnSig {
            params: vec![(ParamMode::In, Type::Int)],
            ret: Type::Unit,
        },
    );
    sigs.insert(
        "println".to_string(),
        FnSig {
            params: vec![(ParamMode::In, Type::String)],
            ret: Type::Unit,
        },
    );
    sigs.insert(
        "eprintln".to_string(),
        FnSig {
            params: vec![(ParamMode::In, Type::String)],
            ret: Type::Unit,
        },
    );

    for (name, (f, _)) in &program.natives {
        sigs.insert(
            name.clone(),
            FnSig {
                params: f.params.iter().map(|p| (p.mode, p.ty.clone())).collect(),
                ret: f.ret.clone(),
            },
        );
    }
    // Pass 1: collect struct declarations.
    for decl in &program.structs {
        let dfile = decl_file(&decl.file, file);
        if structs.contains_key(&decl.name) {
            diags.push(Diagnostic::new(
                "E0103",
                format!("duplicate struct definition '{}'", decl.name),
                dfile,
                decl.span,
            ));
            continue;
        }
        let mut fields = Vec::new();
        let mut seen = HashSet::new();
        for f in &decl.fields {
            if !seen.insert(f.name.clone()) {
                diags.push(Diagnostic::new(
                    "E0103",
                    format!("duplicate field '{}' in struct '{}'", f.name, decl.name),
                    dfile,
                    f.span,
                ));
                continue;
            }
            fields.push((f.name.clone(), f.ty.clone()));
        }
        structs.insert(
            decl.name.clone(),
            StructDef {
                channel: program.channels.contains_key(&decl.name),
                interface: program.interfaces.contains(&decl.name),
                builtin: decl.builtin.clone(),
                variants: decl.variants.clone(),
                fields,
                span: decl.span,
                module: decl.module,
                file: decl.file.clone(),
            },
        );
    }
    let struct_names: BTreeSet<String> = structs.keys().cloned().collect();

    // Validate struct field types (including borrow escape).
    for decl in &program.structs {
        if structs.get(&decl.name).map(|d| d.span) != Some(decl.span) {
            continue;
        }
        let dfile = decl_file(&decl.file, file);
        for f in &decl.fields {
            validate_type(&f.ty, f.span, TypeCtx::StructField, &struct_names, dfile, &mut diags);
        }
    }

    // Direct struct cycle detection and topological order for C emission.
    let mut state: BTreeMap<String, u8> = BTreeMap::new();
    let mut struct_order: Vec<String> = Vec::new();
    let mut reported_cycles: BTreeSet<String> = BTreeSet::new();
    for name in structs.keys() {
        struct_visit(
            name,
            &structs,
            &mut state,
            &mut struct_order,
            &mut reported_cycles,
            file,
            &mut diags,
        );
    }

    // Pass 2: collect function signatures.
    for f in &program.functions {
        let ffile = decl_file(&f.file, file);
        let mut param_seen = HashSet::new();
        for p in &f.params {
            if !param_seen.insert(p.name.clone()) {
                diags.push(Diagnostic::new(
                    "E0103",
                    format!("duplicate parameter '{}'", p.name),
                    ffile,
                    p.span,
                ));
            }
            if p.ty == Type::Unit {
                diags.push(Diagnostic::new(
                    "E0101",
                    format!("parameter '{}' cannot have type '()'", p.name),
                    ffile,
                    p.span,
                ));
            }
            validate_type(&p.ty, p.span, TypeCtx::Param, &struct_names, ffile, &mut diags);
        }
        validate_type(&f.ret, f.span, TypeCtx::Return, &struct_names, ffile, &mut diags);
        if sigs.contains_key(&f.name) {
            diags.push(Diagnostic::new(
                "E0103",
                format!("duplicate function definition '{}'", f.name),
                ffile,
                f.span,
            ));
            continue;
        }
        sigs.insert(
            f.name.clone(),
            FnSig {
                params: f.params.iter().map(|p| (p.mode, p.ty.clone())).collect(),
                ret: f.ret.clone(),
            },
        );
    }

    // Pass 3: collect method signatures.
    for md in &program.methods {
        let mfile = decl_file(&md.func.file, file);
        let target_ok = structs.contains_key(&md.struct_name);
        if !target_ok {
            diags.push(Diagnostic::new(
                "E0102",
                format!("impl for undefined struct '{}'", md.struct_name),
                mfile,
                md.span,
            ));
        }
        let f = &md.func;
        let mut param_seen = HashSet::new();
        for (i, p) in f.params.iter().enumerate() {
            if !param_seen.insert(p.name.clone()) {
                diags.push(Diagnostic::new(
                    "E0103",
                    format!("duplicate parameter '{}'", p.name),
                    mfile,
                    p.span,
                ));
            }
            if i == 0 && p.name == "self" {
                continue;
            }
            if p.ty == Type::Unit {
                diags.push(Diagnostic::new(
                    "E0101",
                    format!("parameter '{}' cannot have type '()'", p.name),
                    mfile,
                    p.span,
                ));
            }
            validate_type(&p.ty, p.span, TypeCtx::Param, &struct_names, mfile, &mut diags);
        }
        validate_type(&f.ret, f.span, TypeCtx::Return, &struct_names, mfile, &mut diags);
        if target_ok {
            let entry = methods.entry(md.struct_name.clone()).or_default();
            if entry.contains_key(&f.name) {
                diags.push(Diagnostic::new(
                    "E0103",
                    format!(
                        "duplicate method '{}' on struct '{}'",
                        f.name, md.struct_name
                    ),
                    mfile,
                    md.span,
                ));
            } else {
                entry.insert(
                    f.name.clone(),
                    FnSig {
                        params: f.params.iter().map(|p| (p.mode, p.ty.clone())).collect(),
                        ret: f.ret.clone(),
                    },
                );
            }
        }
    }

    // Extern declarations are callable FFI functions with scalar C types.
    for e in &program.externs {
        let efile = decl_file(&e.file, file);
        let mut ok = true;
        if e.name == "main" || sigs.contains_key(&e.name) {
            diags.push(Diagnostic::new(
                "E0103",
                format!("duplicate or reserved extern function '{}'", e.name),
                efile,
                e.span,
            ));
            ok = false;
        }
        for p in &e.params {
            if p.mode != ParamMode::In {
                diags.push(Diagnostic::new(
                    "E0604",
                    "extern \"C\" parameters cannot use 'sink' or 'inout'",
                    efile,
                    p.span,
                ));
                ok = false;
            } else if !matches!(
                p.ty,
                Type::Int | Type::Bool | Type::String | Type::F64 | Type::RawPtr
            ) {
                diags.push(Diagnostic::new(
                    "E0604",
                    format!("unsupported extern parameter type '{}'", p.ty),
                    efile,
                    p.span,
                ));
                ok = false;
            }
        }
        if !matches!(
            e.ret,
            Type::Int | Type::Bool | Type::Unit | Type::F64 | Type::RawPtr
        ) {
            diags.push(Diagnostic::new(
                "E0604",
                if e.ret == Type::String {
                    "owned String return is not supported in extern \"C\"".to_string()
                } else {
                    format!("unsupported extern return type '{}'", e.ret)
                },
                efile,
                e.span,
            ));
            ok = false;
        }
        if ok {
            let sig = FnSig {
                params: e
                    .params
                    .iter()
                    .map(|p| (ParamMode::In, p.ty.clone()))
                    .collect(),
                ret: e.ret.clone(),
            };
            sigs.insert(e.name.clone(), sig.clone());
            externs.insert(e.name.clone(), sig);
        }
    }

    for (ty, interface, span, module) in &program.obligations {
        if !satisfies(&methods, &structs, ty, interface) {
            let ofile = program
                .modules
                .get(*module)
                .map(|m| m.file.as_str())
                .unwrap_or(file);
            diags.push(Diagnostic::new(
                "E0303",
                format!("{ty} does not satisfy {interface}"),
                ofile,
                *span,
            ));
        }
    }
    // Entry point check.
    let root_file = program
        .modules
        .iter()
        .find(|m| m.is_root)
        .map(|m| m.file.clone())
        .unwrap_or_else(|| file.to_string());
    match sigs.get("main") {
        None => {
            diags.push(Diagnostic::new(
                "E0104",
                "missing entry function 'fn main() -> int' or 'fn main()'",
                &root_file,
                Span { line: 1, col: 1 },
            ));
        }
        Some(main_sig) => {
            if !main_sig.params.is_empty() || !matches!(main_sig.ret, Type::Int | Type::Unit) {
                let main_span = program
                    .functions
                    .iter()
                    .find(|f| f.name == "main")
                    .map(|f| f.span)
                    .unwrap_or(Span { line: 1, col: 1 });
                let mfile = program
                    .functions
                    .iter()
                    .find(|f| f.name == "main")
                    .map(|f| decl_file(&f.file, file))
                    .unwrap_or(&root_file);
                diags.push(Diagnostic::new(
                    "E0104",
                    "invalid 'main' signature: expected 'fn main() -> int' or 'fn main()'",
                    mfile,
                    main_span,
                ));
            }
        }
    }

    let method_vis: BTreeMap<(String, String), (bool, usize)> = program
        .methods
        .iter()
        .map(|md| {
            (
                (md.struct_name.clone(), md.func.name.clone()),
                (md.func.is_pub, md.func.module),
            )
        })
        .collect();

    // Pass 4: check bodies.
    for f in &program.functions {
        let ffile = decl_file(&f.file, file);
        let mut checker = FnChecker::new(
            ffile,
            &sigs,
            &methods,
            &structs,
            f.ret.clone(),
            f.module,
            &method_vis,
        );
        checker.check_func(f);
        diags.extend(checker.diags);
    }
    for md in &program.methods {
        if md.signature {
            continue;
        }
        let mfile = decl_file(&md.func.file, file);
        let mut checker = FnChecker::new(
            mfile,
            &sigs,
            &methods,
            &structs,
            md.func.ret.clone(),
            md.func.module,
            &method_vis,
        );
        checker.check_func(&md.func);
        diags.extend(checker.diags);
    }

    if diags.is_empty() {
        Ok(CheckInfo {
            sigs,
            externs,
            methods,
            structs,
            struct_order,
        })
    } else {
        Err(diags)
    }
}

fn struct_visit(
    name: &str,
    structs: &BTreeMap<String, StructDef>,
    state: &mut BTreeMap<String, u8>,
    order: &mut Vec<String>,
    reported_cycles: &mut BTreeSet<String>,
    file: &str,
    diags: &mut Vec<Diagnostic>,
) {
    let st = *state.get(name).unwrap_or(&0);
    if st == 2 {
        return;
    }
    if st == 1 {
        return;
    }
    state.insert(name.to_string(), 1);
    if let Some(def) = structs.get(name) {
        for (_, ft) in &def.fields {
            if let Type::Struct(child) = ft {
                if !structs.contains_key(child) {
                    continue;
                }
                let child_state = *state.get(child).unwrap_or(&0);
                if child == name || child_state == 1 {
                    if reported_cycles.insert(name.to_string()) {
                        let cfile = if def.file.is_empty() { file } else { &def.file };
                        diags.push(Diagnostic::new(
                            "E0101",
                            format!("recursive struct type '{}' cannot contain itself by value", name),
                            cfile,
                            def.span,
                        ));
                    }
                } else {
                    struct_visit(
                        child,
                        structs,
                        state,
                        order,
                        reported_cycles,
                        file,
                        diags,
                    );
                }
            }
        }
    }
    state.insert(name.to_string(), 2);
    if !order.iter().any(|n| n == name) {
        order.push(name.to_string());
    }
}

#[derive(Debug, Clone)]
struct Binding {
    declaration: Span,
    ty: Type,
    mutable: bool,
    borrowed: Option<ParamMode>,
    initialized: bool,
    moved: bool,
    moved_fields: BTreeSet<String>,
}

fn path_moved(b: &Binding, fields: &[String]) -> bool {
    if b.moved {
        return true;
    }
    if fields.is_empty() {
        return !b.moved_fields.is_empty();
    }
    for i in 1..=fields.len() {
        let pref = fields[..i].join(".");
        if b.moved_fields.contains(&pref) {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone)]
struct PathKey {
    declaration: Span,
    root: String,
    fields: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AccessMode {
    In,
    InOut,
    Move,
}

impl AccessMode {
    fn exclusive(self) -> bool {
        matches!(self, AccessMode::InOut | AccessMode::Move)
    }
}

#[derive(Debug, Clone)]
struct PathAccess {
    declaration: Span,
    root: String,
    fields: Vec<String>,
    mode: AccessMode,
}

#[derive(Debug, Clone, Copy)]
struct Flow {
    falls: bool,
    continues: bool,
    breaks: bool,
    returns: bool,
}

impl Flow {
    fn fall() -> Self {
        Self {
            falls: true,
            continues: false,
            breaks: false,
            returns: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ctx {
    Share,
    Own,
}

#[derive(Debug, Clone)]
struct ExprInfo {
    ty: Type,
    borrowed: bool,
}

type Scopes = Vec<HashMap<String, Binding>>;

#[derive(Clone)]
struct Deferred {
    depth: usize,
    visible: HashSet<String>,
    body: Vec<Stmt>,
}

struct FnChecker<'a> {
    file: String,
    module: usize,
    sigs: &'a BTreeMap<String, FnSig>,
    methods: &'a BTreeMap<String, BTreeMap<String, FnSig>>,
    structs: &'a BTreeMap<String, StructDef>,
    method_vis: &'a BTreeMap<(String, String), (bool, usize)>,
    ret_ty: Type,
    scopes: Scopes,
    pending: Vec<Deferred>,
    loops: Vec<(Scopes, &'static str)>,
    accesses: Vec<PathAccess>,
    prior_args: Vec<std::ops::Range<usize>>,
    locks: Vec<PathKey>,
    diags: Vec<Diagnostic>,
}

impl<'a> FnChecker<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        file: &str,
        sigs: &'a BTreeMap<String, FnSig>,
        methods: &'a BTreeMap<String, BTreeMap<String, FnSig>>,
        structs: &'a BTreeMap<String, StructDef>,
        ret_ty: Type,
        module: usize,
        method_vis: &'a BTreeMap<(String, String), (bool, usize)>,
    ) -> Self {
        Self {
            file: file.to_string(),
            module,
            sigs,
            methods,
            structs,
            method_vis,
            ret_ty,
            scopes: vec![HashMap::new()],
            pending: Vec::new(),
            loops: Vec::new(),
            accesses: Vec::new(),
            prior_args: Vec::new(),
            locks: Vec::new(),
            diags: Vec::new(),
        }
    }

    fn err(&mut self, code: &'static str, msg: impl Into<String>, span: Span) {
        self.diags.push(Diagnostic::new(code, msg, &self.file, span));
    }

    fn is_copy(&self, ty: &Type) -> bool {
        is_copy_ty(ty, self.structs)
    }

    fn lookup(&self, name: &str) -> Option<&Binding> {
        for scope in self.scopes.iter().rev() {
            if let Some(b) = scope.get(name) {
                return Some(b);
            }
        }
        None
    }

    fn lookup_mut(&mut self, name: &str) -> Option<&mut Binding> {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(b) = scope.get_mut(name) {
                return Some(b);
            }
        }
        None
    }

    fn lock_conflict(&self, root: &str, fields: &[String]) -> bool {
        self.locks
            .iter()
            .any(|l| self.lookup(root).is_some_and(|b| b.declaration == l.declaration)
                && paths_overlap(&l.root, &l.fields, root, fields))
    }

    fn check_func(&mut self, func: &Func) {
        for p in &func.params {
            if self.scopes[0].contains_key(&p.name) {
                self.err(
                    "E0103",
                    format!("duplicate parameter '{}'", p.name),
                    p.span,
                );
                continue;
            }
            let (mutable, borrowed) = match p.mode {
                ParamMode::In => (false, Some(ParamMode::In)),
                ParamMode::InOut => (true, Some(ParamMode::InOut)),
                ParamMode::Sink => (true, None),
            };
            self.scopes[0].insert(
                p.name.clone(),
                Binding {
                    declaration: p.span,
                    ty: p.ty.clone(),
                    mutable,
                    borrowed,
                    initialized: true,
                    moved: false,
                    moved_fields: BTreeSet::new(),
                },
            );
        }
        let flow = self.check_stmts(&func.body);
        if self.ret_ty != Type::Unit && flow.falls {
            self.err(
                "E0101",
                format!(
                    "function '{}' must return a value of type '{}'",
                    func.name, self.ret_ty
                ),
                func.span,
            );
        }
    }

    // Apply cleanups to the exit state, using lexical names from registration.
    // Hide inner scopes and later declarations without losing outer mutations.
    fn check_defers(&mut self, min_depth: usize) {
        // A deferred body can register its own defers. Never re-enter the
        // unwinding list while checking a nested cleanup scope.
        let pending = std::mem::take(&mut self.pending);
        for i in (0..pending.len()).rev() {
            let entry = &pending[i];
            if entry.depth < min_depth {
                break;
            }
            let Deferred {
                depth,
                visible,
                body,
            } = entry.clone();
            let inner = self.scopes.split_off(depth);
            let scope = &mut self.scopes[depth - 1];
            let mut hidden = HashMap::new();
            scope.retain(|name, binding| {
                if visible.contains(name) {
                    true
                } else {
                    hidden.insert(name.clone(), binding.clone());
                    false
                }
            });
            self.scopes.push(HashMap::new());
            self.check_stmts(&body);
            self.scopes.pop();
            self.scopes[depth - 1].extend(hidden);
            self.scopes.extend(inner);
        }
        self.pending = pending;
    }

    fn check_stmts(&mut self, stmts: &[Stmt]) -> Flow {
        let locks = self.locks.len();
        let start = self.pending.len();
        let mut acc = Flow::fall();
        let mut live = true;
        for stmt in stmts {
            if !live {
                let saved = self.scopes.clone();
                let mark = self.pending.len();
                self.check_stmt(stmt);
                if self.pending.len() > mark {
                    self.check_defers(self.scopes.len());
                    self.pending.truncate(mark);
                }
                self.scopes = saved;
                continue;
            }
            let f = self.check_stmt(stmt);
            acc.continues = acc.continues || (acc.falls && f.continues);
            acc.breaks = acc.breaks || (acc.falls && f.breaks);
            acc.returns = acc.returns || (acc.falls && f.returns);
            acc.falls = acc.falls && f.falls;
            if !f.falls {
                live = false;
            }
        }
        if live {
            self.check_defers(self.scopes.len());
        }
        self.locks.truncate(locks);
        self.pending.truncate(start);
        acc
    }

    fn walk_type(&mut self, base_ty: &Type, fields: &[String], span: Span) -> Option<Type> {
        let mut ty = base_ty.clone();
        for f in fields {
            match &ty {
                Type::Struct(s) => {
                    let found = self
                        .structs
                        .get(s)
                        .and_then(|d| d.fields.iter().find(|(n, _)| n == f))
                        .map(|(_, t)| t.clone());
                    match found {
                        Some(ft) => ty = ft,
                        None => {
                            self.err(
                                "E0102",
                                format!("unknown field '{}' on type '{}'", f, ty),
                                span,
                            );
                            return None;
                        }
                    }
                }
                other => {
                    self.err(
                        "E0102",
                        format!("cannot access field '{}' on type '{}'", f, other),
                        span,
                    );
                    return None;
                }
            }
        }
        Some(ty)
    }

    fn resolve_path_type(&mut self, root: &str, fields: &[String], span: Span) -> Option<Type> {
        let b = match self.lookup(root) {
            Some(b) => b.clone(),
            None => {
                self.err("E0102", format!("undefined variable '{}'", root), span);
                return None;
            }
        };
        self.walk_type(&b.ty, fields, span)
    }

    fn check_path_share(&mut self, root: &str, fields: &[String], span: Span) -> Option<Type> {
        let b = match self.lookup(root) {
            Some(b) => b.clone(),
            None => {
                self.err("E0102", format!("undefined variable '{}'", root), span);
                return None;
            }
        };
        let ty = self.walk_type(&b.ty, fields, span)?;
        self.record_access(root, fields, AccessMode::In, span);
        let disp = format_path(root, fields);
        if !b.initialized {
            self.err(
                "E0204",
                format!("use of possibly uninitialized value '{}'", disp),
                span,
            );
            return None;
        }
        if path_moved(&b, fields) {
            self.err("E0201", format!("use of moved value '{}'", disp), span);
            return None;
        }
        Some(ty)
    }

    fn check_path_move(&mut self, root: &str, fields: &[String], span: Span) -> Option<Type> {
        let b = match self.lookup(root) {
            Some(b) => b.clone(),
            None => {
                self.err("E0102", format!("undefined variable '{}'", root), span);
                return None;
            }
        };
        let ty = self.walk_type(&b.ty, fields, span)?;
        self.record_access(
            root,
            fields,
            if self.is_copy(&ty) {
                AccessMode::In
            } else {
                AccessMode::Move
            },
            span,
        );
        let disp = format_path(root, fields);
        if !b.initialized {
            self.err(
                "E0204",
                format!("use of possibly uninitialized value '{}'", disp),
                span,
            );
            return None;
        }
        if path_moved(&b, fields) {
            self.err("E0201", format!("use of moved value '{}'", disp), span);
            return None;
        }
        if self.is_copy(&ty) {
            return Some(ty);
        }
        if self.lock_conflict(root, fields) {
            self.err(
                "E0202",
                format!(
                    "exclusivity violation: cannot move '{}' while it is borrowed by an active 'for' loop",
                    disp
                ),
                span,
            );
        }
        if b.borrowed.is_some() {
            self.err(
                "E0203",
                format!("cannot move out of borrowed '{}'", disp),
                span,
            );
            return Some(ty);
        }
        if let Some(bm) = self.lookup_mut(root) {
            if fields.is_empty() {
                bm.moved = true;
                bm.moved_fields.clear();
            } else {
                bm.moved_fields.insert(fields.join("."));
            }
        }
        Some(ty)
    }

    fn check_path_inout(&mut self, root: &str, fields: &[String], span: Span) -> Option<Type> {
        let b = match self.lookup(root) {
            Some(b) => b.clone(),
            None => {
                self.err("E0102", format!("undefined variable '{}'", root), span);
                return None;
            }
        };
        let ty = self.walk_type(&b.ty, fields, span)?;
        self.record_access(root, fields, AccessMode::InOut, span);
        let disp = format_path(root, fields);
        if !b.initialized {
            self.err(
                "E0204",
                format!("use of possibly uninitialized value '{}'", disp),
                span,
            );
            return None;
        }
        if path_moved(&b, fields) {
            self.err("E0201", format!("use of moved value '{}'", disp), span);
            return None;
        }
        if self.lock_conflict(root, fields) {
            self.err(
                "E0202",
                format!(
                    "exclusivity violation: cannot mutate '{}' while it is borrowed by an active 'for' loop",
                    disp
                ),
                span,
            );
        }
        if !b.mutable {
            self.err(
                "E0205",
                format!("cannot pass immutable binding '{}' as 'inout'", disp),
                span,
            );
        }
        Some(ty)
    }

    fn check_path_mutate_assign(
        &mut self,
        root: &str,
        fields: &[String],
        pspan: Span,
        span: Span,
    ) -> Option<Type> {
        let b = match self.lookup(root) {
            Some(b) => b.clone(),
            None => {
                self.err("E0102", format!("undefined variable '{}'", root), pspan);
                return None;
            }
        };
        let ty = self.walk_type(&b.ty, fields, pspan)?;
        self.record_access(root, fields, AccessMode::InOut, span);
        let disp = format_path(root, fields);
        if !b.initialized {
            if fields.is_empty() {
                if self.lock_conflict(root, fields) {
                    self.err(
                        "E0202",
                        format!(
                            "exclusivity violation: cannot assign '{}' while it is borrowed by an active 'for' loop",
                            disp
                        ),
                        span,
                    );
                }
                return Some(ty);
            } else {
                self.err(
                    "E0204",
                    format!("cannot assign to '{}' before it is initialized", disp),
                    span,
                );
                return None;
            }
        }
        if fields.is_empty() {
            if self.lock_conflict(root, fields) {
                self.err(
                    "E0202",
                    format!(
                        "exclusivity violation: cannot assign '{}' while it is borrowed by an active 'for' loop",
                        disp
                    ),
                    span,
                );
            }
            if !b.mutable {
                self.err(
                    "E0205",
                    format!("cannot assign to immutable binding '{}'", root),
                    span,
                );
            }
            return Some(ty);
        }
        if self.lock_conflict(root, fields) {
            self.err(
                "E0202",
                format!(
                    "exclusivity violation: cannot assign '{}' while it is borrowed by an active 'for' loop",
                    disp
                ),
                span,
            );
        }
        if b.moved {
            self.err("E0201", format!("use of moved value '{}'", root), pspan);
            return None;
        }
        for i in 1..fields.len() {
            let pref = fields[..i].join(".");
            if b.moved_fields.contains(&pref) {
                self.err(
                    "E0201",
                    format!("cannot assign to '{}': '{}' was moved", disp, pref),
                    span,
                );
                return None;
            }
        }
        if !b.mutable {
            self.err(
                "E0205",
                format!(
                    "cannot assign to field '{}': binding '{}' is immutable",
                    disp, root
                ),
                span,
            );
        }
        Some(ty)
    }

    fn mark_assigned(&mut self, root: &str, fields: &[String]) {
        if let Some(b) = self.lookup_mut(root) {
            if fields.is_empty() {
                b.initialized = true;
                b.moved = false;
                b.moved_fields.clear();
            } else {
                let key = fields.join(".");
                b.moved_fields.remove(&key);
                let prefix = format!("{}.", key);
                b.moved_fields.retain(|k| !k.starts_with(&prefix));
            }
        }
    }

    fn check_stmt(&mut self, stmt: &Stmt) -> Flow {
        match stmt {
            Stmt::Select { .. } => unreachable!("lowered select"),
            Stmt::Spawn { captures, span, .. } => {
                for p in captures {
                    if let Some(b) = self.lookup(&p.name).cloned() {
                        if b.mutable {
                            self.err(
                                "E0401",
                                format!("spawn cannot capture mutable or inout '{}'", p.name),
                                *span,
                            );
                        }
                        self.check_path_share(&p.name, &[], *span);
                        self.locks.push(PathKey {
                            declaration: b.declaration,
                            root: p.name.clone(),
                            fields: vec![],
                        });
                    }
                }
                Flow::fall()
            }
            Stmt::Let {
                name,
                mutable,
                ty,
                init,
                span,
            } => {
                let struct_names: BTreeSet<String> = self.structs.keys().cloned().collect();
                let synthetic = name.starts_with('@');
                if let Some(ann) = ty {
                    if !(synthetic && *ann == Type::Unit) {
                        validate_type(ann, *span, TypeCtx::Let, &struct_names, &self.file, &mut self.diags);
                    }
                }
                let init_ty = init
                    .as_ref()
                    .and_then(|e| self.check_expr(e, Ctx::Own))
                    .map(|i| i.ty);
                if let (Some(ann), Some(actual)) = (ty, &init_ty) {
                    if ann != actual {
                        self.err(
                            "E0101",
                            format!(
                                "type mismatch in binding '{}': expected '{}', got '{}'",
                                name, ann, actual
                            ),
                            *span,
                        );
                    }
                }
                let final_ty = ty.clone().or(init_ty).unwrap_or(Type::Int);
                if final_ty == Type::Unit && !synthetic {
                    self.err(
                        "E0101",
                        format!("cannot bind unit value '()' to '{}'", name),
                        *span,
                    );
                }
                let current = self.scopes.last_mut().expect("scope");
                if current.contains_key(name) {
                    self.err(
                        "E0103",
                        format!("duplicate binding '{}' in same scope", name),
                        *span,
                    );
                } else {
                    current.insert(
                        name.clone(),
                        Binding {
                            declaration: *span,
                            ty: final_ty,
                            mutable: *mutable,
                            borrowed: None,
                            initialized: init.is_some(),
                            moved: false,
                            moved_fields: BTreeSet::new(),
                        },
                    );
                }
                Flow::fall()
            }
            Stmt::Assign {
                target,
                value,
                span,
            } => {
                if let Expr::Index { base, index, .. } = target {
                    if let Some(bp) = expr_path(base) {
                        let mut elem_opt: Option<Type> = None;
                        if let Some(bty) = self.resolve_path_type(&bp.root, &bp.fields, bp.span) {
                            match bty {
                                Type::Vec(elem) => {
                                    let _ = self.check_path_inout(&bp.root, &bp.fields, *span);
                                    if let Some(it) = self.check_expr(index, Ctx::Share) {
                                        if it.ty != Type::Int {
                                            self.err(
                                                "E0101",
                                                format!(
                                                    "Vec index must be 'int', got '{}'",
                                                    it.ty
                                                ),
                                                *span,
                                            );
                                        }
                                    }
                                    elem_opt = Some(*elem);
                                }
                                Type::Bytes => {
                                    let _ = self.check_path_inout(&bp.root, &bp.fields, *span);
                                    if let Some(it) = self.check_expr(index, Ctx::Share) {
                                        if it.ty != Type::Int {
                                            self.err(
                                                "E0101",
                                                format!(
                                                    "Bytes index must be 'int', got '{}'",
                                                    it.ty
                                                ),
                                                *span,
                                            );
                                        }
                                    }
                                    elem_opt = Some(Type::Int);
                                }
                                other => {
                                    self.err(
                                        "E0101",
                                        format!("cannot index-assign value of type '{}'", other),
                                        *span,
                                    );
                                }
                            }
                        }
                        if let Some(vt) = self.check_expr(value, Ctx::Own) {
                            if let Some(elem) = &elem_opt {
                                if &vt.ty != elem {
                                    self.err(
                                        "E0101",
                                        format!(
                                            "cannot assign '{}' to index element of type '{}'",
                                            vt.ty, elem
                                        ),
                                        *span,
                                    );
                                }
                            }
                        }
                    } else {
                        self.err(
                            "E0206",
                            "Vec index assignment requires a mutable Vec variable or field path",
                            *span,
                        );
                    }
                    return Flow::fall();
                }
                if let Some(p) = expr_path(target) {
                    let target_ty =
                        self.check_path_mutate_assign(&p.root, &p.fields, p.span, *span);
                    let val_ty = self.check_expr(value, Ctx::Own).map(|i| i.ty);
                    if let (Some(tt), Some(vt)) = (&target_ty, &val_ty) {
                        if tt != vt {
                            self.err(
                                "E0101",
                                format!(
                                    "cannot assign '{}' to '{}' of type '{}'",
                                    vt,
                                    format_path(&p.root, &p.fields),
                                    tt
                                ),
                                *span,
                            );
                        }
                    }
                    if target_ty.is_some() {
                        self.mark_assigned(&p.root, &p.fields);
                    }
                } else {
                    self.err("E0002", "invalid assignment target", *span);
                }
                Flow::fall()
            }
            Stmt::Return { value, span } => {
                match (&self.ret_ty, value) {
                    (Type::Unit, None) => {}
                    (Type::Unit, Some(_)) => {
                        self.err("E0101", "cannot return a value from unit function", *span);
                    }
                    (expected, None) => {
                        self.err(
                            "E0101",
                            format!("missing return value of type '{}'", expected),
                            *span,
                        );
                    }
                    (expected, Some(expr)) => {
                        let expected = expected.clone();
                        if let Some(actual) = self.check_expr(expr, Ctx::Own) {
                            if actual.ty != expected {
                                self.err(
                                    "E0101",
                                    format!(
                                        "return type mismatch: expected '{}', got '{}'",
                                        expected, actual.ty
                                    ),
                                    *span,
                                );
                            }
                        }
                    }
                }
                self.check_defers(1);
                Flow {
                    falls: false,
                    continues: false,
                    breaks: false,
                    returns: true,
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
                span,
            } => {
                if let Some(ci) = self.check_expr(cond, Ctx::Share) {
                    if ci.ty != Type::Bool {
                        self.err(
                            "E0101",
                            format!("'if' condition must be 'bool', got '{}'", ci.ty),
                            *span,
                        );
                    }
                }
                let before = self.scopes.clone();
                self.scopes.push(HashMap::new());
                let then_flow = self.check_stmts(then_body);
                self.scopes.pop();
                let after_then = self.scopes.clone();

                self.scopes = before.clone();
                self.scopes.push(HashMap::new());
                let else_flow = self.check_stmts(else_body);
                self.scopes.pop();
                let after_else = self.scopes.clone();

                let then_carries = then_flow.falls;
                let else_carries = else_flow.falls;

                self.scopes = before.clone();
                for (depth, scope) in before.iter().enumerate() {
                    for name in scope.keys() {
                        let bt = after_then[depth].get(name);
                        let be = after_else[depth].get(name);
                        let chosen = match (then_carries, else_carries) {
                            (true, true) => match (bt, be) {
                                (Some(t), Some(e)) => {
                                    let mut moved_fields = t.moved_fields.clone();
                                    for f in &e.moved_fields {
                                        moved_fields.insert(f.clone());
                                    }
                                    Some((
                                        t.initialized && e.initialized,
                                        t.moved || e.moved,
                                        moved_fields,
                                    ))
                                }
                                (Some(t), None) => {
                                    Some((t.initialized, t.moved, t.moved_fields.clone()))
                                }
                                (None, Some(e)) => {
                                    Some((e.initialized, e.moved, e.moved_fields.clone()))
                                }
                                (None, None) => None,
                            },
                            (true, false) => {
                                bt.map(|t| (t.initialized, t.moved, t.moved_fields.clone()))
                            }
                            (false, true) => {
                                be.map(|e| (e.initialized, e.moved, e.moved_fields.clone()))
                            }
                            (false, false) => None,
                        };
                        if let Some((initialized, moved, moved_fields)) = chosen {
                            if let Some(b) = self.scopes[depth].get_mut(name) {
                                b.initialized = initialized;
                                b.moved = moved;
                                b.moved_fields = moved_fields;
                            }
                        }
                    }
                }

                Flow {
                    falls: then_flow.falls || else_flow.falls,
                    continues: then_flow.continues || else_flow.continues,
                    breaks: then_flow.breaks || else_flow.breaks,
                    returns: then_flow.returns || else_flow.returns,
                }
            }
            Stmt::While { cond, body, span } => {
                let entry = self.scopes.clone();
                if let Some(ci) = self.check_expr(cond, Ctx::Share) {
                    if ci.ty != Type::Bool {
                        self.err(
                            "E0101",
                            format!("'while' condition must be 'bool', got '{}'", ci.ty),
                            *span,
                        );
                    }
                }
                let before = self.scopes.clone();
                self.loops.push((entry, "while"));
                self.scopes.push(HashMap::new());
                let body_flow = self.check_stmts(body);
                self.scopes.pop();
                let after_body = self.scopes.clone();
                let (entry, kind) = self.loops.pop().expect("loop");
                if body_flow.falls {
                    self.loop_move_analysis(&entry, &after_body, kind, *span);
                }
                self.merge_loop_state(&before, &after_body);
                Flow {
                    falls: true,
                    continues: false,
                    breaks: false,
                    returns: body_flow.returns,
                }
            }
            Stmt::For {
                var,
                iter,
                body,
                span,
            } => {
                let p = match expr_path(iter) {
                    Some(p) => p,
                    None => {
                        self.err(
                            "E0101",
                            "'for' loop iterator must be a Vec variable or field path",
                            *span,
                        );
                        return Flow::fall();
                    }
                };
                let iter_ty = match self.resolve_path_type(&p.root, &p.fields, p.span) {
                    Some(t) => t,
                    None => return Flow::fall(),
                };
                let elem = match iter_ty {
                    Type::Vec(elem) => *elem,
                    Type::Bytes => Type::Int,
                    other => {
                        self.err(
                            "E0101",
                            format!("'for' loop requires a Vec or Bytes iterator, got '{}'", other),
                            p.span,
                        );
                        return Flow::fall();
                    }
                };
                let _ = self.check_path_share(&p.root, &p.fields, p.span);
                let before = self.scopes.clone();
                self.loops.push((before.clone(), "for"));
                self.locks.push(PathKey {
                    declaration: self.lookup(&p.root).expect("checked iterator").declaration,
                    root: p.root.clone(),
                    fields: p.fields.clone(),
                });
                self.scopes.push(HashMap::new());
                self.scopes.last_mut().expect("scope").insert(
                    var.clone(),
                    Binding {
                        declaration: p.span,
                        ty: elem,
                        mutable: false,
                        borrowed: Some(ParamMode::In),
                        initialized: true,
                        moved: false,
                        moved_fields: BTreeSet::new(),
                    },
                );
                let body_flow = self.check_stmts(body);
                self.scopes.pop();
                self.locks.pop();
                let after_body = self.scopes.clone();
                let (entry, kind) = self.loops.pop().expect("loop");
                if body_flow.falls {
                    self.loop_move_analysis(&entry, &after_body, kind, *span);
                }
                self.merge_loop_state(&before, &after_body);
                Flow {
                    falls: true,
                    continues: false,
                    breaks: false,
                    returns: body_flow.returns,
                }
            }
            Stmt::Defer { body, span } => {
                let _ = span;
                self.pending.push(Deferred {
                    depth: self.scopes.len(),
                    visible: self.scopes.last().expect("scope").keys().cloned().collect(),
                    body: body.clone(),
                });
                Flow::fall()
            }
            Stmt::Break { span } | Stmt::Continue { span } => {
                // Check this edge before a later assignment on a different path
                // can mask a move. Only scopes inside this loop unwind here.
                if let Some((entry, kind)) = self.loops.last().cloned() {
                    self.check_defers(entry.len() + 1);
                    self.loop_move_analysis(&entry, &self.scopes.clone(), kind, *span);
                }
                Flow {
                    falls: false,
                    continues: matches!(stmt, Stmt::Continue { .. }),
                    breaks: matches!(stmt, Stmt::Break { .. }),
                    returns: false,
                }
            }
            Stmt::ExprStmt { expr: Expr::Block { body, ty: Type::Unit, .. }, .. } => {
                self.scopes.push(HashMap::new());
                let flow = self.check_stmts(body);
                self.scopes.pop();
                flow
            }
            Stmt::ExprStmt { expr, .. } => {
                let _ = self.check_expr(expr, Ctx::Share);
                Flow::fall()
            }
        }
    }

    fn loop_move_analysis(
        &mut self,
        before: &[HashMap<String, Binding>],
        after_body: &[HashMap<String, Binding>],
        kind: &str,
        span: Span,
    ) {
        let mut errors: Vec<String> = Vec::new();
        for (depth, scope) in before.iter().enumerate() {
            for (name, bb) in scope {
                let ab = match after_body.get(depth).and_then(|s| s.get(name)) {
                    Some(b) => b,
                    None => continue,
                };
                if !bb.moved && ab.moved {
                    errors.push(format!(
                        "value '{}' moved inside '{}' loop without re-initialization",
                        name, kind
                    ));
                }
                for f in &ab.moved_fields {
                    if !bb.moved_fields.contains(f) {
                        errors.push(format!(
                            "value '{}.{}' moved inside '{}' loop without re-initialization",
                            name, f, kind
                        ));
                    }
                }
            }
        }
        for msg in errors {
            self.err("E0201", msg, span);
        }
    }

    fn merge_loop_state(
        &mut self,
        before: &[HashMap<String, Binding>],
        after_body: &[HashMap<String, Binding>],
    ) {
        self.scopes = before.to_vec();
        for (depth, scope) in self.scopes.iter_mut().enumerate() {
            for (name, b) in scope.iter_mut() {
                let bb = &before[depth][name];
                if let Some(ab) = after_body.get(depth).and_then(|s| s.get(name)) {
                    b.initialized = bb.initialized;
                    b.moved = bb.moved || ab.moved;
                    let mut mf = bb.moved_fields.clone();
                    for f in &ab.moved_fields {
                        mf.insert(f.clone());
                    }
                    b.moved_fields = mf;
                }
            }
        }
    }

    // Nested calls share the enclosing call's access list. Compare each
    // path with earlier arguments, using the mode from normal type checking.
    fn record_access(&mut self, root: &str, fields: &[String], mode: AccessMode, span: Span) {
        if self.prior_args.is_empty() {
            return;
        }
        // An arm binding can shadow a caller variable with the same name.
        let Some(declaration) = self.lookup(root).map(|b| b.declaration) else { return };
        if let Some(other) = self
            .prior_args
            .iter()
            .flat_map(|range| &self.accesses[range.clone()])
            .find(|other| {
                declaration == other.declaration
                    && (mode.exclusive() || other.mode.exclusive())
                    && paths_overlap(root, fields, &other.root, &other.fields)
            })
        {
            self.err(
                "E0202",
                format!(
                    "exclusivity violation: conflicting accesses to '{}' and '{}'",
                    format_path(&other.root, &other.fields),
                    format_path(root, fields)
                ),
                span,
            );
        }
        self.accesses.push(PathAccess {
            declaration,
            root: root.to_owned(),
            fields: fields.to_vec(),
            mode,
        });
    }

    fn check_argument_type(&mut self, expected: &Type, actual: &Type, span: Span) {
        if expected == actual {
            return;
        }
        if let Type::Struct(n) = expected {
            if self.structs.get(n).is_some_and(|d| d.interface) {
                if !satisfies(self.methods, self.structs, actual, n) {
                    self.err("E0303", format!("{actual} does not satisfy {n}"), span);
                }
                return;
            }
        }
        self.err(
            "E0101",
            format!("argument type mismatch: expected '{expected}', got '{actual}'"),
            span,
        );
    }

    fn check_call_args(
        &mut self,
        label: &str,
        params: &[(ParamMode, Type)],
        args: &[CallArg],
        span: Span,
    ) -> bool {
        if args.len() != params.len() {
            self.err(
                "E0101",
                format!(
                    "'{}' expects {} argument(s), got {}",
                    label,
                    params.len(),
                    args.len()
                ),
                span,
            );
            return false;
        }
        for (arg, (pm, pty)) in args.iter().zip(params.iter()) {
            self.prior_args.last_mut().expect("active call").end = self.accesses.len();
            match pm {
                ParamMode::In => {
                    if arg.mode != ArgMode::In {
                        self.err(
                            "E0206",
                            "parameter expects default 'in' borrow without 'inout' or 'move' marker",
                            arg.span,
                        );
                    }
                    if let Some(actual) = self.check_expr(&arg.expr, Ctx::Share) {
                        self.check_argument_type(pty, &actual.ty, arg.span);
                    }
                }
                ParamMode::InOut => {
                    if arg.mode != ArgMode::InOut {
                        self.err(
                            "E0206",
                            "parameter requires explicit 'inout' marker at call site",
                            arg.span,
                        );
                    }
                    if let Some(p) = expr_path(&arg.expr) {
                        if let Some(actual) = self.check_path_inout(&p.root, &p.fields, p.span) {
                            self.check_argument_type(pty, &actual, arg.span);
                        }
                    } else {
                        self.err(
                            "E0206",
                            "'inout' argument must be a mutable variable or field",
                            arg.span,
                        );
                    }
                }
                ParamMode::Sink => {
                    if self.is_copy(pty) {
                        if arg.mode == ArgMode::InOut {
                            self.err(
                                "E0206",
                                "cannot pass 'inout' to a 'sink' parameter",
                                arg.span,
                            );
                        }
                        if let Some(actual) = self.check_expr(&arg.expr, Ctx::Share) {
                            if actual.ty != *pty {
                                self.err(
                                    "E0101",
                                    format!(
                                        "argument type mismatch: expected '{}', got '{}'",
                                        pty, actual.ty
                                    ),
                                    arg.span,
                                );
                            }
                        }
                    } else if let Some(p) = expr_path(&arg.expr) {
                        if arg.mode != ArgMode::Move {
                            self.err(
                                "E0206",
                                format!(
                                    "passing owned '{}' to 'sink' parameter requires explicit 'move {}'",
                                    pty,
                                    format_path(&p.root, &p.fields)
                                ),
                                arg.span,
                            );
                        }
                        if let Some(actual) = self.check_path_move(&p.root, &p.fields, p.span) {
                            if actual != *pty {
                                self.err(
                                    "E0101",
                                    format!(
                                        "argument type mismatch: expected '{}', got '{}'",
                                        pty, actual
                                    ),
                                    arg.span,
                                );
                            }
                        }
                    } else {
                        if arg.mode == ArgMode::InOut {
                            self.err(
                                "E0206",
                                "cannot pass 'inout' to a 'sink' parameter",
                                arg.span,
                            );
                        }
                        if let Some(actual) = self.check_expr(&arg.expr, Ctx::Own) {
                            if actual.ty != *pty {
                                self.err(
                                    "E0101",
                                    format!(
                                        "argument type mismatch: expected '{}', got '{}'",
                                        pty, actual.ty
                                    ),
                                    arg.span,
                                );
                            }
                        }
                    }
                }
            }
        }
        // A path receiver is checked after the explicit arguments.
        self.prior_args.last_mut().expect("active call").end = self.accesses.len();
        true
    }

    fn string_method_sig(&self, method: &str) -> Option<FnSig> {
        match method {
            "len" => Some(FnSig {
                params: vec![],
                ret: Type::Int,
            }),
            "is_empty" => Some(FnSig {
                params: vec![],
                ret: Type::Bool,
            }),
            "clone" => Some(FnSig {
                params: vec![],
                ret: Type::String,
            }),
            "concat" => Some(FnSig {
                params: vec![(ParamMode::In, Type::String)],
                ret: Type::String,
            }),
            _ => None,
        }
    }

    fn check_method_visibility(&mut self, s: &str, method: &str, span: Span) -> bool {
        if let Some(&(is_pub, mmod)) = self.method_vis.get(&(s.to_string(), method.to_string())) {
            let smod = self
                .structs
                .get(s)
                .map(|d| d.module)
                .unwrap_or(usize::MAX);
            if !is_pub && smod != self.module && mmod != self.module && mmod != usize::MAX {
                self.err(
                    "E0602",
                    format!("method '{}' on '{}' is private", method, s),
                    span,
                );
                return false;
            }
        }
        true
    }

    fn check_method_call(
        &mut self,
        receiver: &Expr,
        method: &str,
        args: &[CallArg],
        span: Span,
    ) -> Option<ExprInfo> {
        if let Some(p) = expr_path(receiver) {
            let rty = self.resolve_path_type(&p.root, &p.fields, p.span)?;
            match rty {
                Type::String => {
                    let sig = match self.string_method_sig(method) {
                        Some(s) => s,
                        None => {
                            self.err(
                                "E0102",
                                format!("unknown method '{}' on type 'String'", method),
                                span,
                            );
                            return None;
                        }
                    };
                    let _ = self.check_call_args(
                        &format!("String.{}", method),
                        &sig.params,
                        args,
                        span,
                    );
                    let _ = self.check_path_share(&p.root, &p.fields, p.span);
                    Some(ExprInfo {
                        ty: sig.ret,
                        borrowed: false,
                    })
                }
                Type::Vec(elem) => {
                    let elem = *elem;
                    match method {
                        "len" | "is_empty" => {
                            let ret = if method == "len" {
                                Type::Int
                            } else {
                                Type::Bool
                            };
                            let _ =
                                self.check_call_args(&format!("Vec.{}", method), &[], args, span);
                            let _ = self.check_path_share(&p.root, &p.fields, p.span);
                            Some(ExprInfo {
                                ty: ret,
                                borrowed: false,
                            })
                        }
                        "push" => {
                            let params = vec![(ParamMode::Sink, elem)];
                            let _ = self.check_call_args("Vec.push", &params, args, span);
                            let _ = self.check_path_inout(&p.root, &p.fields, p.span);
                            Some(ExprInfo {
                                ty: Type::Unit,
                                borrowed: false,
                            })
                        }
                        _ => {
                            self.err(
                                "E0102",
                                format!("unknown method '{}' on type 'Vec'", method),
                                span,
                            );
                            None
                        }
                    }
                }
                Type::Struct(s) => {
                    let sig = match self.methods.get(&s).and_then(|m| m.get(method)) {
                        Some(sig) => sig.clone(),
                        None => {
                            self.err(
                                "E0102",
                                format!("unknown method '{}' on struct '{}'", method, s),
                                span,
                            );
                            return None;
                        }
                    };
                    if !self.check_method_visibility(&s, method, span) {
                        return Some(ExprInfo {
                            ty: sig.ret,
                            borrowed: false,
                        });
                    }
                    let self_mode = sig.params.first().map(|p| p.0).unwrap_or(ParamMode::In);
                    let arg_params = sig.params[1..].to_vec();
                    let _ =
                        self.check_call_args(&format!("{}.{}", s, method), &arg_params, args, span);
                    match self_mode {
                        ParamMode::In => {
                            let _ = self.check_path_share(&p.root, &p.fields, p.span);
                        }
                        ParamMode::InOut => {
                            let _ = self.check_path_inout(&p.root, &p.fields, p.span);
                        }
                        ParamMode::Sink => {
                            let _ = self.check_path_move(&p.root, &p.fields, p.span);
                        }
                    }
                    Some(ExprInfo {
                        ty: sig.ret,
                        borrowed: false,
                    })
                }
                other => {
                    self.err(
                        "E0102",
                        format!("unknown method '{}' on type '{}'", method, other),
                        span,
                    );
                    None
                }
            }
        } else {
            let info = self.check_expr(receiver, Ctx::Share)?;
            match info.ty.clone() {
                Type::String => {
                    let sig = match self.string_method_sig(method) {
                        Some(s) => s,
                        None => {
                            self.err(
                                "E0102",
                                format!("unknown method '{}' on type 'String'", method),
                                span,
                            );
                            return None;
                        }
                    };
                    let _ = self.check_call_args(
                        &format!("String.{}", method),
                        &sig.params,
                        args,
                        span,
                    );
                    Some(ExprInfo {
                        ty: sig.ret,
                        borrowed: false,
                    })
                }
                Type::Vec(_) => match method {
                    "len" | "is_empty" => {
                        let ret = if method == "len" {
                            Type::Int
                        } else {
                            Type::Bool
                        };
                        let _ = self.check_call_args(&format!("Vec.{}", method), &[], args, span);
                        Some(ExprInfo {
                            ty: ret,
                            borrowed: false,
                        })
                    }
                    "push" => {
                        self.err(
                            "E0206",
                            "Vec.push requires a mutable Vec variable or field receiver",
                            span,
                        );
                        Some(ExprInfo {
                            ty: Type::Unit,
                            borrowed: false,
                        })
                    }
                    _ => {
                        self.err(
                            "E0102",
                            format!("unknown method '{}' on type 'Vec'", method),
                            span,
                        );
                        None
                    }
                },
                Type::Struct(s) => {
                    let sig = match self.methods.get(&s).and_then(|m| m.get(method)) {
                        Some(sig) => sig.clone(),
                        None => {
                            self.err(
                                "E0102",
                                format!("unknown method '{}' on struct '{}'", method, s),
                                span,
                            );
                            return None;
                        }
                    };
                    if !self.check_method_visibility(&s, method, span) {
                        return Some(ExprInfo {
                            ty: sig.ret,
                            borrowed: false,
                        });
                    }
                    let self_mode = sig.params.first().map(|p| p.0).unwrap_or(ParamMode::In);
                    match self_mode {
                        ParamMode::InOut => {
                            self.err(
                                "E0206",
                                "'inout self' method requires a mutable variable or field receiver",
                                span,
                            );
                        }
                        ParamMode::Sink => {
                            if !self.is_copy(&info.ty) && info.borrowed {
                                self.err(
                                    "E0203",
                                    "cannot move out of borrowed value as 'sink self'",
                                    span,
                                );
                            }
                        }
                        ParamMode::In => {}
                    }
                    let arg_params = sig.params[1..].to_vec();
                    let _ =
                        self.check_call_args(&format!("{}.{}", s, method), &arg_params, args, span);
                    Some(ExprInfo {
                        ty: sig.ret,
                        borrowed: false,
                    })
                }
                other => {
                    self.err(
                        "E0102",
                        format!("unknown method '{}' on type '{}'", method, other),
                        span,
                    );
                    None
                }
            }
        }
    }

    fn check_expr(&mut self, expr: &Expr, ctx: Ctx) -> Option<ExprInfo> {
        let ctor = matches!(expr, Expr::StructLit { name, .. }
            if self.structs.get(name).is_some_and(|d| !d.variants.is_empty()));
        if !ctor && !matches!(expr, Expr::Call { .. } | Expr::MethodCall { .. }) {
            return self.check_expr_inner(expr, ctx);
        }

        // Each range covers completed arguments of one active call. Keep
        // nested accesses for the parent, but never across independent calls.
        let start = self.accesses.len();
        self.prior_args.push(start..start);
        let result = self.check_expr_inner(expr, ctx);
        self.prior_args.pop();
        if self.prior_args.is_empty() {
            self.accesses.clear();
        }
        result
    }

    fn check_expr_inner(&mut self, expr: &Expr, ctx: Ctx) -> Option<ExprInfo> {
        match expr {
            Expr::Match { .. } | Expr::Try { .. } => unreachable!("unlowered M2 expression"),
            Expr::Block { body, result, ty, span } => {
                self.scopes.push(HashMap::new());
                let flow = self.check_stmts(body);
                if flow.falls && *ty != Type::Unit {
                    self.check_path_move(result, &[], *span);
                }
                self.scopes.pop();
                Some(ExprInfo { ty: ty.clone(), borrowed: false })
            }
            Expr::IntLit(_) => Some(ExprInfo {
                ty: Type::Int,
                borrowed: false,
            }),
            Expr::FloatLit(_) => Some(ExprInfo {
                ty: Type::F64,
                borrowed: false,
            }),
            Expr::BoolLit(_) => Some(ExprInfo {
                ty: Type::Bool,
                borrowed: false,
            }),
            Expr::UnitLit => Some(ExprInfo {
                ty: Type::Unit,
                borrowed: false,
            }),
            Expr::StringLit(_) => Some(ExprInfo {
                ty: Type::String,
                borrowed: false,
            }),
            Expr::Ident(name, span) => {
                if let Some(p) = expr_path(expr) {
                    match ctx {
                        Ctx::Share => {
                            let ty = self.check_path_share(&p.root, &p.fields, p.span)?;
                            let borrowed = !self.is_copy(&ty);
                            Some(ExprInfo { ty, borrowed })
                        }
                        Ctx::Own => {
                            let ty = self.check_path_move(&p.root, &p.fields, p.span)?;
                            Some(ExprInfo {
                                ty,
                                borrowed: false,
                            })
                        }
                    }
                } else {
                    self.err("E0102", format!("undefined variable '{}'", name), *span);
                    None
                }
            }
            Expr::Field { base, field, span } => {
                if let Some(p) = expr_path(expr) {
                    match ctx {
                        Ctx::Share => {
                            let ty = self.check_path_share(&p.root, &p.fields, p.span)?;
                            let borrowed = !self.is_copy(&ty);
                            Some(ExprInfo { ty, borrowed })
                        }
                        Ctx::Own => {
                            let ty = self.check_path_move(&p.root, &p.fields, p.span)?;
                            Some(ExprInfo {
                                ty,
                                borrowed: false,
                            })
                        }
                    }
                } else {
                    let base_info = self.check_expr(base, Ctx::Share)?;
                    let sname = match &base_info.ty {
                        Type::Struct(s) => s.clone(),
                        other => {
                            self.err(
                                "E0102",
                                format!("cannot access field '{}' on type '{}'", field, other),
                                *span,
                            );
                            return None;
                        }
                    };
                    let fty = match self.structs.get(&sname).and_then(|d| {
                        d.fields.iter().find(|(n, _)| n == field).map(|(_, t)| t.clone())
                    }) {
                        Some(t) => t,
                        None => {
                            self.err(
                                "E0102",
                                format!("unknown field '{}' on struct '{}'", field, sname),
                                *span,
                            );
                            return None;
                        }
                    };
                    let copy = self.is_copy(&fty);
                    let borrowed_from_base = !copy && base_info.borrowed;
                    if ctx == Ctx::Own && !copy && borrowed_from_base {
                        self.err(
                            "E0203",
                            format!("cannot move out of borrowed value through field '{}'", field),
                            *span,
                        );
                        return Some(ExprInfo {
                            ty: fty,
                            borrowed: true,
                        });
                    }
                    let borrowed = match ctx {
                        Ctx::Share => !copy && base_info.borrowed,
                        Ctx::Own => false,
                    };
                    Some(ExprInfo { ty: fty, borrowed })
                }
            }
            Expr::Index { base, index, span } => {
                let base_info = self.check_expr(base, Ctx::Share)?;
                let is_bytes = matches!(base_info.ty, Type::Bytes);
                let elem = match &base_info.ty {
                    Type::Vec(e) => (**e).clone(),
                    Type::Bytes => Type::Int,
                    other => {
                        self.err(
                            "E0101",
                            format!("cannot index value of type '{}'", other),
                            *span,
                        );
                        return None;
                    }
                };
                if let Some(ii) = self.check_expr(index, Ctx::Share) {
                    if ii.ty != Type::Int {
                        self.err(
                            "E0101",
                            format!(
                                "{} index must be 'int', got '{}'",
                                if is_bytes { "Bytes" } else { "Vec" },
                                ii.ty
                            ),
                            *span,
                        );
                    }
                }
                let copy = self.is_copy(&elem);
                if ctx == Ctx::Own && !copy {
                    self.err(
                        "E0203",
                        "cannot move out of an indexed Vec element; borrow it or clone it",
                        *span,
                    );
                    return Some(ExprInfo {
                        ty: elem,
                        borrowed: true,
                    });
                }
                Some(ExprInfo {
                    ty: elem,
                    borrowed: !copy,
                })
            }
            Expr::Unary { op, expr, span } => {
                let inner = self.check_expr(expr, Ctx::Share)?;
                match (op, &inner.ty) {
                    (UnaryOp::Neg, Type::Int) => Some(ExprInfo {
                        ty: Type::Int,
                        borrowed: false,
                    }),
                    (UnaryOp::Neg, Type::F64) => Some(ExprInfo {
                        ty: Type::F64,
                        borrowed: false,
                    }),
                    (UnaryOp::Not, Type::Bool) => Some(ExprInfo {
                        ty: Type::Bool,
                        borrowed: false,
                    }),
                    _ => {
                        self.err(
                            "E0101",
                            format!("invalid unary operand type '{}'", inner.ty),
                            *span,
                        );
                        None
                    }
                }
            }
            Expr::Binary {
                op,
                left,
                right,
                span,
            } => {
                let lt = self.check_expr(left, Ctx::Share)?.ty;
                let rt = self.check_expr(right, Ctx::Share)?.ty;
                match op {
                    BinOp::Add => {
                        if lt == Type::Int && rt == Type::Int {
                            Some(ExprInfo {
                                ty: Type::Int,
                                borrowed: false,
                            })
                        } else if lt == Type::F64 && rt == Type::F64 {
                            Some(ExprInfo {
                                ty: Type::F64,
                                borrowed: false,
                            })
                        } else if lt == Type::String && rt == Type::String {
                            Some(ExprInfo {
                                ty: Type::String,
                                borrowed: false,
                            })
                        } else {
                            self.err(
                                "E0101",
                                format!(
                                    "'+' requires 'int' or 'String' operands, got '{}' and '{}'",
                                    lt, rt
                                ),
                                *span,
                            );
                            None
                        }
                    }
                    BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                        if lt == Type::Int && rt == Type::Int {
                            Some(ExprInfo {
                                ty: Type::Int,
                                borrowed: false,
                            })
                        } else if lt == Type::F64 && rt == Type::F64 && *op != BinOp::Mod {
                            Some(ExprInfo {
                                ty: Type::F64,
                                borrowed: false,
                            })
                        } else {
                            self.err(
                                "E0101",
                                format!(
                                    "arithmetic operator requires matching 'int' or 'f64', got '{}' and '{}'",
                                    lt, rt
                                ),
                                *span,
                            );
                            None
                        }
                    }
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        if (lt == Type::Int && rt == Type::Int)
                            || (lt == Type::F64 && rt == Type::F64)
                        {
                            Some(ExprInfo {
                                ty: Type::Bool,
                                borrowed: false,
                            })
                        } else {
                            self.err(
                                "E0101",
                                format!(
                                    "comparison operator requires matching 'int' or 'f64', got '{}' and '{}'",
                                    lt, rt
                                ),
                                *span,
                            );
                            None
                        }
                    }
                    BinOp::And | BinOp::Or => {
                        if lt == Type::Bool && rt == Type::Bool {
                            Some(ExprInfo {
                                ty: Type::Bool,
                                borrowed: false,
                            })
                        } else {
                            self.err(
                                "E0101",
                                format!(
                                    "logical operator requires 'bool', got '{}' and '{}'",
                                    lt, rt
                                ),
                                *span,
                            );
                            None
                        }
                    }
                    BinOp::Eq | BinOp::Ne => {
                        let id_equal = lt == rt
                            && matches!(&lt, Type::Struct(n) if matches!(
                                self.structs.get(n).and_then(|d| d.builtin.as_ref()),
                                Some(Builtin::Id(_))
                            ));
                        let ok = (lt == rt
                            && matches!(lt, Type::Bool | Type::Int | Type::F64))
                            || (lt == Type::String && rt == Type::String)
                            || id_equal;
                        if ok {
                            Some(ExprInfo {
                                ty: Type::Bool,
                                borrowed: false,
                            })
                        } else {
                            self.err(
                                "E0101",
                                format!(
                                    "equality requires matching scalar or String types, got '{}' and '{}'",
                                    lt, rt
                                ),
                                *span,
                            );
                            None
                        }
                    }
                }
            }
            Expr::Call { callee, args, span } => {
                let sig = match self.sigs.get(callee) {
                    Some(s) => s.clone(),
                    None => {
                        self.err("E0102", format!("undefined function '{}'", callee), *span);
                        return None;
                    }
                };
                let _ = self.check_call_args(callee, &sig.params, args, *span);
                Some(ExprInfo {
                    ty: sig.ret,
                    borrowed: false,
                })
            }
            Expr::MethodCall {
                receiver,
                method,
                args,
                span,
            } => self.check_method_call(receiver, method, args, *span),
            Expr::StructLit { name, fields, span } => {
                let def = match self.structs.get(name) {
                    Some(d) => d.clone(),
                    None => {
                        self.err("E0102", format!("undefined struct '{}'", name), *span);
                        return None;
                    }
                };
                let mut provided: BTreeSet<String> = BTreeSet::new();
                for (fname, fexpr, fspan) in fields {
                    if !def.variants.is_empty() {
                        self.prior_args.last_mut().expect("variant constructor").end = self.accesses.len();
                    }
                    if !provided.insert(fname.clone()) {
                        self.err(
                            "E0103",
                            format!("duplicate field '{}' in struct literal '{}'", fname, name),
                            *fspan,
                        );
                        continue;
                    }
                    let fty = match def.fields.iter().find(|(n, _)| n == fname) {
                        Some((_, t)) => t.clone(),
                        None => {
                            self.err(
                                "E0102",
                                format!("unknown field '{}' on struct '{}'", fname, name),
                                *fspan,
                            );
                            continue;
                        }
                    };
                    if let Some(actual) = self.check_expr(fexpr, Ctx::Own) {
                        if actual.ty != fty {
                            self.err(
                                "E0101",
                                format!(
                                    "field '{}' of struct '{}' expects '{}', got '{}'",
                                    fname, name, fty, actual.ty
                                ),
                                *fspan,
                            );
                        }
                    }
                }
                for (fname, _) in &def.fields {
                    if def.variants.is_empty() && !provided.contains(fname) {
                        self.err(
                            "E0101",
                            format!("missing field '{}' in struct literal '{}'", fname, name),
                            *span,
                        );
                    }
                }
                Some(ExprInfo {
                    ty: Type::Struct(name.clone()),
                    borrowed: false,
                })
            }
            Expr::VecNew { elem, span } => {
                let struct_names: BTreeSet<String> = self.structs.keys().cloned().collect();
                validate_type(
                    &Type::Vec(Box::new(elem.clone())),
                    *span,
                    TypeCtx::VecElem,
                    &struct_names,
                    &self.file,
                    &mut self.diags,
                );
                Some(ExprInfo {
                    ty: Type::Vec(Box::new(elem.clone())),
                    borrowed: false,
                })
            }
        }
    }
}

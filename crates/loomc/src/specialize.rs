//! Instantiate templates before MVS. Lower matches and propagation to scoped
//! lets, branches and returns so all control-flow edges use the same checker.
use crate::ast::*;
use crate::data_m5_spec::{DataRet, DataTy, M5_FS_FNS, M5_JSON_FNS, M5_TIME_FNS};
use crate::stdlib_m5_spec::{M5Ret, M5Ty, M5_BYTES_METHODS, M5_SCALAR_FNS, M5_STRING_METHODS};
use std::collections::{BTreeMap as Map, BTreeSet as Set, VecDeque};

type Env = Map<String, Type>;
type Checked<T> = Result<T, Diagnostic>;
struct Context {
    outer: Env,
    captures: Set<String>,
    subst: Env,
    locals: Env,
    ret: Type,
}
struct Lower {
    cur_file: String,
    cur_module: usize,
    src: Program,
    out: Program,
    instances: Map<String, (String, Vec<Type>)>,
    signatures: Map<(Option<String>, String), Func>,
    queue: VecDeque<(Option<String>, Func, Env)>,
    serial: usize,
    depth: usize,
}

fn named(s: &str) -> Type {
    Type::Struct(s.into())
}
fn prelude(name: &str, params: &[&str], good: &str, bad: &str) -> StructDecl {
    let span = Span { line: 1, col: 1 };
    StructDecl {
        name: name.into(),
        generics: params.iter().map(|s| s.to_string()).collect(),
        variants: vec![
            Variant {
                name: good.into(),
                payload: vec![named("T")],
                span,
            },
            Variant {
                name: bad.into(),
                payload: params.iter().skip(1).map(|s| named(s)).collect(),
                span,
            },
        ],
        fields: vec![],
        span,
        builtin: None,
        is_pub: true,
        module: usize::MAX,
        file: String::new(),
    }
}

fn m5_ty(t: M5Ty) -> Type {
    match t {
        M5Ty::Int => Type::Int,
        M5Ty::Bool => Type::Bool,
        M5Ty::F64 => Type::F64,
        M5Ty::String => Type::String,
        M5Ty::Bytes => Type::Bytes,
        M5Ty::Unit => Type::Unit,
        M5Ty::VecString => Type::Vec(Box::new(Type::String)),
    }
}

fn data_ty(t: DataTy) -> Type {
    match t {
        DataTy::Int => Type::Int,
        DataTy::Bool => Type::Bool,
        DataTy::F64 => Type::F64,
        DataTy::String => Type::String,
        DataTy::Unit => Type::Unit,
        DataTy::VecString => Type::Vec(Box::new(Type::String)),
        DataTy::JsonValue => named("JsonValue"),
        DataTy::VecJsonValue => Type::Vec(Box::new(named("JsonValue"))),
    }
}

fn json_builtin_decls() -> Vec<StructDecl> {
    let span = Span { line: 1, col: 1 };
    let variant = |name: &str, payload: Vec<Type>| Variant {
        name: name.into(),
        payload,
        span,
    };
    vec![
        StructDecl {
            name: "JsonValue".into(),
            generics: vec![],
            variants: vec![
                variant("Null", vec![]),
                variant("Bool", vec![Type::Bool]),
                variant("Int", vec![Type::Int]),
                variant("Float", vec![Type::F64]),
                variant("Str", vec![Type::String]),
                variant("Arr", vec![Type::Vec(Box::new(named("JsonValue")))]),
                variant("Obj", vec![Type::Vec(Box::new(named("JsonEntry")))]),
            ],
            fields: vec![],
            span,
            builtin: None,
            is_pub: true,
            module: usize::MAX,
            file: String::new(),
        },
        StructDecl {
            name: "JsonEntry".into(),
            generics: vec![],
            variants: vec![],
            fields: vec![
                FieldDecl {
                    name: "key".into(),
                    ty: Type::String,
                    span,
                },
                FieldDecl {
                    name: "value".into(),
                    ty: named("JsonValue"),
                    span,
                },
            ],
            span,
            builtin: None,
            is_pub: true,
            module: usize::MAX,
            file: String::new(),
        },
    ]
}

pub fn lower(mut src: Program, file: &str) -> Result<Program, Vec<Diagnostic>> {
    src.structs.push(prelude("Option", &["T"], "Some", "None"));
    src.structs
        .push(prelude("Result", &["T", "E"], "Ok", "Err"));
    src.structs.extend(json_builtin_decls());
    src.structs.extend(crate::desktop::desktop_struct_decls());
    let out = Program {
        channels: Map::new(),
        natives: Map::new(),
        interfaces: src.interfaces.clone(),
        obligations: vec![],
        imports: Vec::new(),
        modules: src.modules.clone(),
        hash_width: src.hash_width,
        functions: vec![],
        structs: vec![],
        methods: vec![],
        applications: Map::new(),
        externs: src.externs.clone(),
        desktop_use: None,
    };
    let mut l = Lower {
        cur_file: file.to_string(),
        cur_module: usize::MAX,
        src,
        out,
        instances: Map::new(),
        signatures: Map::new(),
        queue: VecDeque::new(),
        serial: 0,
        depth: 0,
    };
    l.run().map_err(|e| vec![e])?;
    if l.out.desktop_use.is_none() {
        l.out
            .structs
            .retain(|d| !crate::desktop::is_desktop_type(&d.name));
    }
    Ok(l.out)
}

fn mangle(base: &str, args: &[Type]) -> String {
    if args.is_empty() {
        return base.into();
    }
    let mut s = format!("LoomGen{}_{}", base.len(), base);
    for t in args {
        let a = match t {
            Type::Vec(inner) => format!("vec_{}", inner),
            Type::Struct(n) => format!("s_{n}"),
            Type::Unit => "unit".to_string(),
            _ => t.to_string(),
        };
        s.push_str(&format!("_{}_{}", a.len(), a));
    }
    s
}
fn local(name: String, ty: Type, init: Option<Expr>, span: Span) -> Stmt {
    Stmt::Let {
        name,
        mutable: false,
        ty: Some(ty),
        init,
        span,
    }
}
fn field(name: &str, f: String, span: Span) -> Expr {
    Expr::Field {
        base: Box::new(Expr::Ident(name.into(), span)),
        field: f,
        span,
    }
}
fn payload(tag: usize, index: usize) -> String {
    format!("data.v{tag}.p{index}")
}
fn test(name: &str, tag: usize, span: Span) -> Expr {
    Expr::Binary {
        op: BinOp::Eq,
        left: Box::new(field(name, "tag".into(), span)),
        right: Box::new(Expr::IntLit(tag as i64)),
        span,
    }
}

impl Lower {
    fn err(&self, span: Span, msg: &str) -> Diagnostic {
        Diagnostic::new("E0101", msg, &self.cur_file, span)
    }
    fn note_desktop(&mut self, builtin: &str, span: Span) {
        if self.out.desktop_use.is_none() {
            self.out.desktop_use = Some(DesktopUse {
                builtin: builtin.to_string(),
                file: self.cur_file.clone(),
                span,
            });
        }
    }
    fn fresh(&mut self) -> String {
        self.serial += 1;
        format!("@{}", self.serial)
    }
    fn run(&mut self) -> Checked<()> {
        let mut names = Set::from([
            "chan".to_string(),
            "Sender".to_string(),
            "Map".to_string(),
            "Pool".to_string(),
            "Id".to_string(),
        ]);
        for d in self.src.structs.clone() {
            if !d.file.is_empty() {
                self.cur_file = d.file.clone();
            }
            if !names.insert(d.name.clone()) {
                return Err(Diagnostic::new(
                    "E0103",
                    "duplicate type",
                    &self.cur_file,
                    d.span,
                ));
            }
            if d.generics.is_empty() {
                self.instantiate(&d.name, vec![], d.span)?;
            }
        }
        for m in &self.src.methods {
            if !m.func.file.is_empty() {
                self.cur_file = m.func.file.clone();
            }
            if self
                .src
                .interfaces
                .contains(&self.application(&m.struct_name).0)
                != m.signature
            {
                return Err(self.err(m.span, "interface cannot have an impl"));
            }
            let (owner, args) = self.application(&m.struct_name);
            if self.decl(&owner).is_none() {
                return Err(Diagnostic::new(
                    "E0102",
                    "unknown impl target",
                    &self.cur_file,
                    m.span,
                ));
            }
            let params = &m.func.generics;
            let arity = self.decl(&owner).unwrap().generics.len();
            if params.len() != arity
                || (!args.is_empty() && args != params.iter().map(|n| named(n)).collect::<Vec<_>>())
            {
                return Err(self.err(m.span, "impl type parameters must match target in order"));
            }
        }
        names.clear();
        let mut extern_names = Set::new();
        for e in self.src.externs.clone() {
            if !e.file.is_empty() {
                self.cur_file = e.file.clone();
            }
            if e.name.starts_with("LoomNative")
                || e.name.starts_with("LoomTask")
                || matches!(e.name.as_str(), "chan" | "main")
            {
                return Err(self.err(e.span, "reserved runtime name"));
            }
            if !extern_names.insert(e.name.clone()) {
                return Err(Diagnostic::new(
                    "E0103",
                    "duplicate function",
                    &self.cur_file,
                    e.span,
                ));
            }
            for p in &e.params {
                if p.mode != ParamMode::In {
                    return Err(Diagnostic::new(
                        "E0604",
                        "extern \"C\" parameters cannot use 'sink' or 'inout'",
                        &self.cur_file,
                        p.span,
                    ));
                }
                if !matches!(
                    p.ty,
                    Type::Int | Type::Bool | Type::String | Type::F64 | Type::RawPtr
                ) {
                    return Err(Diagnostic::new(
                        "E0604",
                        format!("unsupported extern parameter type '{}'", p.ty),
                        &self.cur_file,
                        p.span,
                    ));
                }
            }
            if !matches!(
                e.ret,
                Type::Int | Type::Bool | Type::Unit | Type::F64 | Type::RawPtr
            ) {
                return Err(Diagnostic::new(
                    "E0604",
                    if e.ret == Type::String {
                        "owned String return is not supported in extern \"C\"".to_string()
                    } else {
                        format!("unsupported extern return type '{}'", e.ret)
                    },
                    &self.cur_file,
                    e.span,
                ));
            }
        }
        for f in self.src.functions.clone() {
            if !f.file.is_empty() {
                self.cur_file = f.file.clone();
            }
            for (_, bound) in &f.bounds {
                if !self.src.interfaces.contains(bound) {
                    return Err(Diagnostic::new(
                        "E0303",
                        format!("unknown interface {bound}"),
                        &self.cur_file,
                        f.span,
                    ));
                }
            }
            if f.name.starts_with("LoomNative")
                || f.name.starts_with("LoomTask")
                || f.name == "chan"
            {
                return Err(self.err(f.span, "reserved runtime name"));
            }
            if !names.insert(f.name.clone()) || extern_names.contains(&f.name) {
                return Err(Diagnostic::new(
                    "E0103",
                    "duplicate function",
                    &self.cur_file,
                    f.span,
                ));
            }
            if f.generics.is_empty() {
                self.schedule(None, f, Env::new())?;
            }
        }
        while let Some((owner, mut f, subst)) = self.queue.pop_front() {
            if !f.file.is_empty() {
                self.cur_file = f.file.clone();
            }
            self.cur_module = f.module;
            let locals = f
                .params
                .iter()
                .map(|p| (p.name.clone(), p.ty.clone()))
                .collect();
            let mut cx = Context {
                outer: Env::new(),
                captures: Set::new(),
                subst,
                locals,
                ret: f.ret.clone(),
            };
            self.stmts(&mut cx, &mut f.body)?;
            if let Some(struct_name) = owner {
                self.out.methods.push(MethodDecl {
                    signature: self.src.interfaces.contains(&struct_name),
                    struct_name,
                    span: f.span,
                    func: f,
                });
            } else {
                self.out.functions.push(f)
            }
        }
        Ok(())
    }
    fn decl(&self, name: &str) -> Option<&StructDecl> {
        self.src.structs.iter().find(|d| d.name == name)
    }
    fn concrete(&self, name: &str) -> Option<&StructDecl> {
        self.out.structs.iter().find(|d| d.name == name)
    }
    fn application(&self, n: &str) -> (String, Vec<Type>) {
        self.src
            .applications
            .get(n)
            .map(|(b, a, _)| (b.clone(), a.clone()))
            .unwrap_or_else(|| (n.into(), vec![]))
    }
    fn origin(&self, t: &Type) -> Option<(String, Vec<Type>)> {
        if let Type::Struct(n) = t {
            self.instances.get(n).cloned()
        } else {
            None
        }
    }

    fn resolve(&mut self, t: &Type, env: &Env, span: Span) -> Checked<Type> {
        match t {
            Type::Struct(n) => {
                if let Some(t) = env.get(n) {
                    return Ok(t.clone());
                }
                let (base, args) = self.application(n);
                if crate::desktop::is_desktop_type(&base) {
                    self.note_desktop(&base, span);
                }
                if !matches!(base.as_str(), "chan" | "Sender" | "Map" | "Pool" | "Id")
                    && self.decl(&base).is_none()
                    && args.is_empty()
                {
                    return Ok(t.clone());
                }
                let args = args
                    .iter()
                    .map(|a| self.resolve(a, env, span))
                    .collect::<Checked<_>>()?;
                self.instantiate(&base, args, span)
            }
            Type::Vec(e) => Ok(Type::Vec(Box::new(self.resolve(e, env, span)?))),
            Type::Borrow(m, e) => Ok(Type::Borrow(*m, Box::new(self.resolve(e, env, span)?))),
            _ => Ok(t.clone()),
        }
    }
    fn instantiate(&mut self, base: &str, args: Vec<Type>, span: Span) -> Checked<Type> {
        if matches!(base, "chan" | "Sender") {
            return self.channel(base, args, span);
        }
        if matches!(base, "Map" | "Pool" | "Id") {
            return self.builtin(base, args, span);
        }
        let mut d = self
            .decl(base)
            .cloned()
            .ok_or_else(|| self.err(span, "unknown generic type"))?;
        if args.len() != d.generics.len() {
            return Err(self.err(span, "wrong type argument count"));
        }
        self.check_args(&args, span)?;
        let name = mangle(base, &args);
        if let Some((prev, types)) = self.instances.get(&name) {
            if prev != base || types != &args {
                return Err(self.err(span, "conflicting type specialization"));
            }
            return Ok(named(&name));
        }
        if self.depth >= 48 || name.len() > 2048 || self.instances.len() > 4096 {
            return Err(self.err(span, "type instantiation limit exceeded"));
        }
        if !args.is_empty() && self.decl(&name).is_some() {
            return Err(self.err(span, "reserved specialization name"));
        }
        self.instances
            .insert(name.clone(), (base.into(), args.clone()));
        self.depth += 1;
        let env: Env = d.generics.drain(..).zip(args.clone()).collect();
        d.name = name.clone();
        for f in &mut d.fields {
            f.ty = self.resolve(&f.ty, &env, f.span)?;
            self.value_type(&f.ty, f.span)?;
        }
        if !d.variants.is_empty() {
            d.fields.push(FieldDecl {
                name: "tag".into(),
                ty: Type::Int,
                span,
            });
            for (i, v) in d.variants.iter_mut().enumerate() {
                for (j, t) in v.payload.iter_mut().enumerate() {
                    *t = self.resolve(t, &env, v.span)?;
                    self.value_type(t, v.span)?;
                    d.fields.push(FieldDecl {
                        name: payload(i + 1, j),
                        ty: t.clone(),
                        span: v.span,
                    });
                }
            }
        }
        self.out.structs.push(d);
        let methods: Vec<_> = self
            .src
            .methods
            .iter()
            .filter(|m| self.application(&m.struct_name).0 == base)
            .cloned()
            .collect();
        for m in methods {
            let env = m.func.generics.iter().cloned().zip(args.clone()).collect();
            self.schedule(Some(name.clone()), m.func, env)?;
        }
        self.depth -= 1;
        Ok(named(&name))
    }
    fn value_type(&self, t: &Type, span: Span) -> Checked<()> {
        match t {
            Type::Struct(n) if self.src.interfaces.contains(n) => Err(Diagnostic::new(
                "E0203",
                "interface borrow cannot escape",
                &self.cur_file,
                span,
            )),
            Type::Vec(e) => self.value_type(e, span),
            _ => Ok(()),
        }
    }
    fn check_args(&self, args: &[Type], span: Span) -> Checked<()> {
        for a in args {
            self.value_type(a, span)?;
            match a {
                Type::Vec(t) if !matches!(**t, Type::Vec(_)) => {
                    self.check_args(std::slice::from_ref(t), span)?
                }
                Type::Struct(n) if self.instances.contains_key(n) => {}
                Type::Int
                | Type::Bool
                | Type::String
                | Type::BoxInt
                | Type::Unit
                | Type::F64
                | Type::RawPtr
                | Type::Bytes => {}
                Type::Borrow(..) => {
                    return Err(Diagnostic::new(
                        "E0203",
                        "borrow cannot be a type argument",
                        &self.cur_file,
                        span,
                    ))
                }
                _ => return Err(self.err(span, "type argument must be a concrete value type")),
            }
        }
        Ok(())
    }
    fn schedule(&mut self, owner: Option<String>, mut f: Func, env: Env) -> Checked<Type> {
        let args = f
            .generics
            .iter()
            .map(|n| {
                env.get(n)
                    .cloned()
                    .ok_or_else(|| self.err(f.span, "cannot infer type argument"))
            })
            .collect::<Checked<Vec<_>>>()?;
        self.check_args(&args, f.span)?;
        for (param, bound) in &f.bounds {
            self.out
                .obligations
                .push((env[param].clone(), bound.clone(), f.span, f.module));
        }
        if owner.is_none() {
            f.name = mangle(&f.name, &args)
        }
        let key = (owner.clone(), f.name.clone());
        if let Some(prev) = self.signatures.get(&key) {
            if prev.span != f.span {
                return Err(Diagnostic::new(
                    "E0103",
                    "duplicate specialization or method",
                    &self.cur_file,
                    f.span,
                ));
            }
            return Ok(prev.ret.clone());
        }
        if f.name.len() > 2048 || self.signatures.len() > 4096 {
            return Err(self.err(f.span, "function instantiation limit exceeded"));
        }
        for p in &mut f.params {
            p.ty = if let (Some(o), "self") = (&owner, p.name.as_str()) {
                named(o)
            } else {
                self.resolve(&p.ty, &env, p.span)?
            };
        }
        for p in &f.params {
            if p.mode == ParamMode::Sink || matches!(p.ty, Type::Vec(_)) {
                self.value_type(&p.ty, p.span)?;
            }
        }
        f.ret = self.resolve(&f.ret, &env, f.span)?;
        self.value_type(&f.ret, f.span)?;
        let ret = f.ret.clone();
        self.signatures.insert(key, f.clone());
        self.queue.push_back((owner, f, env));
        Ok(ret)
    }

    // Unify only template parameters. The normal checker diagnoses mismatched
    // concrete arguments and enforces modes after specialization.
    fn infer(&self, pat: &Type, actual: &Type, params: &[String], env: &mut Env) {
        match (pat, actual) {
            (Type::Struct(n), _) if params.contains(n) => {
                env.entry(n.clone()).or_insert_with(|| actual.clone());
            }
            (Type::Vec(a), Type::Vec(b)) => self.infer(a, b, params, env),
            (Type::Struct(n), Type::Struct(_)) => {
                let (base, patterns) = self.application(n);
                if let Some((b, args)) = self.origin(actual) {
                    if b == base {
                        for (p, a) in patterns.iter().zip(args.iter()) {
                            self.infer(p, a, params, env)
                        }
                    }
                }
            }
            _ => {}
        }
    }
    fn hint(
        &mut self,
        t: &Type,
        env: &Env,
        params: &[String],
        span: Span,
    ) -> Checked<Option<Type>> {
        if self.unbound(t, env, params) {
            Ok(None)
        } else {
            self.resolve(t, env, span).map(Some)
        }
    }
    fn unbound(&self, t: &Type, env: &Env, params: &[String]) -> bool {
        match t {
            Type::Struct(n) => {
                (params.contains(n) && !env.contains_key(n))
                    || self
                        .application(n)
                        .1
                        .iter()
                        .any(|a| self.unbound(a, env, params))
            }
            Type::Vec(t) | Type::Borrow(_, t) => self.unbound(t, env, params),
            _ => false,
        }
    }
    fn explicit(
        &mut self,
        cx: &Context,
        params: &[String],
        args: &[Type],
        span: Span,
    ) -> Checked<Env> {
        if !args.is_empty() && args.len() != params.len() {
            return Err(self.err(span, "wrong type argument count"));
        }
        params
            .iter()
            .cloned()
            .zip(args)
            .map(|(n, t)| Ok((n, self.resolve(t, &cx.subst, span)?)))
            .collect()
    }
    fn specialize_type(&mut self, d: &StructDecl, env: &Env, span: Span) -> Checked<Type> {
        let args = d
            .generics
            .iter()
            .map(|n| {
                env.get(n).cloned().ok_or_else(|| {
                    self.err(span, "cannot infer type argument; add a type annotation")
                })
            })
            .collect::<Checked<_>>()?;
        self.instantiate(&d.name, args, span)
    }

    fn channel(&mut self, base: &str, args: Vec<Type>, span: Span) -> Checked<Type> {
        let [elem] = args.as_slice() else {
            return Err(self.err(span, "expected one channel element type"));
        };
        self.check_args(&args, span)?;
        let name = mangle(base, &args);
        if self.decl(&name).is_some() || self.src.interfaces.contains(&name) {
            return Err(self.err(span, "reserved channel specialization"));
        }
        if !self.out.channels.contains_key(&name) {
            self.out.channels.insert(name.clone(), elem.clone());
            self.instances.insert(name.clone(), (base.into(), args));
            self.out.structs.push(StructDecl {
                name: name.clone(),
                fields: vec![],
                variants: vec![],
                generics: vec![],
                span,
                builtin: None,
                is_pub: true,
                module: usize::MAX,
                file: String::new(),
            });
        }
        Ok(named(&name))
    }

    fn builtin_value(&self, t: &Type, span: Span) -> Checked<()> {
        match t {
            Type::Int
            | Type::Bool
            | Type::BoxInt
            | Type::String
            | Type::F64
            | Type::RawPtr
            | Type::Bytes => Ok(()),
            Type::Struct(n) => {
                if let Some((base, _)) = self.instances.get(n) {
                    if !matches!(base.as_str(), "Map" | "Pool" | "Id" | "chan" | "Sender")
                        && self.decl(base).is_some_and(|d| {
                            d.variants.is_empty() && !self.src.interfaces.contains(base)
                        })
                    {
                        return Ok(());
                    }
                }
                Err(self.err(span, "unsupported element type"))
            }
            _ => Err(self.err(span, "unsupported element type")),
        }
    }

    fn cloneable(&self, t: &Type) -> bool {
        self.cloneable_rec(t, &mut Set::new())
    }

    fn cloneable_rec(&self, t: &Type, visiting: &mut Set<String>) -> bool {
        match t {
            Type::Int | Type::Bool | Type::BoxInt | Type::String | Type::F64 | Type::RawPtr | Type::Bytes => true,
            Type::Struct(n) => {
                if n == "JsonValue" || n == "JsonEntry" {
                    return true;
                }
                if let Some((b, _)) = self.instances.get(n) {
                    if b == "Id" {
                        return true;
                    }
                    if matches!(b.as_str(), "Map" | "Pool" | "chan" | "Sender") {
                        return false;
                    }
                }
                if !visiting.insert(n.clone()) {
                    return false;
                }
                let res = self
                    .out
                    .structs
                    .iter()
                    .find(|d| d.name == *n)
                    .is_some_and(|d| {
                        d.builtin.is_none()
                            && !self.out.channels.contains_key(n)
                            && !self.src.interfaces.contains(n)
                            && d.fields.iter().all(|f| self.cloneable_rec(&f.ty, visiting))
                            && d.variants
                                .iter()
                                .all(|v| v.payload.iter().all(|p| self.cloneable_rec(p, visiting)))
                    });
                visiting.remove(n);
                res
            }
            _ => false,
        }
    }

    fn builtin(&mut self, base: &str, args: Vec<Type>, span: Span) -> Checked<Type> {
        let arity = if base == "Map" { 2 } else { 1 };
        if args.len() != arity {
            return Err(self.err(span, "wrong type argument count"));
        }
        self.check_args(&args, span)?;
        match base {
            "Map" => {
                if !matches!(args[0], Type::Int | Type::String) {
                    return Err(self.err(span, "Map key type must be int or String"));
                }
                self.builtin_value(&args[1], span)?;
            }
            _ => self.builtin_value(&args[0], span)?,
        }
        let name = mangle(base, &args);
        if let Some((prev, types)) = self.instances.get(&name) {
            if prev != base || types != &args {
                return Err(self.err(span, "conflicting type specialization"));
            }
            return Ok(named(&name));
        }
        if self.instances.len() > 4096 {
            return Err(self.err(span, "type instantiation limit exceeded"));
        }
        self.instances
            .insert(name.clone(), (base.into(), args.clone()));
        let builtin = match base {
            "Map" => Builtin::Map(args[0].clone(), args[1].clone()),
            "Pool" => Builtin::Pool(args[0].clone()),
            _ => Builtin::Id(args[0].clone()),
        };
        self.out.structs.push(StructDecl {
            name: name.clone(),
            fields: vec![],
            variants: vec![],
            generics: vec![],
            span,
            builtin: Some(builtin),
            is_pub: true,
            module: usize::MAX,
            file: String::new(),
        });
        Ok(named(&name))
    }

    fn native(
        &mut self,
        kind: Native,
        params: Vec<(ParamMode, Type)>,
        ret: Type,
        span: Span,
    ) -> String {
        let name = format!("LoomNative{}", self.out.natives.len());
        let params = params
            .into_iter()
            .enumerate()
            .map(|(i, (mode, ty))| Param {
                name: format!("a{i}"),
                mode,
                ty,
                span,
            })
            .collect();
        let f = Func {
            name: name.clone(),
            params,
            ret,
            span,
            body: vec![],
            bounds: vec![],
            generics: vec![],
            is_pub: true,
            module: usize::MAX,
            file: String::new(),
        };
        self.out.natives.insert(name.clone(), (f, kind));
        name
    }

    // The native operation chooses and removes a message under a single lock.
    // Each arm receives an ordinary Option owner after that lock is released.
    fn select(
        &mut self,
        cx: &mut Context,
        arms: &mut [Receive],
        mut fallback: Option<Vec<Stmt>>,
        span: Span,
    ) -> Checked<Stmt> {
        let mut body = vec![];
        let mut args = vec![];
        let mut params = vec![];
        let index = self.fresh();
        let save = cx.locals.clone();
        let mut branches = vec![];
        for arm in arms {
            let mut expr = Expr::Ident(arm.channel.clone(), span);
            let ty = self.expr(cx, &mut expr, None)?;
            let Some((base, types)) = self.origin(&ty) else {
                return Err(self.err(span, "expected channel"));
            };
            if base != "chan" {
                return Err(self.err(span, "expected channel"));
            }
            let option = self.instantiate("Option", types, span)?;
            let slot = self.fresh();
            let empty = Expr::StructLit {
                name: option.to_string(),
                fields: vec![("tag".into(), Expr::IntLit(2), span)],
                span,
            };
            body.push(Stmt::Let {
                name: slot.clone(),
                ty: Some(option.clone()),
                mutable: true,
                init: Some(empty),
                span,
            });
            params.extend([(ParamMode::In, ty), (ParamMode::InOut, option.clone())]);
            args.push(CallArg {
                mode: ArgMode::In,
                expr,
                span,
            });
            args.push(CallArg {
                mode: ArgMode::InOut,
                expr: Expr::Ident(slot.clone(), span),
                span,
            });
            let mut block = vec![];
            if let Some(n) = &arm.binding {
                cx.locals.insert(n.clone(), option.clone());
                block.push(local(
                    n.clone(),
                    option,
                    Some(Expr::Ident(slot, span)),
                    span,
                ));
            }
            self.stmts(cx, &mut arm.body)?;
            block.append(&mut arm.body);
            branches.push(block);
            cx.locals = save.clone();
        }
        let callee = self.native(Native::Select(fallback.is_some()), params, Type::Int, span);
        body.push(local(
            index.clone(),
            Type::Int,
            Some(Expr::Call { callee, args, span }),
            span,
        ));
        if let Some(block) = &mut fallback {
            self.stmts(cx, block)?;
            cx.locals = save;
        }
        let mut tail = fallback.unwrap_or_default();
        for (i, then_body) in branches.into_iter().enumerate().rev() {
            let cond = Expr::Binary {
                op: BinOp::Eq,
                left: Box::new(Expr::Ident(index.clone(), span)),
                right: Box::new(Expr::IntLit(i as i64)),
                span,
            };
            tail = vec![Stmt::If {
                cond,
                then_body,
                else_body: tail,
                span,
            }];
        }
        body.extend(tail);
        Ok(Stmt::ExprStmt {
            expr: Expr::Block {
                body,
                result: String::new(),
                ty: Type::Unit,
                span,
            },
            _span: span,
        })
    }

    fn stmts(&mut self, cx: &mut Context, body: &mut [Stmt]) -> Checked<()> {
        for stmt in body {
            match stmt {
                Stmt::Select {
                    arms,
                    fallback,
                    span,
                } => {
                    *stmt = self.select(cx, arms, fallback.take(), *span)?;
                }
                Stmt::Spawn {
                    task,
                    body,
                    captures,
                    span,
                } => {
                    let mut outer = cx.outer.clone();
                    outer.extend(cx.locals.clone());
                    let mut child = Context {
                        outer,
                        locals: Env::new(),
                        subst: cx.subst.clone(),
                        captures: Set::new(),
                        ret: Type::Unit,
                    };
                    self.stmts(&mut child, body)?;
                    for name in child.captures {
                        if !cx.locals.contains_key(&name) {
                            cx.captures.insert(name.clone());
                        }
                        let ty = child.outer[&name].clone();
                        captures.push(Param {
                            name,
                            ty,
                            span: *span,
                            mode: ParamMode::In,
                        });
                    }
                    *task = format!("LoomTask{}", self.out.functions.len());
                    self.out.functions.push(Func {
                        name: task.clone(),
                        params: captures.clone(),
                        body: std::mem::take(body),
                        ret: Type::Unit,
                        span: *span,
                        bounds: vec![],
                        generics: vec![],
                        is_pub: false,
                        module: self.cur_module,
                        file: self.cur_file.clone(),
                    });
                }
                Stmt::Let {
                    name,
                    ty,
                    init,
                    span,
                    ..
                } => {
                    if let Some(t) = ty {
                        *t = self.resolve(t, &cx.subst, *span)?;
                    }
                    let actual = if let Some(e) = init {
                        self.expr(cx, e, ty.as_ref())?
                    } else {
                        Type::Unit
                    };
                    self.value_type(&actual, *span)?;
                    if let Some(t) = ty {
                        self.value_type(t, *span)?;
                    }
                    cx.locals.insert(name.clone(), ty.clone().unwrap_or(actual));
                }
                Stmt::Assign {
                    target,
                    value,
                    span,
                } => {
                    let ty = self.expr(cx, target, None)?;
                    self.value_type(&ty, *span)?;
                    self.expr(cx, value, Some(&ty))?;
                }
                Stmt::Return { value: Some(e), .. } => {
                    self.expr(cx, e, Some(&cx.ret.clone()))?;
                }
                Stmt::If {
                    cond,
                    then_body,
                    else_body,
                    ..
                } => {
                    self.expr(cx, cond, None)?;
                    let save = cx.locals.clone();
                    self.stmts(cx, then_body)?;
                    cx.locals = save.clone();
                    self.stmts(cx, else_body)?;
                    cx.locals = save;
                }
                Stmt::While { cond, body, .. } => {
                    self.expr(cx, cond, None)?;
                    let save = cx.locals.clone();
                    self.stmts(cx, body)?;
                    cx.locals = save;
                }
                Stmt::For {
                    var, iter, body, ..
                } => {
                    let ty = self.expr(cx, iter, None)?;
                    let save = cx.locals.clone();
                    match ty {
                        Type::Vec(t) => {
                            cx.locals.insert(var.clone(), *t);
                        }
                        Type::Bytes => {
                            cx.locals.insert(var.clone(), Type::Int);
                        }
                        _ => {}
                    }
                    self.stmts(cx, body)?;
                    cx.locals = save;
                }
                Stmt::Defer { body, .. } => {
                    let save = cx.locals.clone();
                    self.stmts(cx, body)?;
                    cx.locals = save;
                }
                Stmt::ExprStmt { expr, .. } => {
                    self.expr(cx, expr, Some(&Type::Unit))?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn constructor(&self, cx: &Context, e: &Expr) -> Option<(String, String, Vec<CallArg>, Span)> {
        let (owner, v, args, span) = match e {
            Expr::Field { base, field, span } => (base.as_ref(), field, vec![], *span),
            Expr::MethodCall {
                receiver,
                method,
                args,
                span,
            } => (receiver.as_ref(), method, args.clone(), *span),
            Expr::Ident(n, s) if n == "None" && !cx.locals.contains_key(n) => {
                return Some(("Option".into(), n.clone(), vec![], *s))
            }
            Expr::Call { callee, args, span } => {
                let (n, _) = self.application(callee);
                let base = match n.as_str() {
                    "Some" | "None" => "Option",
                    "Ok" | "Err" => "Result",
                    _ => return None,
                };
                return Some((base.into(), n, args.clone(), *span));
            }
            _ => return None,
        };
        if let Expr::Ident(n, _) = owner {
            if !cx.locals.contains_key(n) && !self.decl(&self.application(n).0)?.variants.is_empty()
            {
                return Some((n.clone(), v.clone(), args, span));
            }
        }
        None
    }

    fn expr(&mut self, cx: &mut Context, e: &mut Expr, expected: Option<&Type>) -> Checked<Type> {
        if let Some((owner, v, mut args, span)) = self.constructor(cx, e) {
            let (base, mut explicit) = self.application(&owner);
            if let Expr::Call { callee, .. } = e {
                explicit = self.application(callee).1
            }
            let d = self.decl(&base).unwrap().clone();
            let mut env = self.explicit(cx, &d.generics, &explicit, span)?;
            if base == "Result" && v == "Ok" && explicit.is_empty() && expected.is_none() {
                if let Some((b, a)) = self.origin(&cx.ret) {
                    if b == "Result" {
                        env.insert("E".into(), a[1].clone());
                    }
                }
            }
            if let Some((b, a)) = expected.and_then(|t| self.origin(t)) {
                if b == base && explicit.is_empty() {
                    env.extend(d.generics.iter().cloned().zip(a));
                }
            }
            let (i, variant) = d
                .variants
                .iter()
                .enumerate()
                .find(|(_, p)| p.name == v)
                .ok_or_else(|| Diagnostic::new("E0102", "unknown variant", &self.cur_file, span))?;
            if args.len() != variant.payload.len() {
                return Err(self.err(span, "wrong variant payload arity"));
            }
            let mut fields = vec![("tag".into(), Expr::IntLit((i + 1) as i64), span)];
            for (j, (arg, t)) in args.iter_mut().zip(&variant.payload).enumerate() {
                if arg.mode == ArgMode::InOut {
                    return Err(Diagnostic::new(
                        "E0203",
                        "borrow cannot escape into enum",
                        &self.cur_file,
                        arg.span,
                    ));
                }
                let hint = self.hint(t, &env, &d.generics, span)?;
                let actual = self.expr(cx, &mut arg.expr, hint.as_ref())?;
                self.infer(t, &actual, &d.generics, &mut env);
                fields.push((payload(i + 1, j), arg.expr.clone(), arg.span));
            }
            let ty = self.specialize_type(&d, &env, span)?;
            *e = Expr::StructLit {
                name: ty.to_string(),
                fields,
                span,
            };
            return Ok(ty);
        }
        Ok(match e {
            Expr::IntLit(_) => Type::Int,
            Expr::FloatLit(_) => Type::F64,
            Expr::BoolLit(_) => Type::Bool,
            Expr::StringLit(_) => Type::String,
            Expr::UnitLit => Type::Unit,
            Expr::Ident(n, _) => {
                if let Some(t) = cx.locals.get(n) {
                    t.clone()
                } else if let Some(t) = cx.outer.get(n) {
                    cx.captures.insert(n.clone());
                    t.clone()
                } else {
                    Type::Unit
                }
            }
            Expr::VecNew { elem, span } => {
                *elem = self.resolve(elem, &cx.subst, *span)?;
                self.value_type(elem, *span)?;
                Type::Vec(Box::new(elem.clone()))
            }
            Expr::Unary { expr, .. } => self.expr(cx, expr, None)?,
            Expr::Binary {
                left, right, op, ..
            } => {
                let t = self.expr(cx, left, None)?;
                self.expr(cx, right, None)?;
                match op {
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => t,
                    _ => Type::Bool,
                }
            }
            Expr::Index { base, index, .. } => {
                let b = self.expr(cx, base, None)?;
                self.expr(cx, index, None)?;
                match b {
                    Type::Vec(t) => *t,
                    Type::Bytes => Type::Int,
                    _ => Type::Unit,
                }
            }
            Expr::Field { base, field, span } => {
                let b = self.expr(cx, base, None)?;
                if let Some(d) = self.concrete(&b.to_string()) {
                    if !d.variants.is_empty() {
                        return Err(self.err(*span, "enum fields require match"));
                    }
                    d.fields
                        .iter()
                        .find(|f| f.name == *field)
                        .map(|f| f.ty.clone())
                        .unwrap_or(Type::Unit)
                } else {
                    Type::Unit
                }
            }
            Expr::MethodCall {
                receiver,
                method,
                args,
                span,
            } => {
                if let Expr::Ident(app, _) = receiver.as_ref() {
                    let (base, types) = self.application(app);
                    if matches!(base.as_str(), "Map" | "Pool") {
                        if method != "new" {
                            return Err(Diagnostic::new(
                                "E0102",
                                "unknown container method",
                                &self.cur_file,
                                *span,
                            ));
                        }
                        if !args.is_empty() {
                            return Err(self.err(*span, "new expects no arguments"));
                        }
                        let types = types
                            .iter()
                            .map(|t| self.resolve(t, &cx.subst, *span))
                            .collect::<Checked<Vec<_>>>()?;
                        let ty = self.instantiate(&base, types.clone(), *span)?;
                        let kind = if base == "Map" {
                            Native::MapNew(types[0].clone(), types[1].clone())
                        } else {
                            Native::PoolNew(types[0].clone())
                        };
                        let callee = self.native(kind, vec![], ty.clone(), *span);
                        *e = Expr::Call {
                            callee,
                            args: vec![],
                            span: *span,
                        };
                        return Ok(ty);
                    }
                }
                let b = self.expr(cx, receiver, None)?;
                let method_table = match &b {
                    Type::String => Some(M5_STRING_METHODS),
                    Type::Bytes => Some(M5_BYTES_METHODS),
                    _ => None,
                };
                if let Some(table) = method_table {
                    if let Some(m) = table.iter().find(|m| m.name == *method) {
                        let (recv_mode, recv_ty) = if m.name == "push" && m.receiver == "Bytes" {
                            (ParamMode::InOut, Type::Bytes)
                        } else {
                            (ParamMode::In, m5_ty(m.recv_ty))
                        };
                        let mut params: Vec<(ParamMode, Type)> = vec![(recv_mode, recv_ty.clone())];
                        for p in m.params {
                            params.push((ParamMode::In, m5_ty(p.ty)));
                        }
                        if args.len() != m.params.len() {
                            return Err(self.err(*span, "wrong argument count for method"));
                        }
                        for (arg, p) in args.iter_mut().zip(m.params.iter()) {
                            if arg.mode != ArgMode::In {
                                return Err(self.err(arg.span, "method arguments are passed by value"));
                            }
                            let pty = m5_ty(p.ty);
                            self.expr(cx, &mut arg.expr, Some(&pty))?;
                        }
                        let ret = match m.ret {
                            M5Ret::Plain(t) => m5_ty(t),
                            M5Ret::Result(t) => {
                                self.instantiate("Result", vec![m5_ty(t), Type::String], *span)?
                            }
                        };
                        let recv_arg_mode = if recv_mode == ParamMode::In {
                            ArgMode::In
                        } else {
                            ArgMode::InOut
                        };
                        args.insert(
                            0,
                            CallArg {
                                mode: recv_arg_mode,
                                expr: (**receiver).clone(),
                                span: *span,
                            },
                        );
                        let key = format!("{}.{}", m.receiver, m.name);
                        let callee = self.native(Native::M5(key), params, ret.clone(), *span);
                        *e = Expr::Call {
                            callee,
                            args: std::mem::take(args),
                            span: *span,
                        };
                        return Ok(ret);
                    }
                }
                if let Some((base, types)) = self.origin(&b) {
                    if matches!(base.as_str(), "Map" | "Pool") {
                        let recv = (**receiver).clone();
                        let owned = std::mem::take(args);
                        let (callee, call_args, ret) = self.container_method(
                            cx, recv, &base, &types, method, owned, *span,
                        )?;
                        *e = Expr::Call {
                            callee,
                            args: call_args,
                            span: *span,
                        };
                        return Ok(ret);
                    }
                    if base == "DesktopApp" {
                        let mut params = vec![(ParamMode::InOut, named("DesktopApp"))];
                        let ret = match method.as_str() {
                            "next_request" => {
                                if !args.is_empty() {
                                    return Err(Diagnostic::new(
                                        "E0101",
                                        "'next_request' expects 0 argument(s)",
                                        &self.cur_file,
                                        *span,
                                    ));
                                }
                                self.instantiate("Option", vec![named("RpcRequest")], *span)?
                            }
                            "reply" => {
                                if args.len() != 1 {
                                    return Err(Diagnostic::new(
                                        "E0101",
                                        "'reply' expects 1 argument(s)",
                                        &self.cur_file,
                                        *span,
                                    ));
                                }
                                self.expr(cx, &mut args[0].expr, Some(&named("RpcResponse")))?;
                                params.push((ParamMode::Sink, named("RpcResponse")));
                                Type::Unit
                            }
                            "close" => {
                                if !args.is_empty() {
                                    return Err(Diagnostic::new(
                                        "E0101",
                                        "'close' expects 0 argument(s)",
                                        &self.cur_file,
                                        *span,
                                    ));
                                }
                                Type::Unit
                            }
                            _ => {
                                return Err(Diagnostic::new(
                                    "E0102",
                                    format!("unknown DesktopApp method '{}'", method),
                                    &self.cur_file,
                                    *span,
                                ))
                            }
                        };
                        self.note_desktop(&format!("DesktopApp.{}", method), *span);
                        args.insert(
                            0,
                            CallArg {
                                mode: ArgMode::InOut,
                                expr: (**receiver).clone(),
                                span: *span,
                            },
                        );
                        let key = format!("DesktopApp.{}", method);
                        let callee = self.native(Native::M5(key), params, ret.clone(), *span);
                        *e = Expr::Call {
                            callee,
                            args: std::mem::take(args),
                            span: *span,
                        };
                        return Ok(ret);
                    }
                }
                if let Some(elem) = self.out.channels.get(&b.to_string()).cloned() {
                    let sender = self.origin(&b).unwrap().0 == "Sender";
                    let mut params = vec![(ParamMode::In, b)];
                    let (kind, ret) = match method.as_str() {
                        "send" => {
                            params.push((ParamMode::Sink, elem.clone()));
                            (Native::Send, Type::Bool)
                        }
                        "recv" if !sender => (
                            Native::Recv,
                            self.instantiate("Option", vec![elem.clone()], *span)?,
                        ),
                        "close" => (Native::Close, Type::Unit),
                        "sender" => (
                            Native::Sender,
                            self.channel("Sender", vec![elem.clone()], *span)?,
                        ),
                        _ => {
                            return Err(Diagnostic::new(
                                "E0102",
                                "unknown channel method",
                                &self.cur_file,
                                *span,
                            ))
                        }
                    };
                    for a in args.iter_mut() {
                        self.expr(cx, &mut a.expr, Some(&elem))?;
                    }
                    args.insert(
                        0,
                        CallArg {
                            mode: ArgMode::In,
                            expr: *receiver.clone(),
                            span: *span,
                        },
                    );
                    let callee = self.native(kind, params, ret.clone(), *span);
                    *e = Expr::Call {
                        callee,
                        args: std::mem::take(args),
                        span: *span,
                    };
                    return Ok(ret);
                }
                let sig = self
                    .signatures
                    .get(&(Some(b.to_string()), method.clone()))
                    .cloned();
                for (i, a) in args.iter_mut().enumerate() {
                    let hint = match &b {
                        Type::Vec(t) if method == "push" => Some(t.as_ref()),
                        _ => sig
                            .as_ref()
                            .and_then(|f| f.params.get(i + 1))
                            .map(|p| &p.ty),
                    };
                    self.expr(cx, &mut a.expr, hint)?;
                }
                if let Some(f) = sig {
                    f.ret
                } else {
                    match method.as_str() {
                        "len" => Type::Int,
                        "is_empty" => Type::Bool,
                        "clone" | "concat" => Type::String,
                        _ => Type::Unit,
                    }
                }
            }
            Expr::Call { callee, args, span } => {
                let (n, types) = self.application(callee);
                if n.starts_with("LoomNative") || n.starts_with("LoomTask") {
                    return Err(self.err(*span, "reserved runtime function"));
                }
                if let Some(ext) = self.src.externs.iter().find(|e| e.name == n).cloned() {
                    if !types.is_empty() {
                        return Err(self.err(*span, "extern functions take no type arguments"));
                    }
                    if args.len() != ext.params.len() {
                        return Err(self.err(*span, "wrong argument count for extern function"));
                    }
                    for (arg, p) in args.iter_mut().zip(ext.params.iter()) {
                        if arg.mode != ArgMode::In {
                            return Err(self.err(arg.span, "extern arguments are passed by value"));
                        }
                        self.expr(cx, &mut arg.expr, Some(&p.ty))?;
                    }
                    return Ok(ext.ret);
                }
                if let Some((params, ret, kind)) = self.builtin_call(&n, &cx.subst, *span)? {
                    if !types.is_empty() {
                        return Err(self.err(*span, "builtin functions take no type arguments"));
                    }
                    if args.len() != params.len() {
                        return Err(Diagnostic::new(
                            "E0101",
                            format!(
                                "'{}' expects {} argument(s), got {}",
                                n,
                                params.len(),
                                args.len()
                            ),
                            &self.cur_file,
                            *span,
                        ));
                    }
                    for (arg, (pm, pty)) in args.iter_mut().zip(params.iter()) {
                        if *pm == ParamMode::In && arg.mode != ArgMode::In {
                            return Err(self.err(arg.span, "builtin arguments are passed by value"));
                        }
                        self.expr(cx, &mut arg.expr, Some(pty))?;
                    }
                    *callee = self.native(kind, params, ret.clone(), *span);
                    return Ok(ret);
                }
                if n == "chan" {
                    let args_ty = types
                        .iter()
                        .map(|t| self.resolve(t, &cx.subst, *span))
                        .collect::<Checked<Vec<_>>>()?;
                    let ty = self.channel("chan", args_ty, *span)?;
                    *callee = self.native(
                        Native::New,
                        vec![(ParamMode::In, Type::Int)],
                        ty.clone(),
                        *span,
                    );
                    for a in args {
                        self.expr(cx, &mut a.expr, Some(&Type::Int))?;
                    }
                    return Ok(ty);
                }
                if let Some(f) = self.src.functions.iter().find(|f| f.name == n).cloned() {
                    let mut env = self.explicit(cx, &f.generics, &types, *span)?;
                    if let Some(t) = expected.filter(|t| **t != Type::Unit) {
                        self.infer(&f.ret, t, &f.generics, &mut env);
                    }
                    for (i, arg) in args.iter_mut().enumerate() {
                        let pat = f.params.get(i).map(|p| &p.ty);
                        let hint = if let Some(t) = pat {
                            self.hint(t, &env, &f.generics, *span)?
                        } else {
                            None
                        };
                        let actual = self.expr(cx, &mut arg.expr, hint.as_ref())?;
                        if let Some(t) = pat {
                            self.infer(t, &actual, &f.generics, &mut env)
                        }
                    }
                    let ret = self.schedule(None, f.clone(), env.clone())?;
                    *callee = mangle(
                        &n,
                        &f.generics
                            .iter()
                            .map(|n| env[n].clone())
                            .collect::<Vec<_>>(),
                    );
                    ret
                } else {
                    for a in args {
                        self.expr(cx, &mut a.expr, None)?;
                    }
                    match n.as_str() {
                        "box_new" => Type::BoxInt,
                        "box_get" => Type::Int,
                        _ => Type::Unit,
                    }
                }
            }
            Expr::StructLit { name, fields, span } => {
                let (n, types) = self.application(name);
                if crate::desktop::is_desktop_type(&n) {
                    self.note_desktop(&n, *span);
                }
                let Some(d) = self.decl(&n).cloned() else {
                    return Err(Diagnostic::new("E0102", "unknown struct", &self.cur_file, *span));
                };
                if matches!(d.builtin, Some(Builtin::DesktopApp)) {
                    return Err(Diagnostic::new(
                        "E0102",
                        "DesktopApp is opaque and cannot be constructed directly",
                        &self.cur_file,
                        *span,
                    ));
                }
                self.value_type(&named(&n), *span)?;
                if !d.variants.is_empty() {
                    return Err(self.err(*span, "construct enum with a variant"));
                }
                let mut env = self.explicit(cx, &d.generics, &types, *span)?;
                if let Some((b, a)) = expected.and_then(|t| self.origin(t)) {
                    if b == n && types.is_empty() {
                        env.extend(d.generics.iter().cloned().zip(a));
                    }
                }
                for (k, v, s) in fields {
                    let Some(f) = d.fields.iter().find(|f| f.name == *k) else {
                        return Err(Diagnostic::new("E0102", "unknown field", &self.cur_file, *s));
                    };
                    let hint = self.hint(&f.ty, &env, &d.generics, *s)?;
                    let actual = self.expr(cx, v, hint.as_ref())?;
                    self.infer(&f.ty, &actual, &d.generics, &mut env);
                }
                let t = self.specialize_type(&d, &env, *span)?;
                *name = t.to_string();
                t
            }
            Expr::Try { value, span } => {
                let span = *span;
                let mut hint = None;
                if let Some((base, ret)) = self.origin(&cx.ret) {
                    if let Some((owner, _, _, _)) = self.constructor(cx, value) {
                        if matches!(base.as_str(), "Option" | "Result")
                            && self.application(&owner).0 == base
                        {
                            if let Some(success) = expected.filter(|t| **t != Type::Unit) {
                                let mut args = ret;
                                args[0] = success.clone();
                                hint = Some(self.instantiate(&base, args, span)?);
                            }
                        }
                    }
                }
                let t = self.expr(cx, value, hint.as_ref())?;
                let (base, args) = self
                    .origin(&t)
                    .ok_or_else(|| self.err(span, "? requires Option or Result"))?;
                let (dest, ret) = self
                    .origin(&cx.ret)
                    .ok_or_else(|| self.err(span, "? requires compatible return type"))?;
                if base != dest
                    || !matches!(base.as_str(), "Option" | "Result")
                    || args.get(1) != ret.get(1)
                {
                    return Err(self.err(span, "incompatible ? propagation"));
                }
                let tmp = self.fresh();
                let result = self.fresh();
                let mut fields = vec![("tag".into(), Expr::IntLit(2), span)];
                if base == "Result" {
                    fields.push((payload(2, 0), field(&tmp, payload(2, 0), span), span));
                }
                let fail = Expr::StructLit {
                    name: cx.ret.to_string(),
                    fields,
                    span,
                };
                let ty = args[0].clone();
                let body = vec![
                    local(tmp.clone(), t, Some(*value.clone()), span),
                    Stmt::If {
                        cond: test(&tmp, 2, span),
                        then_body: vec![Stmt::Return {
                            value: Some(fail),
                            span,
                        }],
                        else_body: vec![],
                        span,
                    },
                    local(
                        result.clone(),
                        ty.clone(),
                        Some(field(&tmp, payload(1, 0), span)),
                        span,
                    ),
                ];
                *e = Expr::Block {
                    body,
                    result,
                    ty: ty.clone(),
                    span,
                };
                ty
            }
            Expr::Match { value, arms, span } => {
                let (block, ty) = self.lower_match(cx, value, arms, *span, expected)?;
                *e = block;
                ty
            }
            Expr::Block { body, ty, .. } => {
                let save = cx.locals.clone();
                self.stmts(cx, body)?;
                cx.locals = save;
                ty.clone()
            }
        })
    }

    fn builtin_call(
        &mut self,
        name: &str,
        subst: &Env,
        span: Span,
    ) -> Checked<Option<(Vec<(ParamMode, Type)>, Type, Native)>> {
        if name == "raw_is_null" {
            return Ok(Some((
                vec![(ParamMode::In, Type::RawPtr)],
                Type::Bool,
                Native::M5("raw_is_null".into()),
            )));
        }
        if name == "desktop_start" {
            self.note_desktop("desktop_start", span);
            let ret = self.instantiate("Result", vec![named("DesktopApp"), Type::String], span)?;
            return Ok(Some((
                vec![(ParamMode::Sink, named("DesktopConfig"))],
                ret,
                Native::M5("desktop_start".into()),
            )));
        }
        if let Some(spec) = M5_SCALAR_FNS.iter().find(|f| f.loom_name == name).copied() {
            let params = spec
                .params
                .iter()
                .map(|p| (ParamMode::In, m5_ty(p.ty)))
                .collect();
            let ret = match spec.ret {
                M5Ret::Plain(t) => m5_ty(t),
                M5Ret::Result(t) => {
                    self.instantiate("Result", vec![m5_ty(t), Type::String], span)?
                }
            };
            return Ok(Some((params, ret, Native::M5(name.to_string()))));
        }
        if let Some(spec) = M5_JSON_FNS
            .iter()
            .chain(M5_FS_FNS.iter())
            .chain(M5_TIME_FNS.iter())
            .find(|f| f.loom_name == name)
            .copied()
        {
            let params = spec
                .params
                .iter()
                .map(|p| (ParamMode::In, data_ty(p.ty)))
                .collect();
            let ret = match spec.ret {
                DataRet::Plain(t) => data_ty(t),
                DataRet::Result(t) => {
                    self.instantiate("Result", vec![data_ty(t), Type::String], span)?
                }
                DataRet::Option(t) => self.instantiate("Option", vec![data_ty(t)], span)?,
            };
            return Ok(Some((params, ret, Native::M5(name.to_string()))));
        }
        let r = match name {
            "args_len" => (
                vec![],
                Type::Int,
                Native::ArgsLen,
            ),
            "args_get" => (
                vec![(ParamMode::In, Type::Int)],
                Type::String,
                Native::ArgsGet,
            ),
            "assert" => (
                vec![(ParamMode::In, Type::Bool)],
                Type::Unit,
                Native::Assert,
            ),
            "int_to_string" => (
                vec![(ParamMode::In, Type::Int)],
                Type::String,
                Native::IntToString,
            ),
            "file_read" => {
                let _ = subst;
                let ret = self.instantiate("Result", vec![Type::String, Type::String], span)?;
                (
                    vec![(ParamMode::In, Type::String)],
                    ret,
                    Native::FileRead,
                )
            }
            "file_write" => {
                let _ = subst;
                let ret = self.instantiate("Result", vec![Type::Unit, Type::String], span)?;
                (
                    vec![(ParamMode::In, Type::String), (ParamMode::In, Type::String)],
                    ret,
                    Native::FileWrite,
                )
            }
            _ => return Ok(None),
        };
        Ok(Some(r))
    }

    #[allow(clippy::too_many_arguments)]
    fn container_method(
        &mut self,
        cx: &mut Context,
        receiver: Expr,
        base: &str,
        types: &[Type],
        method: &str,
        mut args: Vec<CallArg>,
        span: Span,
    ) -> Checked<(String, Vec<CallArg>, Type)> {
        let recv_ty = named(&mangle(base, types));
        let opt = |this: &mut Self, ty: &Type| -> Checked<Type> {
            this.instantiate("Option", vec![ty.clone()], span)
        };
        let mut recv_mode = ParamMode::In;
        let mut params: Vec<(ParamMode, Type)> = vec![(ParamMode::In, recv_ty.clone())];
        let mut explicit: Vec<Type> = Vec::new();
        let (ret, kind) = if base == "Map" {
            let (k, v) = (types[0].clone(), types[1].clone());
            match method {
                "set" => {
                    recv_mode = ParamMode::InOut;
                    explicit = vec![k.clone(), v.clone()];
                    params.push((ParamMode::Sink, k.clone()));
                    params.push((ParamMode::Sink, v.clone()));
                    (Type::Unit, Native::MapSet(k, v))
                }
                "get" => {
                    if !self.cloneable(&v) {
                        return Err(Diagnostic::new(
                            "E0101",
                            "Map.get requires a copy or cloneable value type",
                            &self.cur_file,
                            span,
                        ));
                    }
                    explicit = vec![k.clone()];
                    params.push((ParamMode::In, k.clone()));
                    (opt(self, &v)?, Native::MapGet(k, v))
                }
                "contains" => {
                    explicit = vec![k.clone()];
                    params.push((ParamMode::In, k.clone()));
                    (Type::Bool, Native::MapContains(k, v))
                }
                "remove" => {
                    recv_mode = ParamMode::InOut;
                    explicit = vec![k.clone()];
                    params.push((ParamMode::In, k.clone()));
                    (opt(self, &v)?, Native::MapRemove(k, v))
                }
                "len" => (Type::Int, Native::MapLen(k, v)),
                "is_empty" => (Type::Bool, Native::MapIsEmpty(k, v)),
                _ => {
                    return Err(Diagnostic::new(
                        "E0102",
                        format!("unknown Map method '{}'", method),
                        &self.cur_file,
                        span,
                    ))
                }
            }
        } else {
            let t = types[0].clone();
            let idt = self.instantiate("Id", vec![t.clone()], span)?;
            match method {
                "insert" => {
                    recv_mode = ParamMode::InOut;
                    explicit = vec![t.clone()];
                    params.push((ParamMode::Sink, t.clone()));
                    (idt, Native::PoolInsert(t))
                }
                "get" => {
                    if !self.cloneable(&t) {
                        return Err(Diagnostic::new(
                            "E0101",
                            "Pool.get requires a copy or cloneable element type",
                            &self.cur_file,
                            span,
                        ));
                    }
                    explicit = vec![idt.clone()];
                    params.push((ParamMode::In, idt));
                    (opt(self, &t)?, Native::PoolGet(t))
                }
                "set" => {
                    recv_mode = ParamMode::InOut;
                    explicit = vec![idt.clone(), t.clone()];
                    params.push((ParamMode::In, idt));
                    params.push((ParamMode::Sink, t.clone()));
                    (Type::Bool, Native::PoolSet(t))
                }
                "remove" => {
                    recv_mode = ParamMode::InOut;
                    explicit = vec![idt.clone()];
                    params.push((ParamMode::In, idt));
                    (opt(self, &t)?, Native::PoolRemove(t))
                }
                "contains" => {
                    explicit = vec![idt.clone()];
                    params.push((ParamMode::In, idt));
                    (Type::Bool, Native::PoolContains(t))
                }
                "len" => (Type::Int, Native::PoolLen(t)),
                "is_empty" => (Type::Bool, Native::PoolIsEmpty(t)),
                _ => {
                    return Err(Diagnostic::new(
                        "E0102",
                        format!("unknown Pool method '{}'", method),
                        &self.cur_file,
                        span,
                    ))
                }
            }
        };
        params[0].0 = recv_mode;
        if args.len() != explicit.len() {
            return Err(Diagnostic::new(
                "E0101",
                format!(
                    "'{}' expects {} argument(s), got {}",
                    method,
                    explicit.len(),
                    args.len()
                ),
                &self.cur_file,
                span,
            ));
        }
        for (i, a) in args.iter_mut().enumerate() {
            self.expr(cx, &mut a.expr, Some(&explicit[i]))?;
        }
        let callee = self.native(kind, params, ret.clone(), span);
        let mut call_args = vec![CallArg {
            mode: if recv_mode == ParamMode::InOut {
                ArgMode::InOut
            } else {
                ArgMode::In
            },
            expr: receiver,
            span,
        }];
        call_args.append(&mut args);
        Ok((callee, call_args, ret))
    }

    fn lower_match(
        &mut self,
        cx: &mut Context,
        value: &mut Expr,
        arms: &mut [Arm],
        span: Span,
        expected: Option<&Type>,
    ) -> Checked<(Expr, Type)> {
        let t = self.expr(cx, value, None)?;
        let (base, _) = self
            .origin(&t)
            .ok_or_else(|| self.err(span, "match requires an enum"))?;
        let variants = self.concrete(&t.to_string()).unwrap().variants.clone();
        if variants.is_empty() {
            return Err(self.err(span, "match requires an enum"));
        }
        let mut seen = Set::new();
        let mut wild = false;
        let tmp = self.fresh();
        let result = self.fresh();
        let mut branches = vec![];
        let mut ty = expected.cloned();
        let statement = expected == Some(&Type::Unit);
        for arm in arms {
            let s = arm.span;
            if wild || seen.len() == variants.len() || !seen.insert(arm.name.clone()) {
                return Err(Diagnostic::new(
                    "E0302",
                    "unreachable match arm",
                    &self.cur_file,
                    s,
                ));
            }
            let save = cx.locals.clone();
            let mut body = vec![];
            let mut tag = 0;
            if arm.name == "_" {
                if !arm.bindings.is_empty() || arm.owner.is_some() {
                    return Err(self.err(s, "invalid wildcard"));
                }
                wild = true;
            } else {
                if arm.owner.as_ref().is_some_and(|n| *n != base) {
                    return Err(self.err(s, "pattern belongs to another enum"));
                }
                let (i, v) = variants
                    .iter()
                    .enumerate()
                    .find(|(_, v)| v.name == arm.name)
                    .ok_or_else(|| self.err(s, "unknown variant in match"))?;
                tag = i + 1;
                if v.payload.len() != arm.bindings.len() {
                    return Err(self.err(s, "wrong pattern arity"));
                }
                for (j, (n, p)) in arm.bindings.iter().zip(&v.payload).enumerate() {
                    if n == "_" {
                        continue;
                    }
                    cx.locals.insert(n.clone(), p.clone());
                    body.push(local(
                        n.clone(),
                        p.clone(),
                        Some(field(&tmp, payload(tag, j), s)),
                        s,
                    ));
                }
            }
            let mut stmts = std::mem::take(&mut arm.body);
            let tail = if !statement && matches!(stmts.last(), Some(Stmt::ExprStmt { .. })) {
                stmts.pop()
            } else {
                None
            };
            self.stmts(cx, &mut stmts)?;
            body.extend(stmts);
            if let Some(Stmt::ExprStmt { mut expr, .. }) = tail {
                let actual = self.expr(cx, &mut expr, ty.as_ref())?;
                if actual == Type::Unit {
                    return Err(self.err(s, "expected a match arm value"));
                }
                ty.get_or_insert(actual);
                body.push(Stmt::Assign {
                    target: Expr::Ident(result.clone(), s),
                    value: expr,
                    span: s,
                });
            }
            branches.push((tag, body));
            cx.locals = save;
        }
        if !wild && seen.len() != variants.len() {
            return Err(Diagnostic::new(
                "E0301",
                "non-exhaustive match",
                &self.cur_file,
                span,
            ));
        }
        let ty = ty.unwrap_or(Type::Unit);
        let mut body = vec![local(tmp.clone(), t, Some(value.clone()), span)];
        if ty != Type::Unit {
            body.push(local(result.clone(), ty.clone(), None, span));
        }
        // Exhaustiveness makes the last arm unconditional.
        let (_, mut rest) = branches.pop().unwrap();
        for (tag, then_body) in branches.into_iter().rev() {
            rest = vec![Stmt::If {
                cond: test(&tmp, tag, span),
                then_body,
                else_body: rest,
                span,
            }];
        }
        body.extend(rest);
        Ok((
            Expr::Block {
                body,
                result,
                ty: ty.clone(),
                span,
            },
            ty,
        ))
    }
}

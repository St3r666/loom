use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::ast::{
    expr_path, BinOp, Builtin, CallArg, Expr, Func, Native, ParamMode, PathExpr, Program, Stmt,
    Type, UnaryOp,
};
use crate::checker::CheckInfo;

#[derive(Default, Clone)]
struct ArithUsage {
    add: bool,
    sub: bool,
    mul: bool,
    div: bool,
    rem: bool,
    neg: bool,
}

impl ArithUsage {
    fn any(&self) -> bool {
        self.add || self.sub || self.mul || self.div || self.rem || self.neg
    }
}

#[derive(Default, Clone)]
struct BoxOps {
    new_: bool,
    get: bool,
    set: bool,
    move_: bool,
    drop: bool,
}

#[derive(Default, Clone)]
struct StrOps {
    new_: bool,
    clone: bool,
    concat: bool,
    eq: bool,
    drop: bool,
    move_: bool,
    println: bool,
    eprintln: bool,
}

#[derive(Default, Clone, Copy)]
struct VecOps {
    new_: bool,
    push: bool,
    at: bool,
    at_mut: bool,
    set: bool,
    drop: bool,
    move_: bool,
}

#[derive(Default)]
struct Usage {
    // Parameter flow through specialized calls, including nested task captures.
    formals: BTreeMap<String, (String, usize)>,
    callers: BTreeMap<(String, usize), Vec<(String, usize)>>,
    producers: BTreeSet<(String, usize)>,
    workers: String,
    tables: BTreeSet<(String, String)>,
    box_ops: BoxOps,
    str_ops: StrOps,
    vec_ops: BTreeMap<Type, VecOps>,
    vec_types: BTreeSet<Type>,
    struct_drop: BTreeSet<String>,
    struct_move: BTreeSet<String>,
    struct_clone: BTreeSet<String>,
    print_int: bool,
    trace: bool,
    memset: bool,
    trap_oob: bool,
    trap_oom: bool,
    uses_box: bool,
    uses_string: bool,
    uses_m5: bool,
    uses_json: bool,
    uses_fs_time: bool,
    uses_desktop: bool,
    bytes_move: bool,
    f64_div: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VecOp {
    New,
    Push,
    At,
    Set,
    Drop,
    Move,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Want {
    Own,
    Share,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Storage {
    Local,
    PtrReadOnly,
    PtrInOut,
}

#[derive(Clone)]
struct Var {
    c_name: String,
    ty: Type,
    storage: Storage,
}

#[derive(Clone)]
struct OwnedVar {
    c_name: String,
    ty: Type,
}

#[derive(Clone)]
struct DeferEntry<'a> {
    body: &'a [Stmt],
    snapshot: HashMap<String, Var>,
}

#[derive(Clone)]
struct Scope<'a> {
    joins: Vec<String>,
    seals: BTreeSet<String>,
    vars: HashMap<String, Var>,
    owned: Vec<OwnedVar>,
    temps: Vec<OwnedVar>,
    defers: Vec<DeferEntry<'a>>,
}

impl<'a> Scope<'a> {
    fn new() -> Self {
        Self {
            joins: vec![],
            seals: BTreeSet::new(),
            vars: HashMap::new(),
            owned: Vec::new(),
            temps: Vec::new(),
            defers: Vec::new(),
        }
    }
}

struct UserFn {
    header: String,
    body: String,
    module: usize,
}

fn is_scalar(ty: &Type) -> bool {
    matches!(ty, Type::Int | Type::Bool | Type::F64 | Type::RawPtr)
}

fn is_json_struct(name: &str) -> bool {
    name == "JsonValue" || name == "JsonEntry"
}

fn is_json_vec_elem(ty: &Type) -> bool {
    matches!(ty, Type::Struct(s) if is_json_struct(s))
}

fn field_c_name(struct_name: &str, field: &str) -> String {
    if struct_name == "JsonEntry" {
        field.to_string()
    } else {
        format!("f_{}", field)
    }
}

fn elem_mangle(elem: &Type) -> String {
    match elem {
        Type::Int => "int".to_string(),
        Type::Bool => "bool".to_string(),
        Type::BoxInt => "boxint".to_string(),
        Type::String => "string".to_string(),
        Type::F64 => "f64".to_string(),
        Type::RawPtr => "rawptr".to_string(),
        Type::Bytes => "bytes".to_string(),
        Type::Struct(s) if is_json_struct(s) => s.clone(),
        Type::Struct(s) => format!("s_{}", s),
        _ => "bad".to_string(),
    }
}

fn vec_type_name(elem: &Type) -> String {
    format!("loom_vec_{}", elem_mangle(elem))
}

fn type_tag(ty: &Type) -> String {
    match ty {
        Type::Int => "int".to_string(),
        Type::Bool => "bool".to_string(),
        Type::Unit => "unit".to_string(),
        Type::BoxInt => "boxint".to_string(),
        Type::String => "string".to_string(),
        Type::F64 => "f64".to_string(),
        Type::RawPtr => "rawptr".to_string(),
        Type::Bytes => "bytes".to_string(),
        Type::Vec(elem) => format!("vec_{}", type_tag(elem)),
        Type::Struct(s) => format!("s_{}", s),
        Type::Borrow(_, _) => "borrow".to_string(),
    }
}

fn field_c_type(ty: &Type) -> String {
    if *ty == Type::Unit {
        "unsigned char".to_string()
    } else {
        c_type(ty)
    }
}

fn type_cloneable(ty: &Type, info: &CheckInfo) -> bool {
    type_cloneable_rec(ty, info, &mut BTreeSet::new())
}

fn type_cloneable_rec(ty: &Type, info: &CheckInfo, visiting: &mut BTreeSet<String>) -> bool {
    match ty {
        Type::Int
        | Type::Bool
        | Type::BoxInt
        | Type::String
        | Type::Unit
        | Type::F64
        | Type::RawPtr
        | Type::Bytes => true,
        Type::Struct(n) => {
            if is_json_struct(n) {
                return true;
            }
            match info.structs.get(n) {
            Some(d) => match &d.builtin {
                Some(Builtin::Id(_)) => true,
                Some(_) => false,
                None => {
                    if d.channel || d.interface || !visiting.insert(n.clone()) {
                        return false;
                    }
                    let res = if d.variants.is_empty() {
                        d.fields
                            .iter()
                            .all(|(_, t)| type_cloneable_rec(t, info, visiting))
                    } else {
                        d.variants
                            .iter()
                            .all(|v| v.payload.iter().all(|t| type_cloneable_rec(t, info, visiting)))
                    };
                    visiting.remove(n);
                    res
                }
            },
            None => false,
        }
        }
        _ => false,
    }
}

pub(crate) fn c_type(ty: &Type) -> String {
    match ty {
        Type::Int => "int64_t".to_string(),
        Type::Bool => "bool".to_string(),
        Type::Unit => "void".to_string(),
        Type::BoxInt => "loom_box_int".to_string(),
        Type::String => "loom_string".to_string(),
        Type::F64 => "double".to_string(),
        Type::RawPtr => "void *".to_string(),
        Type::Bytes => "loom_bytes".to_string(),
        Type::Vec(elem) => vec_type_name(elem),
        Type::Struct(s) => format!("loom_s_{}", s),
        Type::Borrow(_, _) => "void".to_string(),
    }
}

pub(crate) fn drop_name_pure(info: &CheckInfo, ty: &Type) -> Option<String> {
    match ty {
        Type::BoxInt => Some("loom_box_int_drop".to_string()),
        Type::String => Some("loom_string_drop".to_string()),
        Type::Bytes => Some("loom_bytes_drop".to_string()),
        Type::Vec(elem) => Some(format!("loom_vec_{}_drop", elem_mangle(elem))),
        Type::Struct(s) => {
            if s == "JsonValue" {
                Some("loom_json_value_drop".to_string())
            } else if s == "JsonEntry" {
                Some("loom_json_entry_drop".to_string())
            } else if info.is_copy(ty) {
                None
            } else {
                Some(format!("loom_s_{}_drop", s))
            }
        }
        _ => None,
    }
}

pub(crate) fn fn_header(f: &Func, c_name: &str) -> String {
    let mut s = format!("static {} {}(", c_type(&f.ret), c_name);
    if f.params.is_empty() {
        s.push_str("void");
    } else {
        let ps: Vec<String> = f
            .params
            .iter()
            .map(|p| {
                let pname = format!("loom_p_{}", p.name);
                match p.mode {
                    ParamMode::In => {
                        if is_scalar(&p.ty) {
                            format!("{} {}", c_type(&p.ty), pname)
                        } else {
                            format!("const {} *{}", c_type(&p.ty), pname)
                        }
                    }
                    ParamMode::InOut => format!("{} *{}", c_type(&p.ty), pname),
                    ParamMode::Sink => format!("{} {}", c_type(&p.ty), pname),
                }
            })
            .collect();
        s.push_str(&ps.join(", "));
    }
    s.push(')');
    s
}

fn c_string_literal(s: &str) -> String {
    let mut out = String::from("\"");
    for &b in s.as_bytes() {
        match b {
            b'\\' => out.push_str("\\\\"),
            b'"' => out.push_str("\\\""),
            b'\n' => out.push_str("\\n"),
            b'\t' => out.push_str("\\t"),
            0x20..=0x7e => out.push(b as char),
            _ => out.push_str(&format!("\\{:03o}", b)),
        }
    }
    out.push('"');
    out
}

fn int_literal_c(v: i64) -> String {
    if v == i64::MIN {
        "(-9223372036854775807LL - 1LL)".to_string()
    } else {
        format!("{}LL", v)
    }
}

fn float_literal_c(v: f64) -> String {
    if v.is_nan() {
        return "strtod(\"nan\", NULL)".to_string();
    }
    if v.is_infinite() {
        return if v > 0.0 {
            "strtod(\"+inf\", NULL)".to_string()
        } else {
            "strtod(\"-inf\", NULL)".to_string()
        };
    }
    let s = format!("{:?}", v);
    if s.contains('.') || s.contains('e') || s.contains('E') {
        s
    } else {
        format!("{}.0", s)
    }
}

fn push_ref(refs: &mut Vec<String>, name: &str) {
    if !refs.iter().any(|r| r == name) {
        refs.push(name.to_string());
    }
}

// Erase only the receiver. Adapters keep C function pointer types compatible.
fn emit_interfaces(program: &Program, usage: &Usage, out: &mut String) {
    for n in &program.interfaces {
        let methods: Vec<_> = program
            .methods
            .iter()
            .filter(|m| m.struct_name == *n)
            .map(|m| &m.func)
            .collect();
        let params = |f: &Func| {
            let mut tail = f.clone();
            tail.params.remove(0);
            let mut args = "void *data".to_string();
            if !tail.params.is_empty() {
                let header = fn_header(&tail, "");
                args.push_str(", ");
                args.push_str(header.split_once('(').unwrap().1.trim_end_matches(')'));
            }
            args
        };
        out.push_str(&format!("struct loom_vt_{n} {{\n"));
        if methods.is_empty() {
            out.push_str("    unsigned char empty;\n");
        }
        for f in &methods {
            out.push_str(&format!(
                "    {} (*m_{})({});\n",
                c_type(&f.ret),
                f.name,
                params(f)
            ));
        }
        out.push_str("};\n");
        for (interface, t) in &usage.tables {
            if interface != n {
                continue;
            }
            let table = format!("loom_table_{}_{n}_{t}", n.len());
            let mut entries = vec![];
            for (index, f) in methods.iter().enumerate() {
                let adapter = format!("{table}_slot_{index}");
                let mut args = vec![format!("(loom_s_{t} *)data")];
                args.extend(
                    f.params
                        .iter()
                        .skip(1)
                        .map(|p| format!("loom_p_{}", p.name)),
                );
                let ret = if f.ret == Type::Unit { "" } else { "return " };
                out.push_str(&format!(
                    "static {} {adapter}({}) {{ {ret}loom_m_{t}_{}({}); }}\n",
                    c_type(&f.ret),
                    params(f),
                    f.name,
                    args.join(", ")
                ));
                entries.push(adapter);
            }
            if entries.is_empty() {
                entries.push("0".into());
            }
            out.push_str(&format!(
                "static const struct loom_vt_{n} {table} = {{ {} }};\n",
                entries.join(", ")
            ));
        }
    }
}

pub fn emit_c11(program: &Program, info: &CheckInfo) -> String {
    let arith = collect_arith_usage(program);
    let mut usage = Usage::default();
    collect_types_program(program, &mut usage);
    usage.uses_desktop = program.desktop_use.is_some();
    let mut work: Vec<_> = program
        .natives
        .iter()
        .filter(|(_, (_, kind))| {
            matches!(kind, crate::ast::Native::Send | crate::ast::Native::Sender)
        })
        .map(|(name, _)| (name.clone(), 0))
        .collect();
    while let Some(key) = work.pop() {
        if usage.producers.insert(key.clone()) {
            work.extend(usage.callers.remove(&key).unwrap_or_default());
        }
    }
    for (f, kind) in program.natives.values() {
        collect_func_types(f, &mut usage);
        if let crate::ast::Native::M5(key) = kind {
            if crate::desktop::is_desktop_key(key) {
                usage.uses_desktop = true;
                usage.uses_json = true;
                usage.uses_string = true;
                usage.str_ops.new_ = true;
                usage.str_ops.drop = true;
                usage.trace = true;
                usage.trap_oom = true;
            } else if key == "raw_is_null" {
            } else if key.starts_with("json_") {
                usage.uses_json = true;
            } else if key.starts_with("fs_") || key.starts_with("time_") {
                usage.uses_fs_time = true;
            } else {
                usage.uses_m5 = true;
            }
        }
        if let crate::ast::Native::New = kind {
            Emitter::new(info, &mut usage).require_drop(&program.channels[&f.ret.to_string()]);
        }
    }

    let has_maps = info
        .structs
        .values()
        .any(|d| matches!(d.builtin, Some(Builtin::Map(_, _))));
    let has_pools = info
        .structs
        .values()
        .any(|d| matches!(d.builtin, Some(Builtin::Pool(_))));
    {
        let mut em = Emitter::new(info, &mut usage);
        for def in info.structs.values() {
            match &def.builtin {
                Some(Builtin::Map(k, v)) => {
                    let (k, v) = (k.clone(), v.clone());
                    if !em.is_copy(&k) {
                        em.require_drop(&k);
                    }
                    if !em.is_copy(&v) {
                        em.require_drop(&v);
                        if type_cloneable(&v, info) {
                            em.require_clone(&v);
                        }
                    }
                }
                Some(Builtin::Pool(t)) => {
                    let t = t.clone();
                    if !em.is_copy(&t) {
                        em.require_drop(&t);
                        if type_cloneable(&t, info) {
                            em.require_clone(&t);
                        }
                    }
                }
                _ => {}
            }
        }
        for (_, kind) in program.natives.values() {
            match kind {
                Native::ArgsGet => {
                    em.usage.uses_string = true;
                    em.require_string_new();
                    em.usage.trap_oob = true;
                }
                Native::IntToString | Native::FileRead | Native::FileWrite => {
                    em.require_string_new();
                }
                _ => {}
            }
        }
        if has_maps || has_pools {
            em.usage.trace = true;
            em.usage.trap_oom = true;
            em.usage.uses_string = true;
        }
    }

    let mut user_fns: Vec<UserFn> = Vec::new();
    let mut user_c_names: Vec<String> = Vec::new();

    for f in &program.functions {
        let c_name = format!("loom_fn_{}", f.name);
        let header = fn_header(f, &c_name);
        let body = {
            let mut em = Emitter::new(info, &mut usage);
            em.emit_func(f, &header)
        };
        user_c_names.push(c_name.clone());
        user_fns.push(UserFn { header, body, module: f.module });
    }
    for md in &program.methods {
        if md.signature {
            continue;
        }
        let c_name = format!("loom_m_{}_{}", md.struct_name, md.func.name);
        let header = fn_header(&md.func, &c_name);
        let body = {
            let mut em = Emitter::new(info, &mut usage);
            em.emit_func(&md.func, &header)
        };
        user_c_names.push(c_name.clone());
        user_fns.push(UserFn { header, body, module: md.func.module });
    }

    let m5_any = usage.uses_m5 || usage.uses_json || usage.uses_fs_time;
    if m5_any {
        usage.uses_string = true;
        usage.str_ops.new_ = true;
        usage.trace = true;
        usage.trap_oom = true;
        usage.vec_types.insert(Type::Vec(Box::new(Type::String)));
    }
    let early_vec_string = m5_any;

    let mut out = String::new();
    let mut refs: Vec<String> = Vec::new();
    let multi_module = program.modules.len() > 1;
    if m5_any {
        out.push_str("#ifndef _WIN32\n#ifndef _POSIX_C_SOURCE\n#define _POSIX_C_SOURCE 200809L\n#endif\n#endif\n\n");
    }
    out.push_str("/* Generated by loomc 1.1.0-m5 (deterministic C11) */\n");
    if multi_module {
        out.push_str(&format!(
            "/* module-hash-width: {} */\n",
            program.hash_width
        ));
    }
    out.push_str("#include <stdbool.h>\n");
    out.push_str("#include <stdint.h>\n");
    out.push_str("#include <stdio.h>\n");
    out.push_str("#include <stdlib.h>\n");
    out.push_str("#include <string.h>\n");
    if usage.uses_desktop {
        out.push_str("#include \"loom_webview_common.h\"\n");
    }
    out.push_str("\n");
    // Trap paths call exit(102); under /O2 MSVC flags the unreachable tail of main.
    out.push_str("#ifdef _MSC_VER\n#pragma warning(disable: 4702)\n#endif\n\n");
    out.push_str("static int loom_argc = 0;\nstatic char **loom_argv = NULL;\n\n");
    const LIBC: &[&str] = &[
        "abs", "labs", "llabs", "atoi", "atol", "atoll", "strlen", "strcmp", "strncmp",
        "puts", "putchar", "getchar", "malloc", "calloc", "realloc", "free", "exit",
        "abort", "printf", "fprintf", "sprintf", "snprintf", "fopen", "fclose", "fwrite",
        "fread", "memcpy", "memset", "memcmp", "strcpy", "strncpy",
    ];
    for e in &program.externs {
        if LIBC.contains(&e.name.as_str()) {
            continue;
        }
        let ret = match e.ret {
            Type::Int => "int64_t",
            Type::Bool => "bool",
            Type::F64 => "double",
            Type::RawPtr => "void *",
            Type::Unit => "void",
            _ => "void",
        };
        let ps: Vec<&str> = e
            .params
            .iter()
            .map(|p| match p.ty {
                Type::Int => "int64_t",
                Type::Bool => "bool",
                Type::String => "const char *",
                Type::F64 => "double",
                Type::RawPtr => "void *",
                _ => "int64_t",
            })
            .collect();
        if ps.is_empty() {
            out.push_str(&format!("extern {} {}(void);\n", ret, e.name));
        } else {
            out.push_str(&format!("extern {} {}({});\n", ret, e.name, ps.join(", ")));
        }
    }
    if !program.externs.is_empty() {
        out.push('\n');
    }

    let threaded = !usage.workers.is_empty() || !program.channels.is_empty();
    if threaded {
        out.push_str(crate::concurrency::RUNTIME);
    }
    // Forward struct typedefs.
    let mut any_forward = false;
    for name in &info.struct_order {
        if is_json_struct(name) {
            continue;
        }
        out.push_str(&format!(
            "typedef struct loom_s_{n} loom_s_{n};\n",
            n = name
        ));
        any_forward = true;
    }
    if any_forward {
        out.push('\n');
    }

    if usage.uses_box {
        out.push_str("typedef struct {\n    int64_t *ptr;\n    uint64_t id;\n} loom_box_int;\n\n");
    }
    if usage.uses_string {
        out.push_str("typedef struct {\n    char *ptr;\n    int64_t len;\n    uint64_t id;\n} loom_string;\n\n");
    }
    if early_vec_string {
        out.push_str("typedef struct {\n    loom_string *data;\n    int64_t len;\n    int64_t cap;\n    uint64_t id;\n} loom_vec_string;\n\n");
    }

    // Traps and checked arithmetic.
    if arith.any() {
        out.push_str("static void loom_trap_overflow(void) {\n");
        out.push_str("    fprintf(stderr, \"loom: integer overflow\\n\");\n");
        out.push_str("    exit(102);\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_trap_overflow");
    }
    if arith.div || arith.rem {
        out.push_str("static void loom_trap_div_zero(void) {\n");
        out.push_str("    fprintf(stderr, \"loom: division by zero\\n\");\n");
        out.push_str("    exit(102);\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_trap_div_zero");
    }
    if usage.trap_oob {
        out.push_str("static void loom_trap_oob(void) {\n");
        out.push_str("    fprintf(stderr, \"loom: index out of bounds\\n\");\n");
        out.push_str("    exit(102);\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_trap_oob");
    }
    if usage.trap_oom {
        out.push_str("static void loom_trap_oom(void) {\n");
        out.push_str("    fprintf(stderr, \"loom: out of memory\\n\");\n");
        out.push_str("    exit(102);\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_trap_oom");
    }
    if arith.add {
        out.push_str("static int64_t loom_checked_add(int64_t a, int64_t b) {\n");
        out.push_str("    if ((b > 0 && a > INT64_MAX - b) || (b < 0 && a < INT64_MIN - b)) {\n");
        out.push_str("        loom_trap_overflow();\n");
        out.push_str("    }\n");
        out.push_str("    return a + b;\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_checked_add");
    }
    if arith.sub {
        out.push_str("static int64_t loom_checked_sub(int64_t a, int64_t b) {\n");
        out.push_str("    if ((b < 0 && a > INT64_MAX + b) || (b > 0 && a < INT64_MIN + b)) {\n");
        out.push_str("        loom_trap_overflow();\n");
        out.push_str("    }\n");
        out.push_str("    return a - b;\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_checked_sub");
    }
    if arith.neg {
        out.push_str("static int64_t loom_checked_neg(int64_t a) {\n");
        out.push_str("    if (a == INT64_MIN) {\n");
        out.push_str("        loom_trap_overflow();\n");
        out.push_str("    }\n");
        out.push_str("    return -a;\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_checked_neg");
    }
    if arith.mul {
        out.push_str("static int64_t loom_checked_mul(int64_t a, int64_t b) {\n");
        out.push_str("    if (a > 0) {\n");
        out.push_str("        if (b > 0) {\n");
        out.push_str("            if (a > INT64_MAX / b) { loom_trap_overflow(); }\n");
        out.push_str("        } else if (b < 0) {\n");
        out.push_str("            if (b < INT64_MIN / a) { loom_trap_overflow(); }\n");
        out.push_str("        }\n");
        out.push_str("    } else if (a < 0) {\n");
        out.push_str("        if (b > 0) {\n");
        out.push_str("            if (a < INT64_MIN / b) { loom_trap_overflow(); }\n");
        out.push_str("        } else if (b < 0) {\n");
        out.push_str("            if (b < INT64_MAX / a) { loom_trap_overflow(); }\n");
        out.push_str("        }\n");
        out.push_str("    }\n");
        out.push_str("    return a * b;\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_checked_mul");
    }
    if arith.div {
        out.push_str("static int64_t loom_checked_div(int64_t a, int64_t b) {\n");
        out.push_str("    if (b == 0) { loom_trap_div_zero(); }\n");
        out.push_str("    if (a == INT64_MIN && b == -1) { loom_trap_overflow(); }\n");
        out.push_str("    return a / b;\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_checked_div");
    }
    if arith.rem {
        out.push_str("static int64_t loom_checked_mod(int64_t a, int64_t b) {\n");
        out.push_str("    if (b == 0) { loom_trap_div_zero(); }\n");
        out.push_str("    if (a == INT64_MIN && b == -1) { loom_trap_overflow(); }\n");
        out.push_str("    return a % b;\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_checked_mod");
    }

    if usage.trace {
        out.push_str("static uint64_t loom_next_obj_id = 0;\n");
        out.push_str("static uint64_t loom_alloc_count = 0;\n");
        out.push_str("static uint64_t loom_drop_count = 0;\n");
        out.push_str("static int loom_trace_state = -1;\n\n");
        out.push_str("static void loom_trace_summary(void) {\n");
        out.push_str("    int64_t live = (int64_t)loom_alloc_count - (int64_t)loom_drop_count;\n");
        out.push_str("    fprintf(stderr, \"[loom-trace] summary allocs=%llu drops=%llu live=%lld\\n\",\n");
        out.push_str("            (unsigned long long)loom_alloc_count,\n");
        out.push_str("            (unsigned long long)loom_drop_count,\n");
        out.push_str("            (long long)live);\n");
        out.push_str("}\n\n");
        out.push_str("static int loom_trace_enabled(void) {\n");
        out.push_str("    if (loom_trace_state >= 0) { return loom_trace_state; }\n");
        out.push_str("    loom_trace_state = 0;\n");
        out.push_str("#ifdef _MSC_VER\n");
        out.push_str("    char *val = NULL;\n");
        out.push_str("    size_t len = 0;\n");
        out.push_str("    if (_dupenv_s(&val, &len, \"LOOM_TRACE_DROPS\") == 0 && val != NULL) {\n");
        out.push_str("        if (val[0] == '1' && val[1] == '\\0') {\n");
        out.push_str("            loom_trace_state = 1;\n");
        out.push_str("            atexit(loom_trace_summary);\n");
        out.push_str("        }\n");
        out.push_str("        free(val);\n");
        out.push_str("    }\n");
        out.push_str("#else\n");
        out.push_str("    const char *val = getenv(\"LOOM_TRACE_DROPS\");\n");
        out.push_str("    if (val != NULL && val[0] == '1' && val[1] == '\\0') {\n");
        out.push_str("        loom_trace_state = 1;\n");
        out.push_str("        atexit(loom_trace_summary);\n");
        out.push_str("    }\n");
        out.push_str("#endif\n");
        out.push_str("    return loom_trace_state;\n");
        out.push_str("}\n\n");
        out.push_str("static uint64_t loom_trace_alloc(int64_t val) {\n");
        out.push_str("    uint64_t id;\n");
        if threaded {
            out.push_str("    loom_lock();\n");
        }
        out.push_str("    loom_next_obj_id += 1;\n");
        out.push_str("    id = loom_next_obj_id;\n");
        out.push_str("    loom_alloc_count += 1;\n");
        out.push_str("    if (loom_trace_enabled()) {\n");
        out.push_str("        fprintf(stderr, \"[loom-trace] alloc #%llu val=%lld\\n\", (unsigned long long)id, (long long)val);\n");
        out.push_str("    }\n");
        if threaded {
            out.push_str("    loom_unlock();\n");
        }
        out.push_str("    return id;\n");
        out.push_str("}\n\n");
        out.push_str("static void loom_trace_drop(uint64_t id, int64_t val) {\n");
        out.push_str("    if (id == 0) { return; }\n");
        if threaded {
            out.push_str("    loom_lock();\n");
        }
        out.push_str("    loom_drop_count += 1;\n");
        out.push_str("    if (loom_trace_enabled()) {\n");
        out.push_str("        fprintf(stderr, \"[loom-trace] drop #%llu val=%lld\\n\", (unsigned long long)id, (long long)val);\n");
        out.push_str("    }\n");
        if threaded {
            out.push_str("    loom_unlock();\n");
        }
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_trace_alloc");
        push_ref(&mut refs, "loom_trace_drop");
    }

    if usage.box_ops.new_ {
        out.push_str("static loom_box_int loom_box_int_new(int64_t v) {\n");
        out.push_str("    int64_t *p = (int64_t *)malloc(sizeof(int64_t));\n");
        out.push_str("    if (p == NULL) { loom_trap_oom(); }\n");
        out.push_str("    *p = v;\n");
        out.push_str("    loom_box_int b;\n");
        out.push_str("    b.ptr = p;\n");
        out.push_str("    b.id = loom_trace_alloc(v);\n");
        out.push_str("    return b;\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_box_int_new");
    }
    if usage.box_ops.get {
        out.push_str("static int64_t loom_box_int_get(const loom_box_int *b) {\n");
        out.push_str("    if (b == NULL || b->ptr == NULL) {\n");
        out.push_str("        fprintf(stderr, \"loom: null box dereference\\n\");\n");
        out.push_str("        exit(102);\n");
        out.push_str("    }\n");
        out.push_str("    return *b->ptr;\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_box_int_get");
    }
    if usage.box_ops.set {
        out.push_str("static void loom_box_int_set(loom_box_int *b, int64_t v) {\n");
        out.push_str("    if (b == NULL || b->ptr == NULL) {\n");
        out.push_str("        fprintf(stderr, \"loom: null box dereference\\n\");\n");
        out.push_str("        exit(102);\n");
        out.push_str("    }\n");
        out.push_str("    *b->ptr = v;\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_box_int_set");
    }
    if usage.box_ops.move_ {
        out.push_str("static loom_box_int loom_box_int_move(loom_box_int *b) {\n");
        out.push_str("    loom_box_int moved = *b;\n");
        out.push_str("    b->ptr = NULL;\n");
        out.push_str("    b->id = 0;\n");
        out.push_str("    return moved;\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_box_int_move");
    }
    if usage.box_ops.drop {
        out.push_str("static void loom_box_int_drop(loom_box_int *b) {\n");
        out.push_str("    if (b != NULL && b->ptr != NULL) {\n");
        out.push_str("        int64_t v = *b->ptr;\n");
        out.push_str("        uint64_t id = b->id;\n");
        out.push_str("        loom_trace_drop(id, v);\n");
        out.push_str("        free(b->ptr);\n");
        out.push_str("        b->ptr = NULL;\n");
        out.push_str("        b->id = 0;\n");
        out.push_str("    }\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_box_int_drop");
    }

    if usage.str_ops.new_ {
        out.push_str("static loom_string loom_string_new(const char *src, int64_t len) {\n");
        out.push_str("    char *p = (char *)malloc((size_t)len + 1);\n");
        out.push_str("    if (p == NULL) { loom_trap_oom(); }\n");
        out.push_str("    if (len > 0) { memcpy(p, src, (size_t)len); }\n");
        out.push_str("    p[(size_t)len] = '\\0';\n");
        out.push_str("    loom_string s;\n");
        out.push_str("    s.ptr = p;\n");
        out.push_str("    s.len = len;\n");
        out.push_str("    s.id = loom_trace_alloc(len);\n");
        out.push_str("    return s;\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_string_new");
    }
    if usage.str_ops.clone {
        out.push_str("static loom_string loom_string_clone(const loom_string *s) {\n");
        out.push_str("    return loom_string_new(s->ptr != NULL ? s->ptr : \"\", s->len);\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_string_clone");
    }
    if usage.str_ops.concat {
        out.push_str("static loom_string loom_string_concat(const loom_string *a, const loom_string *b) {\n");
        out.push_str("    int64_t total;\n");
        out.push_str("    char *p;\n");
        out.push_str("    loom_string s;\n");
        out.push_str("    if (b->len > INT64_MAX - a->len - 1) { loom_trap_oom(); }\n");
        out.push_str("    total = a->len + b->len;\n");
        out.push_str("    p = (char *)malloc((size_t)total + 1);\n");
        out.push_str("    if (p == NULL) { loom_trap_oom(); }\n");
        out.push_str("    if (a->len > 0) { memcpy(p, a->ptr, (size_t)a->len); }\n");
        out.push_str("    if (b->len > 0) { memcpy(p + (size_t)a->len, b->ptr, (size_t)b->len); }\n");
        out.push_str("    p[(size_t)total] = '\\0';\n");
        out.push_str("    s.ptr = p;\n");
        out.push_str("    s.len = total;\n");
        out.push_str("    s.id = loom_trace_alloc(total);\n");
        out.push_str("    return s;\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_string_concat");
    }
    if usage.str_ops.eq {
        out.push_str("static bool loom_string_eq(const loom_string *a, const loom_string *b) {\n");
        out.push_str("    if (a->len != b->len) { return false; }\n");
        out.push_str("    if (a->len == 0) { return true; }\n");
        out.push_str("    return memcmp(a->ptr, b->ptr, (size_t)a->len) == 0;\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_string_eq");
    }
    if usage.str_ops.move_ {
        out.push_str("static loom_string loom_string_move(loom_string *s) {\n");
        out.push_str("    loom_string moved = *s;\n");
        out.push_str("    memset(s, 0, sizeof(*s));\n");
        out.push_str("    return moved;\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_string_move");
    }
    if usage.str_ops.drop {
        out.push_str("static void loom_string_drop(loom_string *s) {\n");
        out.push_str("    if (s != NULL && s->ptr != NULL) {\n");
        out.push_str("        loom_trace_drop(s->id, s->len);\n");
        out.push_str("        free(s->ptr);\n");
        out.push_str("        s->ptr = NULL;\n");
        out.push_str("        s->len = 0;\n");
        out.push_str("        s->id = 0;\n");
        out.push_str("    }\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_string_drop");
    }
    if usage.str_ops.println {
        out.push_str("static void loom_println_string(const loom_string *s) {\n");
        out.push_str("    if (s->len > 0 && s->ptr != NULL) {\n");
        out.push_str("        fwrite(s->ptr, 1, (size_t)s->len, stdout);\n");
        out.push_str("    }\n");
        out.push_str("    fputc('\\n', stdout);\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_println_string");
    }
    if usage.str_ops.eprintln {
        out.push_str("static void loom_eprintln_string(const loom_string *s) {\n");
        out.push_str("    if (s->len > 0 && s->ptr != NULL) {\n");
        out.push_str("        fwrite(s->ptr, 1, (size_t)s->len, stderr);\n");
        out.push_str("    }\n");
        out.push_str("    fputc('\\n', stderr);\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_eprintln_string");
    }

    if usage.uses_m5 || usage.uses_json {
        out.push_str(crate::stdlib_m5_spec::RYU_D2S_C);
        out.push('\n');
        for n in crate::stdlib_m5_spec::RYU_RUNTIME_FUNCTIONS {
            push_ref(&mut refs, n);
        }
    }
    if usage.uses_m5 {
        out.push_str(crate::stdlib_m5_spec::STDLIB_M5_C);
        out.push('\n');
        for n in crate::stdlib_m5_spec::M5_RUNTIME_FUNCTIONS {
            push_ref(&mut refs, n);
        }
    }
    if usage.uses_json {
        out.push_str(crate::data_m5_spec::JSON_RT_C);
        out.push('\n');
        for n in crate::data_m5_spec::JSON_RUNTIME_FUNCTIONS {
            push_ref(&mut refs, n);
        }
    }
    if usage.uses_fs_time {
        out.push_str(crate::data_m5_spec::FS_TIME_RT_C);
        out.push('\n');
        for n in crate::data_m5_spec::FS_TIME_RUNTIME_FUNCTIONS {
            push_ref(&mut refs, n);
        }
    }
    if usage.bytes_move {
        out.push_str("static loom_bytes loom_bytes_move(loom_bytes *b) {\n    loom_bytes moved = *b;\n    memset(b, 0, sizeof(*b));\n    return moved;\n}\n\n");
        push_ref(&mut refs, "loom_bytes_move");
    }
    if usage.f64_div {
        out.push_str("#ifdef _MSC_VER\n#pragma warning(push)\n#pragma warning(disable: 4723)\n#endif\nstatic double loom_f64_div(double a, double b) {\n    return a / b;\n}\n#ifdef _MSC_VER\n#pragma warning(pop)\n#endif\n\n");
        push_ref(&mut refs, "loom_f64_div");
    }
    if has_maps {
        out.push_str(crate::stdlib::MAP_RUNTIME);
        out.push('\n');
    }
    if has_pools {
        out.push_str(crate::stdlib::POOL_RUNTIME);
        out.push('\n');
    }

    // Vec typedefs.
    let vec_type_list: Vec<Type> = usage.vec_types.iter().cloned().collect();
    let mut any_vec = false;
    for ty in &vec_type_list {
        if let Type::Vec(elem) = ty {
            if is_json_vec_elem(elem) {
                continue;
            }
            if early_vec_string && **elem == Type::String {
                continue;
            }
            let ct = c_type(elem);
            let vn = vec_type_name(elem);
            out.push_str(&format!(
                "typedef struct {{\n    {} *data;\n    int64_t len;\n    int64_t cap;\n    uint64_t id;\n}} {};\n\n",
                ct, vn
            ));
            any_vec = true;
        }
    }
    let _ = any_vec;

    // Struct definitions in topological order.
    for name in &info.struct_order {
        if is_json_struct(name) {
            continue;
        }
        if let Some(def) = info.structs.get(name) {
            out.push_str(&format!("struct loom_s_{} {{\n", name));
            if let Some(builtin) = &def.builtin {
                match builtin {
                    Builtin::Map(_, _) => {
                        out.push_str("    loom_hashmap *m;\n    uint64_t id;\n");
                    }
                    Builtin::Pool(_) => {
                        out.push_str("    loom_pool *p;\n    uint64_t id;\n");
                    }
                    Builtin::Id(_) => {
                        out.push_str("    int64_t f_index;\n    uint64_t f_gen;\n");
                    }
                    Builtin::DesktopApp => {
                        out.push_str("    LoomDesktopApp *f_handle;\n    uint64_t id;\n");
                    }
                }
            } else if def.channel {
                out.push_str("    loom_queue *q;\n");
            } else if def.interface {
                out.push_str(&format!(
                    "    void *data;\n    const struct loom_vt_{name} *vtable;\n"
                ));
            } else if def.variants.is_empty() {
                if def.fields.is_empty() {
                    out.push_str("    unsigned char empty;\n");
                }
                for (fname, fty) in &def.fields {
                    out.push_str(&format!("    {} f_{};\n", field_c_type(fty), fname));
                }
            } else {
                out.push_str("    int64_t f_tag;\n    union {\n        unsigned char empty;\n");
                for (i, variant) in def.variants.iter().enumerate() {
                    if variant.payload.is_empty() { continue; }
                    out.push_str("        struct {\n");
                    for (j, ty) in variant.payload.iter().enumerate() {
                        out.push_str(&format!("            {} p{};\n", field_c_type(ty), j));
                    }
                    out.push_str(&format!("        }} v{};\n", i + 1));
                }
                out.push_str("    } f_data;\n");
            }
            out.push_str("};\n\n");
        }
    }

    // Prototypes for Vec helpers and struct drop/move.
    for (elem, ops) in &usage.vec_ops {
        if is_json_vec_elem(elem) {
            continue;
        }
        let ct = c_type(elem);
        let vn = vec_type_name(elem);
        if ops.new_ {
            out.push_str(&format!("static {} {}_new(void);\n", vn, vn));
            push_ref(&mut refs, &format!("{}_new", vn));
        }
        if ops.push {
            out.push_str(&format!("static void {}_push({} *v, {} val);\n", vn, vn, ct));
            push_ref(&mut refs, &format!("{}_push", vn));
        }
        if ops.at {
            out.push_str(&format!(
                "static const {} *{}_at(const {} *v, int64_t i);\n",
                ct, vn, vn
            ));
            push_ref(&mut refs, &format!("{}_at", vn));
        }
        if ops.at_mut {
            out.push_str(&format!(
                "static {} *{}_at_mut({} *v, int64_t i);\n",
                ct, vn, vn
            ));
            push_ref(&mut refs, &format!("{}_at_mut", vn));
        }
        if ops.set {
            out.push_str(&format!(
                "static void {}_set({} *v, int64_t i, {} val);\n",
                vn, vn, ct
            ));
            push_ref(&mut refs, &format!("{}_set", vn));
        }
        if ops.drop {
            out.push_str(&format!("static void {}_drop({} *v);\n", vn, vn));
            push_ref(&mut refs, &format!("{}_drop", vn));
        }
        if ops.move_ {
            out.push_str(&format!("static {} {}_move({} *v);\n", vn, vn, vn));
            push_ref(&mut refs, &format!("{}_move", vn));
        }
    }
    for name in &usage.struct_drop {
        out.push_str(&format!(
            "static void loom_s_{}_drop(loom_s_{} *v);\n",
            name, name
        ));
        push_ref(&mut refs, &format!("loom_s_{}_drop", name));
    }
    for name in &usage.struct_move {
        out.push_str(&format!(
            "static loom_s_{0} loom_s_{0}_move(loom_s_{0} *v);\n",
            name
        ));
        push_ref(&mut refs, &format!("loom_s_{}_move", name));
    }
    if !usage.vec_ops.is_empty() || !usage.struct_drop.is_empty() || !usage.struct_move.is_empty() {
        out.push('\n');
    }

    // Vec helper definitions.
    for (elem, ops) in &usage.vec_ops {
        if is_json_vec_elem(elem) {
            continue;
        }
        let ct = c_type(elem);
        let vn = vec_type_name(elem);
        let copy = info.is_copy(elem);
        if ops.new_ {
            out.push_str(&format!("static {} {}_new(void) {{\n", vn, vn));
            out.push_str(&format!("    {} v;\n", vn));
            out.push_str("    memset(&v, 0, sizeof(v));\n");
            out.push_str("    v.id = loom_trace_alloc(0);\n");
            out.push_str("    return v;\n");
            out.push_str("}\n\n");
        }
        if ops.push {
            out.push_str(&format!(
                "static void {}_push({} *v, {} val) {{\n",
                vn, vn, ct
            ));
            out.push_str("    if (v->len == v->cap) {\n");
            out.push_str("        int64_t new_cap;\n");
            out.push_str(&format!("        {} *nd;\n", ct));
            out.push_str("        if (v->cap > (INT64_MAX / 2) - 1) { loom_trap_oom(); }\n");
            out.push_str("        new_cap = v->cap == 0 ? 4 : v->cap * 2;\n");
            out.push_str(&format!(
                "        nd = ({} *)realloc(v->data, (size_t)new_cap * sizeof({}));\n",
                ct, ct
            ));
            out.push_str("        if (nd == NULL) { loom_trap_oom(); }\n");
            out.push_str("        v->data = nd;\n");
            out.push_str("        v->cap = new_cap;\n");
            out.push_str("    }\n");
            out.push_str("    v->data[v->len] = val;\n");
            out.push_str("    v->len += 1;\n");
            out.push_str("}\n\n");
        }
        if ops.at {
            out.push_str(&format!(
                "static const {} *{}_at(const {} *v, int64_t i) {{\n",
                ct, vn, vn
            ));
            // Keep constant invalid reads as runtime traps under MSVC /WX.
            out.push_str("#ifdef _MSC_VER\n    volatile int64_t runtime_index = i;\n    i = runtime_index;\n#endif\n");
            out.push_str("    if (i < 0 || i >= v->len) { loom_trap_oob(); }\n");
            out.push_str("    return &v->data[i];\n");
            out.push_str("}\n\n");
        }
        if ops.at_mut {
            out.push_str(&format!(
                "static {} *{}_at_mut({} *v, int64_t i) {{\n",
                ct, vn, vn
            ));
            out.push_str("    if (i < 0 || i >= v->len) { loom_trap_oob(); }\n");
            out.push_str("    return &v->data[i];\n");
            out.push_str("}\n\n");
        }
        if ops.set {
            out.push_str(&format!(
                "static void {}_set({} *v, int64_t i, {} val) {{\n",
                vn, vn, ct
            ));
            out.push_str("    if (i < 0 || i >= v->len) { loom_trap_oob(); }\n");
            if !copy {
                if let Some(df) = drop_name_pure(info, elem) {
                    out.push_str(&format!("    {}(&v->data[i]);\n", df));
                }
            }
            out.push_str("    v->data[i] = val;\n");
            out.push_str("}\n\n");
        }
        if ops.drop {
            out.push_str(&format!("static void {}_drop({} *v) {{\n", vn, vn));
            out.push_str("    if (v == NULL) { return; }\n");
            out.push_str("    if (v->data != NULL) {\n");
            if !copy {
                if let Some(df) = drop_name_pure(info, elem) {
                    out.push_str("        for (int64_t i = v->len - 1; i >= 0; i -= 1) {\n");
                    out.push_str(&format!("            {}(&v->data[i]);\n", df));
                    out.push_str("        }\n");
                }
            }
            out.push_str("        free(v->data);\n");
            out.push_str("    }\n");
            out.push_str("    if (v->id != 0) {\n");
            out.push_str("        loom_trace_drop(v->id, v->len);\n");
            out.push_str("    }\n");
            out.push_str("    v->data = NULL;\n");
            out.push_str("    v->len = 0;\n");
            out.push_str("    v->cap = 0;\n");
            out.push_str("    v->id = 0;\n");
            out.push_str("}\n\n");
        }
        if ops.move_ {
            out.push_str(&format!("static {} {}_move({} *v) {{\n", vn, vn, vn));
            out.push_str(&format!("    {} moved = *v;\n", vn));
            out.push_str("    memset(v, 0, sizeof(*v));\n");
            out.push_str("    return moved;\n");
            out.push_str("}\n\n");
        }
    }

    // Struct drop/move definitions.
    for name in &usage.struct_drop {
        if is_json_struct(name) {
            continue;
        }
        let def = match info.structs.get(name) {
            Some(d) => d,
            None => continue,
        };
        out.push_str(&format!(
            "static void loom_s_{}_drop(loom_s_{} *v) {{\n",
            name, name
        ));
        out.push_str("    if (v == NULL) { return; }\n");
        if let Some(builtin) = &def.builtin {
            match builtin {
                Builtin::Map(_, _) => {
                    out.push_str("    if (v->m != NULL) {\n");
                    out.push_str("        int64_t n = (int64_t)v->m->count;\n");
                    out.push_str("        loom_trace_drop(v->id, n);\n");
                    out.push_str("        loom_hashmap_drop_all(v->m);\n");
                    out.push_str("        v->m = NULL;\n");
                    out.push_str("    }\n    v->id = 0;\n");
                }
                Builtin::Pool(_) => {
                    out.push_str("    if (v->p != NULL) {\n");
                    out.push_str("        int64_t n = v->p->count;\n");
                    out.push_str("        loom_trace_drop(v->id, n);\n");
                    out.push_str("        loom_pool_drop_all(v->p);\n");
                    out.push_str("        v->p = NULL;\n");
                    out.push_str("    }\n    v->id = 0;\n");
                }
                Builtin::Id(_) => {}
                Builtin::DesktopApp => {
                    out.push_str("    if (v->f_handle != NULL) {\n");
                    out.push_str("        loom_desktop_drop(v->f_handle);\n");
                    out.push_str("        v->f_handle = NULL;\n");
                    out.push_str("        loom_trace_drop(v->id, 1);\n");
                    out.push_str("        v->id = 0;\n");
                    out.push_str("    }\n");
                }
            }
        } else if def.channel {
            if name.starts_with("LoomGen6_Sender_") {
                out.push_str("    if (v->q) { loom_release_sender(v->q, false); v->q = NULL; }\n");
            } else {
                out.push_str("    if (v->q) { loom_queue_drop(v->q); v->q = NULL; }\n");
            }
        } else if def.variants.is_empty() {
            for (fname, fty) in def.fields.iter().rev() {
                if let Some(df) = drop_name_pure(info, fty) {
                    out.push_str(&format!("    {}(&v->f_{});\n", df, fname));
                }
            }
        } else {
            out.push_str("    switch (v->f_tag) {\n");
            for (i, variant) in def.variants.iter().enumerate() {
                out.push_str(&format!("    case {}:\n", i + 1));
                for (j, ty) in variant.payload.iter().enumerate().rev() {
                    if let Some(df) = drop_name_pure(info, ty) {
                        out.push_str(&format!("        {}(&v->f_data.v{}.p{});\n", df, i + 1, j));
                    }
                }
                out.push_str("        break;\n");
            }
            out.push_str("    default: break;\n    }\n    v->f_tag = 0;\n");
        }
        out.push_str("}\n\n");
    }
    for name in &usage.struct_move {
        out.push_str(&format!(
            "static loom_s_{0} loom_s_{0}_move(loom_s_{0} *v) {{\n",
            name
        ));
        out.push_str(&format!("    loom_s_{} moved = *v;\n", name));
        out.push_str("    memset(v, 0, sizeof(*v));\n");
        out.push_str("    return moved;\n");
        out.push_str("}\n\n");
    }

    let builtins: Vec<(String, Builtin)> = info
        .struct_order
        .iter()
        .filter_map(|n| {
            info.structs
                .get(n)
                .and_then(|d| d.builtin.clone().map(|b| (n.clone(), b)))
        })
        .collect();
    if !usage.struct_clone.is_empty() {
        for name in &usage.struct_clone {
            out.push_str(&format!(
                "void loom_clone_s_{n}(const loom_s_{n} *src, loom_s_{n} *dst);\n",
                n = name
            ));
        }
        out.push('\n');
        for name in &info.struct_order {
            if !usage.struct_clone.contains(name) {
                continue;
            }
            let Some(def) = info.structs.get(name) else { continue };
            out.push_str(&format!(
                "void loom_clone_s_{n}(const loom_s_{n} *src, loom_s_{n} *dst) {{\n",
                n = name
            ));
            out.push_str("    memset(dst, 0, sizeof(*dst));\n");
            if !def.variants.is_empty() {
                out.push_str("    dst->f_tag = src->f_tag;\n");
                out.push_str("    switch (src->f_tag) {\n");
                for (i, variant) in def.variants.iter().enumerate() {
                    out.push_str(&format!("    case {}:\n", i + 1));
                    for (j, fty) in variant.payload.iter().enumerate() {
                        let src_f = format!("src->f_data.v{}.p{}", i + 1, j);
                        let dst_f = format!("dst->f_data.v{}.p{}", i + 1, j);
                        if info.is_copy(fty) {
                            out.push_str(&format!("        {} = {};\n", dst_f, src_f));
                        } else {
                            match fty {
                                Type::BoxInt => out.push_str(&format!(
                                    "        {} = loom_box_int_new(loom_box_int_get(&{}));\n",
                                    dst_f, src_f
                                )),
                                Type::String => out.push_str(&format!(
                                    "        {} = loom_string_clone(&{});\n",
                                    dst_f, src_f
                                )),
                                Type::Bytes => out.push_str(&format!(
                                    "        {} = loom_bytes_clone(&{});\n",
                                    dst_f, src_f
                                )),
                                Type::Struct(child) if child == "JsonValue" => out.push_str(&format!(
                                    "        {} = loom_json_value_clone(&{});\n",
                                    dst_f, src_f
                                )),
                                Type::Struct(child) if child == "JsonEntry" => out.push_str(&format!(
                                    "        {} = loom_json_entry_clone(&{});\n",
                                    dst_f, src_f
                                )),
                                Type::Struct(child) => out.push_str(&format!(
                                    "        loom_clone_s_{c}(&{s}, &{d});\n",
                                    c = child,
                                    s = src_f,
                                    d = dst_f
                                )),
                                _ => out.push_str(&format!("        {} = {};\n", dst_f, src_f)),
                            }
                        }
                    }
                    out.push_str("        break;\n");
                }
                out.push_str("    default: break;\n    }\n");
            } else {
            for (fname, fty) in &def.fields {
                if info.is_copy(fty) {
                    out.push_str(&format!("    dst->f_{f} = src->f_{f};\n", f = fname));
                } else {
                    match fty {
                        Type::BoxInt => out.push_str(&format!(
                            "    dst->f_{f} = loom_box_int_new(loom_box_int_get(&src->f_{f}));\n",
                            f = fname
                        )),
                        Type::String => out.push_str(&format!(
                            "    dst->f_{f} = loom_string_clone(&src->f_{f});\n",
                            f = fname
                        )),
                        Type::Bytes => out.push_str(&format!(
                            "    dst->f_{f} = loom_bytes_clone(&src->f_{f});\n",
                            f = fname
                        )),
                        Type::Struct(child) if child == "JsonValue" => out.push_str(&format!(
                            "    dst->f_{f} = loom_json_value_clone(&src->f_{f});\n",
                            f = fname
                        )),
                        Type::Struct(child) if child == "JsonEntry" => out.push_str(&format!(
                            "    dst->f_{f} = loom_json_entry_clone(&src->f_{f});\n",
                            f = fname
                        )),
                        Type::Struct(child) => out.push_str(&format!(
                            "    loom_clone_s_{c}(&src->f_{f}, &dst->f_{f});\n",
                            c = child,
                            f = fname
                        )),
                        _ => out.push_str(&format!("    dst->f_{f} = src->f_{f};\n", f = fname)),
                    }
                }
            }
            }
            out.push_str("}\n\n");
        }
    }
    if !builtins.is_empty() {
        let mut drop_adapters: BTreeMap<String, Type> = BTreeMap::new();
        let mut clone_adapters: BTreeMap<String, Type> = BTreeMap::new();
        for (_, b) in &builtins {
            match b {
                Builtin::Map(k, v) => {
                    if !info.is_copy(k) {
                        drop_adapters.insert(type_tag(k), k.clone());
                    }
                    if !info.is_copy(v) {
                        drop_adapters.insert(type_tag(v), v.clone());
                        if type_cloneable(v, info) {
                            clone_adapters.insert(type_tag(v), v.clone());
                        }
                    }
                }
                Builtin::Pool(t) => {
                    if !info.is_copy(t) {
                        drop_adapters.insert(type_tag(t), t.clone());
                        if type_cloneable(t, info) {
                            clone_adapters.insert(type_tag(t), t.clone());
                        }
                    }
                }
                Builtin::Id(_) => {}
                Builtin::DesktopApp => {}
            }
        }
        for (tag, ty) in &drop_adapters {
            if let Some(df) = drop_name_pure(info, ty) {
                out.push_str(&format!(
                    "void loom_drop_ptr_{tag}(void *p) {{ {df}(({ct} *)p); }}\n",
                    ct = c_type(ty)
                ));
            }
        }
        for (tag, ty) in &clone_adapters {
            match ty {
                Type::BoxInt => {
                    out.push_str(&format!(
                        "void loom_clone_ptr_{tag}(const void *src, void *dst) {{\n    const loom_box_int *s = (const loom_box_int *)src;\n    loom_box_int *d = (loom_box_int *)dst;\n    *d = loom_box_int_new(loom_box_int_get(s));\n}}\n"
                    ));
                }
                Type::String => {
                    out.push_str(&format!(
                        "void loom_clone_ptr_{tag}(const void *src, void *dst) {{\n    const loom_string *s = (const loom_string *)src;\n    loom_string *d = (loom_string *)dst;\n    *d = loom_string_clone(s);\n}}\n"
                    ));
                }
                Type::Bytes => {
                    out.push_str(&format!(
                        "void loom_clone_ptr_{tag}(const void *src, void *dst) {{\n    const loom_bytes *s = (const loom_bytes *)src;\n    loom_bytes *d = (loom_bytes *)dst;\n    *d = loom_bytes_clone(s);\n}}\n"
                    ));
                }
                Type::Struct(n) if n == "JsonValue" => {
                    out.push_str(&format!(
                        "void loom_clone_ptr_{tag}(const void *src, void *dst) {{\n    const LoomJsonValue *s = (const LoomJsonValue *)src;\n    LoomJsonValue *d = (LoomJsonValue *)dst;\n    *d = loom_json_value_clone(s);\n}}\n"
                    ));
                }
                Type::Struct(n) if n == "JsonEntry" => {
                    out.push_str(&format!(
                        "void loom_clone_ptr_{tag}(const void *src, void *dst) {{\n    const LoomJsonEntry *s = (const LoomJsonEntry *)src;\n    LoomJsonEntry *d = (LoomJsonEntry *)dst;\n    *d = loom_json_entry_clone(s);\n}}\n"
                    ));
                }
                Type::Struct(n) => {
                    out.push_str(&format!(
                        "void loom_clone_ptr_{tag}(const void *src, void *dst) {{\n    loom_clone_s_{n}((const loom_s_{n} *)src, (loom_s_{n} *)dst);\n}}\n",
                        n = n
                    ));
                }
                _ => {}
            }
        }
        for (name, b) in &builtins {
            match b {
                Builtin::Map(k, v) => {
                    let kt = type_tag(k);
                    let vt = type_tag(v);
                    let kd = if info.is_copy(k) {
                        "NULL".to_string()
                    } else {
                        format!("loom_drop_ptr_{kt}")
                    };
                    let vd = if info.is_copy(v) {
                        "NULL".to_string()
                    } else {
                        format!("loom_drop_ptr_{vt}")
                    };
                    let vc = if info.is_copy(v) {
                        "NULL".to_string()
                    } else if type_cloneable(v, info) {
                        format!("loom_clone_ptr_{vt}")
                    } else {
                        "NULL".to_string()
                    };
                    let (hf, ef) = if *k == Type::Int {
                        ("loom_hash_int", "loom_eq_int")
                    } else {
                        ("loom_hash_string", "loom_eq_string")
                    };
                    out.push_str(&format!(
                        "const loom_map_desc loom_map_desc_{name} = {{ sizeof({ks}), sizeof({vs}), {hf}, {ef}, {kd}, {vd}, {vc} }};\n",
                        ks = c_type(k),
                        vs = c_type(v),
                    ));
                }
                Builtin::Pool(t) => {
                    let tt = type_tag(t);
                    let td = if info.is_copy(t) {
                        "NULL".to_string()
                    } else {
                        format!("loom_drop_ptr_{tt}")
                    };
                    let tc = if info.is_copy(t) {
                        "NULL".to_string()
                    } else if type_cloneable(t, info) {
                        format!("loom_clone_ptr_{tt}")
                    } else {
                        "NULL".to_string()
                    };
                    out.push_str(&format!(
                        "const loom_pool_desc loom_pool_desc_{name} = {{ sizeof({ct}), {td}, {tc} }};\n",
                        ct = c_type(t),
                    ));
                }
                Builtin::Id(_) => {}
                Builtin::DesktopApp => {}
            }
        }
        out.push('\n');
    }

    if usage.print_int {
        out.push_str("static void loom_print_int(int64_t v) {\n");
        out.push_str("    printf(\"%lld\\n\", (long long)v);\n");
        out.push_str("}\n\n");
        push_ref(&mut refs, "loom_print_int");
    }

    // User function prototypes and definitions.
    for uf in &user_fns {
        out.push_str(&uf.header);
        out.push_str(";\n");
    }
    if !user_fns.is_empty() {
        out.push('\n');
    }
    emit_interfaces(program, &usage, &mut out);
    crate::concurrency::wrappers(program, info, &mut out);
    crate::stdlib::wrappers(program, info, &mut out);
    for n in program.natives.keys() {
        push_ref(&mut refs, &format!("loom_fn_{n}"));
    }
    out.push_str(&usage.workers);
    if multi_module {
        for m in &program.modules {
            out.push_str(&format!("/* module: {} */\n", m.canonical));
            for uf in user_fns.iter().filter(|u| u.module == m.id) {
                out.push_str(&uf.body);
                out.push('\n');
            }
        }
    } else {
        for uf in &user_fns {
            out.push_str(&uf.body);
            out.push('\n');
        }
    }
    for cname in &user_c_names {
        push_ref(&mut refs, cname);
    }

    let main_ret = info
        .sigs
        .get("main")
        .map(|s| s.ret.clone())
        .unwrap_or(Type::Unit);
    out.push_str("int main(int argc, char **argv) {\n");
    out.push_str("    loom_argc = argc;\n    loom_argv = argv;\n");
    if threaded {
        out.push_str("    loom_init();\n");
    }
    for r in &refs {
        out.push_str(&format!("    (void){};\n", r));
    }
    if main_ret == Type::Int {
        out.push_str("    return (int)loom_fn_main();\n");
    } else {
        out.push_str("    loom_fn_main();\n");
        out.push_str("    return 0;\n");
    }
    out.push_str("}\n");
    out
}

struct Emitter<'a, 'b> {
    info: &'b CheckInfo,
    usage: &'b mut Usage,
    out: String,
    indent: usize,
    tmp_id: usize,
    local_id: usize,
    scopes: Vec<Scope<'a>>,
    loop_scopes: Vec<usize>,
}

impl<'a, 'b> Emitter<'a, 'b> {
    fn new(info: &'b CheckInfo, usage: &'b mut Usage) -> Self {
        Self {
            info,
            usage,
            out: String::new(),
            indent: 1,
            tmp_id: 0,
            local_id: 0,
            scopes: vec![Scope::new()],
            loop_scopes: Vec::new(),
        }
    }

    fn next_tmp(&mut self) -> String {
        self.tmp_id += 1;
        format!("loom_t_{}", self.tmp_id)
    }

    fn next_local(&mut self, name: &str) -> String {
        self.local_id += 1;
        format!("loom_v_{}_{}", name.trim_start_matches('@'), self.local_id)
    }

    fn push_line(&mut self, line: &str) {
        for _ in 0..self.indent {
            self.out.push_str("    ");
        }
        self.out.push_str(line);
        self.out.push('\n');
    }

    fn lookup_var(&self, name: &str) -> Option<Var> {
        for sc in self.scopes.iter().rev() {
            if let Some(v) = sc.vars.get(name) {
                return Some(v.clone());
            }
        }
        None
    }

    fn is_copy(&self, ty: &Type) -> bool {
        self.info.is_copy(ty)
    }

    fn field_type(&self, ty: &Type, field: &str) -> Option<Type> {
        match ty {
            Type::Struct(s) => self.info.field_type(s, field),
            _ => None,
        }
    }

    fn require_box_new(&mut self) {
        self.usage.uses_box = true;
        self.usage.box_ops.new_ = true;
        self.usage.trace = true;
        self.usage.trap_oom = true;
    }

    fn require_box_get(&mut self) {
        self.usage.uses_box = true;
        self.usage.box_ops.get = true;
    }

    fn require_box_set(&mut self) {
        self.usage.uses_box = true;
        self.usage.box_ops.set = true;
    }

    fn require_string_new(&mut self) {
        self.usage.uses_string = true;
        self.usage.str_ops.new_ = true;
        self.usage.trace = true;
        self.usage.trap_oom = true;
    }

    fn require_string_clone(&mut self) {
        self.usage.uses_string = true;
        self.usage.str_ops.clone = true;
        self.usage.str_ops.new_ = true;
        self.usage.trace = true;
        self.usage.trap_oom = true;
    }

    fn require_string_concat(&mut self) {
        self.usage.uses_string = true;
        self.usage.str_ops.concat = true;
        self.usage.trace = true;
        self.usage.trap_oom = true;
    }

    fn require_string_eq(&mut self) {
        self.usage.uses_string = true;
        self.usage.str_ops.eq = true;
    }

    fn require_vec_op(&mut self, elem: &Type, op: VecOp) {
        if is_json_vec_elem(elem) {
            self.usage.uses_json = true;
            return;
        }
        self.usage
            .vec_types
            .insert(Type::Vec(Box::new(elem.clone())));
        if contains_box(elem) {
            self.usage.uses_box = true;
        }
        if contains_string(elem) {
            self.usage.uses_string = true;
        }
        let mut need_drop = false;
        {
            let entry = self.usage.vec_ops.entry(elem.clone()).or_default();
            match op {
                VecOp::New => {
                    entry.new_ = true;
                    self.usage.trace = true;
                }
                VecOp::Push => {
                    entry.push = true;
                    self.usage.trap_oom = true;
                }
                VecOp::At => {
                    entry.at = true;
                    self.usage.trap_oob = true;
                }
                VecOp::Set => {
                    entry.set = true;
                    self.usage.trap_oob = true;
                    need_drop = true;
                }
                VecOp::Drop => {
                    entry.drop = true;
                    self.usage.trace = true;
                    need_drop = true;
                }
                VecOp::Move => {
                    entry.move_ = true;
                }
            }
        }
        if need_drop && !self.is_copy(elem) {
            self.require_drop(elem);
        }
    }

    fn require_drop(&mut self, ty: &Type) -> Option<String> {
        match ty {
            Type::Int | Type::Bool | Type::Unit | Type::Borrow(_, _) | Type::F64 | Type::RawPtr => None,
            Type::Bytes => {
                self.usage.uses_m5 = true;
                Some("loom_bytes_drop".to_string())
            }
            Type::BoxInt => {
                self.usage.uses_box = true;
                self.usage.box_ops.drop = true;
                self.usage.trace = true;
                Some("loom_box_int_drop".to_string())
            }
            Type::String => {
                self.usage.uses_string = true;
                self.usage.str_ops.drop = true;
                self.usage.trace = true;
                Some("loom_string_drop".to_string())
            }
            Type::Vec(elem) => {
                let elem = (**elem).clone();
                self.require_vec_op(&elem, VecOp::Drop);
                Some(format!("loom_vec_{}_drop", elem_mangle(&elem)))
            }
            Type::Struct(s) => {
                if s == "JsonValue" {
                    self.usage.uses_json = true;
                    return Some("loom_json_value_drop".to_string());
                }
                if s == "JsonEntry" {
                    self.usage.uses_json = true;
                    return Some("loom_json_entry_drop".to_string());
                }
                if self.is_copy(ty) {
                    return None;
                }
                if self.usage.struct_drop.insert(s.clone()) {
                    let fields = self
                        .info
                        .structs
                        .get(s)
                        .map(|d| d.fields.clone())
                        .unwrap_or_default();
                    for (_, ft) in fields {
                        self.require_drop(&ft);
                    }
                }
                Some(format!("loom_s_{}_drop", s))
            }
        }
    }

    fn require_move(&mut self, ty: &Type) -> Option<String> {
        match ty {
            Type::Int | Type::Bool | Type::Unit | Type::Borrow(_, _) | Type::F64 | Type::RawPtr => None,
            Type::Bytes => {
                self.usage.uses_m5 = true;
                self.usage.bytes_move = true;
                Some("loom_bytes_move".to_string())
            }
            Type::BoxInt => {
                self.usage.uses_box = true;
                self.usage.box_ops.move_ = true;
                Some("loom_box_int_move".to_string())
            }
            Type::String => {
                self.usage.uses_string = true;
                self.usage.str_ops.move_ = true;
                Some("loom_string_move".to_string())
            }
            Type::Vec(elem) => {
                let elem = (**elem).clone();
                self.require_vec_op(&elem, VecOp::Move);
                Some(format!("loom_vec_{}_move", elem_mangle(&elem)))
            }
            Type::Struct(s) => {
                if s == "JsonValue" || s == "JsonEntry" {
                    self.usage.uses_json = true;
                    self.usage.struct_move.insert(s.clone());
                    return Some(format!("loom_s_{}_move", s));
                }
                if self.is_copy(ty) {
                    return None;
                }
                self.usage.struct_move.insert(s.clone());
                Some(format!("loom_s_{}_move", s))
            }
        }
    }

    fn require_clone(&mut self, ty: &Type) {
        match ty {
            Type::Int | Type::Bool | Type::Unit | Type::Borrow(_, _) | Type::F64 | Type::RawPtr => {}
            Type::Bytes => {
                self.usage.uses_m5 = true;
            }
            Type::BoxInt => {
                self.usage.uses_box = true;
                self.usage.box_ops.new_ = true;
                self.usage.box_ops.get = true;
                self.usage.trace = true;
                self.usage.trap_oom = true;
            }
            Type::String => self.require_string_clone(),
            Type::Vec(_) => {}
            Type::Struct(s) => {
                if is_json_struct(s) {
                    self.usage.uses_json = true;
                    return;
                }
                let builtin = self.info.structs.get(s).and_then(|d| d.builtin.clone());
                if matches!(builtin, Some(Builtin::Id(_)) | Some(Builtin::DesktopApp)) {
                    return;
                }
                if self.usage.struct_clone.insert(s.clone()) {
                    let fields = self
                        .info
                        .structs
                        .get(s)
                        .map(|d| d.fields.clone())
                        .unwrap_or_default();
                    for (_, ft) in fields {
                        self.require_clone(&ft);
                    }
                }
            }
        }
    }

    fn flush_temps(&mut self) {
        let temps = {
            let sc = match self.scopes.last_mut() {
                Some(s) => s,
                None => return,
            };
            std::mem::take(&mut sc.temps)
        };
        for t in temps.into_iter().rev() {
            if let Some(df) = self.require_drop(&t.ty) {
                self.push_line(&format!("{}(&{});", df, t.c_name));
            }
        }
    }

    fn emit_scope_exit(&mut self, idx: usize) {
        let (defers, temps, owned) = match self.scopes.get(idx) {
            Some(sc) => (sc.defers.clone(), sc.temps.clone(), sc.owned.clone()),
            None => return,
        };
        let sc = &self.scopes[idx];
        let joins = sc
            .seals
            .iter()
            .chain(&sc.joins)
            .cloned()
            .collect::<Vec<_>>();
        for line in joins {
            self.push_line(&line);
        }
        for d in defers.into_iter().rev() {
            self.emit_defer(&d);
        }
        for t in temps.into_iter().rev() {
            if let Some(df) = self.require_drop(&t.ty) {
                self.push_line(&format!("{}(&{});", df, t.c_name));
            }
        }
        for o in owned.into_iter().rev() {
            if let Some(df) = self.require_drop(&o.ty) {
                self.push_line(&format!("{}(&{});", df, o.c_name));
            }
        }
    }

    fn cleanup_all_scopes(&mut self) {
        for idx in (0..self.scopes.len()).rev() {
            self.emit_scope_exit(idx);
        }
    }

    fn cleanup_from(&mut self, min_idx: usize) {
        for idx in (min_idx..self.scopes.len()).rev() {
            self.emit_scope_exit(idx);
        }
    }

    fn emit_defer(&mut self, entry: &DeferEntry<'a>) {
        let saved_scopes = std::mem::take(&mut self.scopes);
        let saved_loops = std::mem::take(&mut self.loop_scopes);
        let mut snap_scope = Scope::new();
        snap_scope.vars = entry.snapshot.clone();
        self.scopes.push(snap_scope);
        self.push_line("{");
        self.indent += 1;
        self.scopes.push(Scope::new());
        let exits = self.emit_stmts(entry.body);
        if !exits {
            let idx = self.scopes.len() - 1;
            self.emit_scope_exit(idx);
        }
        self.scopes.pop();
        self.indent -= 1;
        self.push_line("}");
        self.scopes = saved_scopes;
        self.loop_scopes = saved_loops;
    }

    fn emit_func(&mut self, f: &'a Func, header: &str) -> String {
        self.out.push_str(header);
        self.out.push_str(" {\n");
        for p in &f.params {
            let c_name = format!("loom_p_{}", p.name);
            let storage = match p.mode {
                ParamMode::In => {
                    if is_scalar(&p.ty) {
                        Storage::Local
                    } else {
                        Storage::PtrReadOnly
                    }
                }
                ParamMode::InOut => Storage::PtrInOut,
                ParamMode::Sink => Storage::Local,
            };
            self.scopes[0].vars.insert(
                p.name.clone(),
                Var {
                    c_name: c_name.clone(),
                    ty: p.ty.clone(),
                    storage,
                },
            );
            self.push_line(&format!("(void){};", c_name));
            if p.mode == ParamMode::Sink && !self.is_copy(&p.ty) {
                self.require_drop(&p.ty);
                self.scopes[0].owned.push(OwnedVar {
                    c_name: c_name.clone(),
                    ty: p.ty.clone(),
                });
            }
        }
        let exits = self.emit_stmts(&f.body);
        if !exits {
            self.emit_scope_exit(0);
        }
        self.out.push_str("}\n");
        std::mem::take(&mut self.out)
    }

    fn emit_stmts(&mut self, stmts: &'a [Stmt]) -> bool {
        for (index, stmt) in stmts.iter().enumerate() {
            self.emit_stmt(stmt);
            // Seal registration after the last producer, even when the parent
            // waits for another channel before it reaches the scope join.
            if let Stmt::Spawn { task, captures, .. } = stmt {
                for (i, p) in captures.iter().enumerate() {
                    if !self.usage.producers.contains(&(task.clone(), i)) {
                        continue;
                    }
                    let Type::Struct(n) = &p.ty else { continue };
                    if !self.info.structs[n].channel {
                        continue;
                    }
                    let later = stmts[index + 1..].iter().any(|next| match next {
                        Stmt::Spawn { task, captures, .. } => {
                            captures.iter().enumerate().any(|(j, c)| {
                                c.name == p.name
                                    && self.usage.producers.contains(&(task.clone(), j))
                            })
                        }
                        _ => false,
                    });
                    if !later {
                        let (place, _) = self.lower_path(
                            &PathExpr {
                                root: p.name.clone(),
                                fields: vec![],
                                span: p.span,
                            },
                            Want::Share,
                        );
                        self.push_line(&format!("loom_finish_senders(({place}).q);"));
                    }
                }
            }
            if stmt_always_exits(stmt) {
                return true;
            }
        }
        false
    }

    fn emit_scoped_stmts(&mut self, stmts: &'a [Stmt]) -> bool {
        self.scopes.push(Scope::new());
        let exits = self.emit_stmts(stmts);
        if !exits {
            let idx = self.scopes.len() - 1;
            self.emit_scope_exit(idx);
        }
        self.scopes.pop();
        exits
    }

    fn emit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::Let {
                name,
                ty,
                init,
                ..
            } => {
                if ty.as_ref() == Some(&Type::Unit) {
                    self.flush_temps();
                    return;
                }
                let c_name = self.next_local(name);
                let final_ty;
                match init {
                    Some(init_expr) => {
                        let (code, init_ty) = self.lower_expr(init_expr, Want::Own);
                        let ty_final = ty.clone().unwrap_or(init_ty);
                        let ct = c_type(&ty_final);
                        self.push_line(&format!("{} {} = {};", ct, c_name, code));
                        self.push_line(&format!("(void){};", c_name));
                        final_ty = ty_final;
                    }
                    None => {
                        let ty_final = ty.clone().unwrap_or(Type::Int);
                        let ct = c_type(&ty_final);
                        self.push_line(&format!("{} {};", ct, c_name));
                        self.usage.memset = true;
                        self.push_line(&format!(
                            "memset(&{}, 0, sizeof({}));",
                            c_name, c_name
                        ));
                        self.push_line(&format!("(void){};", c_name));
                        final_ty = ty_final;
                    }
                }
                self.scopes.last_mut().expect("scope").vars.insert(
                    name.clone(),
                    Var {
                        c_name: c_name.clone(),
                        ty: final_ty.clone(),
                        storage: Storage::Local,
                    },
                );
                if !self.is_copy(&final_ty) {
                    self.require_drop(&final_ty);
                    self.scopes.last_mut().expect("scope").owned.push(OwnedVar {
                        c_name: c_name.clone(),
                        ty: final_ty,
                    });
                }
                self.flush_temps();
            }
            Stmt::Assign { target, value, .. } => {
                if let Expr::Index { base, index, .. } = target {
                    let base_lval = if let Some(bp) = expr_path(base) {
                        match self.path_lvalue(&bp) {
                            Some((l, _, _)) => l,
                            None => self.lower_place(base),
                        }
                    } else {
                        self.lower_place(base)
                    };
                    let base_ty = self.expr_type(base);
                    let is_bytes = matches!(base_ty, Some(Type::Bytes));
                    let elem = if is_bytes {
                        Type::Int
                    } else {
                        match base_ty {
                            Some(Type::Vec(e)) => *e,
                            _ => {
                                self.flush_temps();
                                return;
                            }
                        }
                    };
                    let (idx_code, _) = self.lower_expr(index, Want::Share);
                    let idx_tmp = self.next_tmp();
                    self.push_line(&format!("int64_t {} = {};", idx_tmp, idx_code));
                    self.push_line(&format!("(void){};", idx_tmp));
                    let (val_code, _) = self.lower_expr(value, Want::Own);
                    if is_bytes {
                        let val_tmp = self.next_tmp();
                        self.push_line(&format!("int64_t {} = {};", val_tmp, val_code));
                        self.push_line(&format!("(void){};", val_tmp));
                        self.usage.uses_m5 = true;
                        self.push_line(&format!(
                            "loom_bytes_set(&({}), {}, {});",
                            base_lval, idx_tmp, val_tmp
                        ));
                        self.flush_temps();
                        return;
                    }
                    let val_expr = if self.is_copy(&elem) {
                        val_code
                    } else {
                        let vt = self.next_tmp();
                        let ct = c_type(&elem);
                        self.push_line(&format!("{} {} = {};", ct, vt, val_code));
                        self.push_line(&format!("(void){};", vt));
                        vt
                    };
                    self.require_vec_op(&elem, VecOp::Set);
                    self.push_line(&format!(
                        "loom_vec_{}_set(&({}), {}, {});",
                        elem_mangle(&elem),
                        base_lval,
                        idx_tmp,
                        val_expr
                    ));
                    self.flush_temps();
                    return;
                }
                if let Some(p) = expr_path(target) {
                    if let Some((lval, ty, _)) = self.path_lvalue(&p) {
                        let (val_code, _) = self.lower_expr(value, Want::Own);
                        if self.is_copy(&ty) {
                            self.push_line(&format!("{} = {};", lval, val_code));
                        } else {
                            let tmp = self.next_tmp();
                            let ct = c_type(&ty);
                            self.push_line(&format!("{} {} = {};", ct, tmp, val_code));
                            self.push_line(&format!("(void){};", tmp));
                            if let Some(df) = self.require_drop(&ty) {
                                self.push_line(&format!("{}(&({}));", df, lval));
                            }
                            self.push_line(&format!("{} = {};", lval, tmp));
                        }
                    }
                }
                self.flush_temps();
            }
            // A value match may return directly from every arm. Do not emit
            // a second return (or a second cleanup) after a terminal block.
            Stmt::Return { value: Some(Expr::Block { body, .. }), .. }
                if block_always_exits(body) => {
                self.emit_scoped_stmts(body);
            }
            Stmt::Return { value, .. } => match value {
                None => {
                    self.cleanup_all_scopes();
                    self.push_line("return;");
                }
                Some(expr) => {
                    let (code, ty) = self.lower_expr(expr, Want::Own);
                    let ret_tmp = self.next_tmp();
                    let ct = c_type(&ty);
                    self.push_line(&format!("{} {} = {};", ct, ret_tmp, code));
                    self.push_line(&format!("(void){};", ret_tmp));
                    self.flush_temps();
                    self.cleanup_all_scopes();
                    self.push_line(&format!("return {};", ret_tmp));
                }
            },
            Stmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                let (cond_code, _) = self.lower_expr(cond, Want::Share);
                let ctmp = self.next_tmp();
                self.push_line(&format!("bool {} = {};", ctmp, cond_code));
                self.push_line(&format!("(void){};", ctmp));
                self.flush_temps();
                self.push_line(&format!("if ({}) {{", ctmp));
                self.indent += 1;
                let _ = self.emit_scoped_stmts(then_body);
                self.indent -= 1;
                if else_body.is_empty() {
                    self.push_line("}");
                } else {
                    self.push_line("} else {");
                    self.indent += 1;
                    let _ = self.emit_scoped_stmts(else_body);
                    self.indent -= 1;
                    self.push_line("}");
                }
            }
            Stmt::While { cond, body, .. } => {
                self.push_line("for (;;) {");
                self.indent += 1;
                let (cond_code, _) = self.lower_expr(cond, Want::Share);
                let ctmp = self.next_tmp();
                self.push_line(&format!("bool {} = {};", ctmp, cond_code));
                self.push_line(&format!("(void){};", ctmp));
                self.flush_temps();
                self.push_line(&format!("if (!{}) {{ break; }}", ctmp));
                self.scopes.push(Scope::new());
                let body_idx = self.scopes.len() - 1;
                self.loop_scopes.push(body_idx);
                let exits = self.emit_stmts(body);
                self.loop_scopes.pop();
                if !exits {
                    self.emit_scope_exit(body_idx);
                }
                self.scopes.pop();
                self.indent -= 1;
                self.push_line("}");
            }
            Stmt::For { var, iter, body, .. } => {
                let p = match expr_path(iter) {
                    Some(p) => p,
                    None => return,
                };
                let (iter_lval, iter_ty, _) = match self.path_lvalue(&p) {
                    Some(x) => x,
                    None => return,
                };
                let is_bytes = matches!(iter_ty, Type::Bytes);
                let elem = match iter_ty {
                    Type::Vec(e) => *e,
                    Type::Bytes => Type::Int,
                    _ => return,
                };
                let idx = self.next_tmp();
                self.push_line(&format!(
                    "for (int64_t {} = 0; {} < ({}).len; {} += 1) {{",
                    idx, idx, iter_lval, idx
                ));
                self.indent += 1;
                self.scopes.push(Scope::new());
                let body_idx = self.scopes.len() - 1;
                let x_name = self.next_local(var);
                let ect = c_type(&elem);
                if is_bytes {
                    self.usage.uses_m5 = true;
                    self.push_line(&format!(
                        "{} {} = (int64_t)(({}).data[{}]);",
                        ect, x_name, iter_lval, idx
                    ));
                    self.push_line(&format!("(void){};", x_name));
                    self.scopes.last_mut().expect("scope").vars.insert(
                        var.clone(),
                        Var {
                            c_name: x_name,
                            ty: Type::Int,
                            storage: Storage::Local,
                        },
                    );
                } else if self.is_copy(&elem) {
                    self.push_line(&format!(
                        "{} {} = ({}).data[{}];",
                        ect, x_name, iter_lval, idx
                    ));
                    self.push_line(&format!("(void){};", x_name));
                    self.scopes.last_mut().expect("scope").vars.insert(
                        var.clone(),
                        Var {
                            c_name: x_name,
                            ty: elem,
                            storage: Storage::Local,
                        },
                    );
                } else {
                    self.push_line(&format!(
                        "const {} *{} = &(({}).data[{}]);",
                        ect, x_name, iter_lval, idx
                    ));
                    self.push_line(&format!("(void){};", x_name));
                    self.scopes.last_mut().expect("scope").vars.insert(
                        var.clone(),
                        Var {
                            c_name: x_name,
                            ty: elem,
                            storage: Storage::PtrReadOnly,
                        },
                    );
                }
                self.loop_scopes.push(body_idx);
                let exits = self.emit_stmts(body);
                self.loop_scopes.pop();
                if !exits {
                    self.emit_scope_exit(body_idx);
                }
                self.scopes.pop();
                self.indent -= 1;
                self.push_line("}");
            }
            Stmt::Select { .. } => unreachable!("lowered select"),
            Stmt::Spawn { task, captures, .. } => {
                let id = self.next_tmp();
                let ctx = format!("loom_ctx_{task}");
                let worker = format!("loom_worker_{task}");
                let mut fields = String::new();
                let mut values = vec![];
                let mut args = vec![];
                let mut release = String::new();
                for (i, p) in captures.iter().enumerate() {
                    let path = PathExpr {
                        root: p.name.clone(),
                        fields: vec![],
                        span: p.span,
                    };
                    let (place, _) = self.lower_path(&path, Want::Share);
                    fields.push_str(&format!(" const {} *p{i};", c_type(&p.ty)));
                    values.push(format!("&({place})"));
                    args.push(format!(
                        "{}ctx->p{i}",
                        if is_scalar(&p.ty) { "*" } else { "" }
                    ));
                    if let Type::Struct(n) = &p.ty {
                        if self.info.structs[n].channel {
                            let queue = format!("({place}).q");
                            if self.usage.producers.contains(&(task.clone(), i)) {
                                self.push_line(&format!("loom_add_sender({queue}, false);"));
                                release.push_str(&format!(
                                    "    loom_release_sender(ctx->p{i}->q, true);\n"
                                ));
                            }
                            if !n.starts_with("LoomGen6_Sender_") {
                                self.scopes
                                    .last_mut()
                                    .unwrap()
                                    .seals
                                    .insert(format!("loom_seal({queue});"));
                            }
                        }
                    }
                }
                if fields.is_empty() {
                    fields.push_str(" int unused;");
                    values.push("0".into());
                }
                let decl = format!("typedef struct {{{fields} }} {ctx};\n");
                if !self.usage.workers.contains(&decl) {
                    self.usage.workers.push_str(&format!("{decl}static LOOM_ENTRY {worker}(void *data) {{\n    {ctx} *ctx = ({ctx} *)data;\n    (void)ctx;\n    loom_fn_{task}({});\n{release}    return 0;\n}}\n",args.join(", ")));
                }
                self.push_line(&format!("{ctx} {id} = {{ {} }};", values.join(", ")));
                self.push_line(&format!(
                    "loom_thread {id}_thread = loom_start({worker}, &{id});"
                ));
                self.scopes
                    .last_mut()
                    .unwrap()
                    .joins
                    .push(format!("loom_join({id}_thread);"));
            }
            Stmt::Defer { body, .. } => {
                let mut snap = HashMap::new();
                for sc in &self.scopes {
                    for (k, v) in &sc.vars {
                        snap.insert(k.clone(), v.clone());
                    }
                }
                self.scopes
                    .last_mut()
                    .expect("scope")
                    .defers
                    .push(DeferEntry {
                        body,
                        snapshot: snap,
                    });
            }
            Stmt::Break { .. } | Stmt::Continue { .. } => {
                if let Some(&min_idx) = self.loop_scopes.last() {
                    self.cleanup_from(min_idx);
                }
                if matches!(stmt, Stmt::Break { .. }) {
                    self.push_line("break;");
                } else {
                    self.push_line("continue;");
                }
            }
            Stmt::ExprStmt { expr, .. } => {
                let (code, ty) = self.lower_expr(expr, Want::Share);
                if ty == Type::Unit {
                    if !code.is_empty() { self.push_line(&format!("{};", code)); }
                } else {
                    self.push_line(&format!("(void)({});", code));
                }
                self.flush_temps();
            }
        }
    }

    fn path_lvalue(&self, p: &PathExpr) -> Option<(String, Type, Storage)> {
        let var = self.lookup_var(&p.root)?;
        let mut code = match var.storage {
            Storage::Local => var.c_name.clone(),
            Storage::PtrReadOnly | Storage::PtrInOut => format!("(*{})", var.c_name),
        };
        let mut ty = var.ty.clone();
        for f in &p.fields {
            let ft = self.field_type(&ty, f)?;
            let cfield = match &ty {
                Type::Struct(s) => field_c_name(s, f),
                _ => format!("f_{}", f),
            };
            code = format!("(({}).{})", code, cfield);
            ty = ft;
        }
        Some((code, ty, var.storage))
    }

    fn lower_place(&mut self, expr: &'a Expr) -> String {
        if let Some(p) = expr_path(expr) {
            if let Some((lval, _, _)) = self.path_lvalue(&p) {
                return lval;
            }
        }
        let (code, _) = self.lower_expr(expr, Want::Share);
        code
    }

    fn expr_type(&self, expr: &Expr) -> Option<Type> {
        match expr {
            Expr::Match { .. } | Expr::Try { .. } => unreachable!("unlowered M2 expression"),
            Expr::Block { ty, .. } => Some(ty.clone()),
            Expr::IntLit(_) => Some(Type::Int),
            Expr::FloatLit(_) => Some(Type::F64),
            Expr::BoolLit(_) => Some(Type::Bool),
            Expr::UnitLit => Some(Type::Unit),
            Expr::StringLit(_) => Some(Type::String),
            Expr::Ident(name, _) => self.lookup_var(name).map(|v| v.ty),
            Expr::Unary { op, expr: inner, .. } => match op {
                UnaryOp::Neg => Some(if self.expr_type(inner) == Some(Type::F64) {
                    Type::F64
                } else {
                    Type::Int
                }),
                UnaryOp::Not => Some(Type::Bool),
            },
            Expr::Binary {
                op, left, right, ..
            } => {
                let lt = self.expr_type(left)?;
                let rt = self.expr_type(right)?;
                match op {
                    BinOp::Add => {
                        if lt == Type::String && rt == Type::String {
                            Some(Type::String)
                        } else if lt == Type::F64 && rt == Type::F64 {
                            Some(Type::F64)
                        } else {
                            Some(Type::Int)
                        }
                    }
                    BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                        if lt == Type::F64 && rt == Type::F64 && *op != BinOp::Mod {
                            Some(Type::F64)
                        } else {
                            Some(Type::Int)
                        }
                    }
                    _ => Some(Type::Bool),
                }
            }
            Expr::Call { callee, .. } => self.info.sigs.get(callee).map(|s| s.ret.clone()),
            Expr::Field { base, field, .. } => {
                let bt = self.expr_type(base)?;
                self.field_type(&bt, field)
            }
            Expr::MethodCall {
                receiver, method, ..
            } => {
                let rt = self.expr_type(receiver)?;
                match rt {
                    Type::String => match method.as_str() {
                        "len" => Some(Type::Int),
                        "is_empty" => Some(Type::Bool),
                        "clone" | "concat" => Some(Type::String),
                        _ => None,
                    },
                    Type::Vec(_) => match method.as_str() {
                        "len" => Some(Type::Int),
                        "is_empty" => Some(Type::Bool),
                        "push" => Some(Type::Unit),
                        _ => None,
                    },
                    Type::Struct(s) => self
                        .info
                        .method_sig(&s, method)
                        .map(|m| m.ret.clone()),
                    _ => None,
                }
            }
            Expr::StructLit { name, .. } => Some(Type::Struct(name.clone())),
            Expr::Index { base, .. } => match self.expr_type(base)? {
                Type::Vec(e) => Some(*e),
                Type::Bytes => Some(Type::Int),
                _ => None,
            },
            Expr::VecNew { elem, .. } => Some(Type::Vec(Box::new(elem.clone()))),
        }
    }

    fn finish_owned(&mut self, ty: &Type, raw: String, want: Want) -> (String, Type) {
        if *ty == Type::Unit || want == Want::Own || is_scalar(ty) {
            return (raw, ty.clone());
        }
        let tmp = self.next_tmp();
        let ct = c_type(ty);
        self.push_line(&format!("{} {} = {};", ct, tmp, raw));
        self.push_line(&format!("(void){};", tmp));
        if !self.is_copy(ty) {
            self.require_drop(ty);
            self.scopes
                .last_mut()
                .expect("scope")
                .temps
                .push(OwnedVar {
                    c_name: tmp.clone(),
                    ty: ty.clone(),
                });
        }
        (tmp, ty.clone())
    }

    fn lower_path(&mut self, p: &PathExpr, want: Want) -> (String, Type) {
        let (lval, ty, _) = match self.path_lvalue(p) {
            Some(x) => x,
            None => return ("0".to_string(), Type::Int),
        };
        if want == Want::Own && !self.is_copy(&ty) {
            if let Some(mf) = self.require_move(&ty) {
                return (format!("{}(&({}))", mf, lval), ty);
            }
        }
        (lval, ty)
    }

    // A later argument may exit via ? before the call takes ownership.
    // Materialize each sink and leave its zeroed slot in the cleanup list.
    fn lower_sink(&mut self, expr: &'a Expr) -> String {
        let (code, ty) = self.lower_expr(expr, Want::Own);
        if let Some(mv) = self.require_move(&ty) {
            let (slot, _) = self.finish_owned(&ty, code, Want::Share);
            format!("{}(&{})", mv, slot)
        } else {
            code
        }
    }

    fn lower_call_arg(&mut self, arg: &'a CallArg, mode: ParamMode, ty: &Type) -> String {
        if let Type::Struct(n) = ty {
            if self.info.structs[n].interface {
                let (place, actual) = self.lower_expr(&arg.expr, Want::Share);
                if actual == *ty {
                    return format!("&({place})");
                }
                let tmp = self.next_tmp();
                self.usage.tables.insert((n.clone(), actual.to_string()));
                self.push_line(&format!(
                    "loom_s_{n} {tmp} = {{ (void *)&({place}), &loom_table_{}_{n}_{actual} }};",
                    n.len()
                ));
                return format!("&{tmp}");
            }
        }
        match mode {
            ParamMode::In => {
                let (code, _) = self.lower_expr(&arg.expr, Want::Share);
                if is_scalar(ty) {
                    code
                } else {
                    format!("&({})", code)
                }
            }
            ParamMode::InOut => {
                let lval = self.lower_place(&arg.expr);
                format!("&({})", lval)
            }
            ParamMode::Sink => self.lower_sink(&arg.expr),
        }
    }

    fn lower_expr(&mut self, expr: &'a Expr, want: Want) -> (String, Type) {
        match expr {
            Expr::Match { .. } | Expr::Try { .. } => unreachable!("unlowered M2 expression"),
            Expr::Block { body, result, ty, span } => {
                self.scopes.push(Scope::new());
                let exits = self.emit_stmts(body);
                let mut code = String::new();
                if *ty != Type::Unit {
                    let path = PathExpr { root: result.clone(), fields: vec![], span: *span };
                    let (v, _) = self.lower_path(&path, Want::Own);
                    code = self.next_tmp();
                    self.push_line(&format!("{} {} = {};", c_type(ty), code, v));
                }
                if !exits {
                    self.emit_scope_exit(self.scopes.len() - 1);
                }
                self.scopes.pop();
                self.finish_owned(ty, code, want)
            }
            Expr::IntLit(v) => (int_literal_c(*v), Type::Int),
            Expr::FloatLit(v) => {
                self.usage.uses_m5 = true;
                (float_literal_c(*v), Type::F64)
            }
            Expr::BoolLit(b) => (if *b { "true" } else { "false" }.to_string(), Type::Bool),
            Expr::StringLit(s) => {
                self.require_string_new();
                let lit = c_string_literal(s);
                let len = s.as_bytes().len();
                let raw = format!("loom_string_new({}, {}LL)", lit, len);
                self.finish_owned(&Type::String, raw, want)
            }
            Expr::UnitLit => ("((unsigned char)0)".to_string(), Type::Unit),
            Expr::Ident(_, _) | Expr::Field { .. } => {
                if let Some(p) = expr_path(expr) {
                    return self.lower_path(&p, want);
                }
                if let Expr::Field { base, field, .. } = expr {
                    let (base_code, base_ty) = self.lower_expr(base, Want::Share);
                    let fty = match self.field_type(&base_ty, field) {
                        Some(t) => t,
                        None => return ("0".to_string(), Type::Int),
                    };
                    let cfield = match &base_ty {
                        Type::Struct(s) => field_c_name(s, field),
                        _ => format!("f_{}", field),
                    };
                    let code = format!("(({}).{})", base_code, cfield);
                    if want == Want::Own && !self.is_copy(&fty) {
                        if let Some(mf) = self.require_move(&fty) {
                            return (format!("{}(&({}))", mf, code), fty);
                        }
                    }
                    return (code, fty);
                }
                ("0".to_string(), Type::Int)
            }
            Expr::Index { base, index, .. } => {
                let (base_code, base_ty) = self.lower_expr(base, Want::Share);
                if base_ty == Type::Bytes {
                    let (idx_code, _) = self.lower_expr(index, Want::Share);
                    self.usage.uses_m5 = true;
                    return (
                        format!("((int64_t)loom_bytes_get(&({}), {}))", base_code, idx_code),
                        Type::Int,
                    );
                }
                let elem = match base_ty {
                    Type::Vec(e) => *e,
                    _ => return ("0".to_string(), Type::Int),
                };
                let (idx_code, _) = self.lower_expr(index, Want::Share);
                self.require_vec_op(&elem, VecOp::At);
                let code = format!(
                    "(*loom_vec_{}_at(&({}), {}))",
                    elem_mangle(&elem),
                    base_code,
                    idx_code
                );
                (code, elem)
            }
            Expr::VecNew { elem, .. } => {
                let ty = Type::Vec(Box::new(elem.clone()));
                self.require_vec_op(elem, VecOp::New);
                let raw = format!("loom_vec_{}_new()", elem_mangle(elem));
                self.finish_owned(&ty, raw, want)
            }
            Expr::Unary { op, expr: inner, .. } => {
                let inner_ty = self.expr_type(inner);
                let (code, _) = self.lower_expr(inner, Want::Share);
                match op {
                    UnaryOp::Neg if inner_ty == Some(Type::F64) => {
                        (format!("(-({}))", code), Type::F64)
                    }
                    UnaryOp::Neg => (format!("loom_checked_neg({})", code), Type::Int),
                    UnaryOp::Not => (format!("(!({}))", code), Type::Bool),
                }
            }
            Expr::Binary {
                op, left, right, ..
            } => match op {
                BinOp::And | BinOp::Or => {
                    let (lcode, _) = self.lower_expr(left, Want::Share);
                    let lhs_tmp = self.next_tmp();
                    self.push_line(&format!("bool {} = {};", lhs_tmp, lcode));
                    let res_tmp = self.next_tmp();
                    if *op == BinOp::And {
                        self.push_line(&format!("bool {} = false;", res_tmp));
                        self.push_line(&format!("if ({}) {{", lhs_tmp));
                    } else {
                        self.push_line(&format!("bool {} = true;", res_tmp));
                        self.push_line(&format!("if (!{}) {{", lhs_tmp));
                    }
                    self.indent += 1;
                    self.scopes.push(Scope::new());
                    let (rcode, _) = self.lower_expr(right, Want::Share);
                    self.push_line(&format!("{} = {};", res_tmp, rcode));
                    self.flush_temps();
                    self.scopes.pop();
                    self.indent -= 1;
                    self.push_line("}");
                    (res_tmp, Type::Bool)
                }
                BinOp::Add => {
                    let lt = self.expr_type(left);
                    if lt == Some(Type::String) {
                        let (lcode, _) = self.lower_expr(left, Want::Share);
                        let (rcode, _) = self.lower_expr(right, Want::Share);
                        self.require_string_concat();
                        let raw = format!(
                            "loom_string_concat(&({}), &({}))",
                            lcode, rcode
                        );
                        self.finish_owned(&Type::String, raw, want)
                    } else if lt == Some(Type::F64) {
                        let (lcode, _) = self.lower_expr(left, Want::Share);
                        let (rcode, _) = self.lower_expr(right, Want::Share);
                        (format!("(({}) + ({}))", lcode, rcode), Type::F64)
                    } else {
                        let (lcode, _) = self.lower_expr(left, Want::Share);
                        let (rcode, _) = self.lower_expr(right, Want::Share);
                        (format!("loom_checked_add({}, {})", lcode, rcode), Type::Int)
                    }
                }
                BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                    let is_f64 = self.expr_type(left) == Some(Type::F64);
                    let (lcode, _) = self.lower_expr(left, Want::Share);
                    let (rcode, _) = self.lower_expr(right, Want::Share);
                    if is_f64 && *op != BinOp::Mod {
                        if *op == BinOp::Div {
                            self.usage.f64_div = true;
                            (format!("loom_f64_div({}, {})", lcode, rcode), Type::F64)
                        } else {
                            let cop = if *op == BinOp::Sub { "-" } else { "*" };
                            (format!("(({}) {} ({}))", lcode, cop, rcode), Type::F64)
                        }
                    } else {
                        let cname = match op {
                            BinOp::Sub => "loom_checked_sub",
                            BinOp::Mul => "loom_checked_mul",
                            BinOp::Div => "loom_checked_div",
                            _ => "loom_checked_mod",
                        };
                        (format!("{}({}, {})", cname, lcode, rcode), Type::Int)
                    }
                }
                BinOp::Eq | BinOp::Ne => {
                    let lt = self.expr_type(left);
                    if lt == Some(Type::String) {
                        let (lcode, _) = self.lower_expr(left, Want::Share);
                        let (rcode, _) = self.lower_expr(right, Want::Share);
                        self.require_string_eq();
                        let raw = format!("loom_string_eq(&({}), &({}))", lcode, rcode);
                        let code = if *op == BinOp::Ne {
                            format!("(!({}))", raw)
                        } else {
                            raw
                        };
                        (code, Type::Bool)
                    } else {
                        let (lcode, _) = self.lower_expr(left, Want::Share);
                        let (rcode, _) = self.lower_expr(right, Want::Share);
                        let is_id = matches!(&lt, Some(Type::Struct(n)) if matches!(
                            self.info.structs.get(n).and_then(|d| d.builtin.as_ref()),
                            Some(Builtin::Id(_))
                        ));
                        if is_id {
                            let id_ct = lt
                                .clone()
                                .map(|t| c_type(&t))
                                .unwrap_or_else(|| "int64_t".to_string());
                            let ltmp = self.next_tmp();
                            self.push_line(&format!("{} {} = {};", id_ct, ltmp, lcode));
                            let rtmp = self.next_tmp();
                            self.push_line(&format!("{} {} = {};", id_ct, rtmp, rcode));
                            let raw = format!(
                                "((({l}).f_index == ({r}).f_index) && (({l}).f_gen == ({r}).f_gen))",
                                l = ltmp,
                                r = rtmp
                            );
                            let code = if *op == BinOp::Ne {
                                format!("(!({}))", raw)
                            } else {
                                raw
                            };
                            (code, Type::Bool)
                        } else {
                            let cmp = if *op == BinOp::Eq { "==" } else { "!=" };
                            (format!("(({}) {} ({}))", lcode, cmp, rcode), Type::Bool)
                        }
                    }
                }
                BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                    let (lcode, _) = self.lower_expr(left, Want::Share);
                    let (rcode, _) = self.lower_expr(right, Want::Share);
                    let cmp = match op {
                        BinOp::Lt => "<",
                        BinOp::Le => "<=",
                        BinOp::Gt => ">",
                        _ => ">=",
                    };
                    (format!("(({}) {} ({}))", lcode, cmp, rcode), Type::Bool)
                }
            },
            Expr::Call { callee, args, .. } => {
                match callee.as_str() {
                    "box_new" => {
                        let v = if args.is_empty() {
                            "0".to_string()
                        } else {
                            self.lower_call_arg(&args[0], ParamMode::In, &Type::Int)
                        };
                        self.require_box_new();
                        let raw = format!("loom_box_int_new({})", v);
                        self.finish_owned(&Type::BoxInt, raw, want)
                    }
                    "box_get" => {
                        let p = if args.is_empty() {
                            "NULL".to_string()
                        } else {
                            self.lower_call_arg(&args[0], ParamMode::In, &Type::BoxInt)
                        };
                        self.require_box_get();
                        (format!("loom_box_int_get({})", p), Type::Int)
                    }
                    "box_set" => {
                        let p = if args.is_empty() {
                            "NULL".to_string()
                        } else {
                            self.lower_call_arg(&args[0], ParamMode::InOut, &Type::BoxInt)
                        };
                        let v = if args.len() > 1 {
                            self.lower_call_arg(&args[1], ParamMode::In, &Type::Int)
                        } else {
                            "0".to_string()
                        };
                        self.require_box_set();
                        (format!("loom_box_int_set({}, {})", p, v), Type::Unit)
                    }
                    "print_int" => {
                        let v = if args.is_empty() {
                            "0".to_string()
                        } else {
                            self.lower_call_arg(&args[0], ParamMode::In, &Type::Int)
                        };
                        self.usage.print_int = true;
                        (format!("loom_print_int({})", v), Type::Unit)
                    }
                    "println" => {
                        let p = if args.is_empty() {
                            "NULL".to_string()
                        } else {
                            self.lower_call_arg(&args[0], ParamMode::In, &Type::String)
                        };
                        self.usage.uses_string = true;
                        self.usage.str_ops.println = true;
                        (format!("loom_println_string({})", p), Type::Unit)
                    }
                    "eprintln" => {
                        let p = if args.is_empty() {
                            "NULL".to_string()
                        } else {
                            self.lower_call_arg(&args[0], ParamMode::In, &Type::String)
                        };
                        self.usage.uses_string = true;
                        self.usage.str_ops.eprintln = true;
                        (format!("loom_eprintln_string({})", p), Type::Unit)
                    }
                    _ => {
                        if let Some(ext) = self.info.externs.get(callee) {
                            let ext = ext.clone();
                            let mut c_args = Vec::new();
                            for (arg, (_, pty)) in args.iter().zip(ext.params.iter()) {
                                match pty {
                                    Type::String => {
                                        let (c, _) = self.lower_expr(&arg.expr, Want::Share);
                                        c_args.push(format!("(({}).ptr)", c));
                                    }
                                    _ => {
                                        let (c, _) = self.lower_expr(&arg.expr, Want::Share);
                                        c_args.push(c);
                                    }
                                }
                            }
                            let raw = match callee.as_str() {
                                "abs" if c_args.len() == 1 => {
                                    format!("((int64_t)abs((int)({})))", c_args[0])
                                }
                                "labs" if c_args.len() == 1 => {
                                    format!("((int64_t)labs((long)({})))", c_args[0])
                                }
                                "llabs" if c_args.len() == 1 => {
                                    format!("((int64_t)llabs((long long)({})))", c_args[0])
                                }
                                "atoi" if c_args.len() == 1 => {
                                    format!("((int64_t)atoi({}))", c_args[0])
                                }
                                "atol" if c_args.len() == 1 => {
                                    format!("((int64_t)atol({}))", c_args[0])
                                }
                                "atoll" if c_args.len() == 1 => {
                                    format!("((int64_t)atoll({}))", c_args[0])
                                }
                                "strlen" if c_args.len() == 1 => {
                                    format!("((int64_t)strlen({}))", c_args[0])
                                }
                                "strcmp" if c_args.len() == 2 => {
                                    format!(
                                        "((int64_t)strcmp({}, {}))",
                                        c_args[0], c_args[1]
                                    )
                                }
                                "strncmp" if c_args.len() == 3 => {
                                    format!(
                                        "((int64_t)strncmp({}, {}, (size_t)({})))",
                                        c_args[0], c_args[1], c_args[2]
                                    )
                                }
                                "puts" if c_args.len() == 1 => {
                                    format!("((int64_t)puts({}))", c_args[0])
                                }
                                "putchar" if c_args.len() == 1 => {
                                    format!("((int64_t)putchar((int)({})))", c_args[0])
                                }
                                "exit" if c_args.len() == 1 => {
                                    format!("exit((int)({}))", c_args[0])
                                }
                                _ => format!("{}({})", callee, c_args.join(", ")),
                            };
                            return self.finish_owned(&ext.ret, raw, want);
                        }
                        let sig = match self.info.sigs.get(callee) {
                            Some(s) => s.clone(),
                            None => return ("0".to_string(), Type::Int),
                        };
                        let mut c_args = Vec::new();
                        for (arg, (pmode, pty)) in args.iter().zip(sig.params.iter()) {
                            c_args.push(self.lower_call_arg(arg, *pmode, pty));
                        }
                        let raw = format!("loom_fn_{}({})", callee, c_args.join(", "));
                        self.finish_owned(&sig.ret, raw, want)
                    }
                }
            }
            Expr::MethodCall {
                receiver,
                method,
                args,
                ..
            } => {
                let rty = match self.expr_type(receiver) {
                    Some(t) => t,
                    None => return ("0".to_string(), Type::Int),
                };
                match rty {
                    Type::String => match method.as_str() {
                        "len" => {
                            let (recv, _) = self.lower_expr(receiver, Want::Share);
                            (format!("(({}).len)", recv), Type::Int)
                        }
                        "is_empty" => {
                            let (recv, _) = self.lower_expr(receiver, Want::Share);
                            (format!("((({}).len) == 0)", recv), Type::Bool)
                        }
                        "clone" => {
                            let (recv, _) = self.lower_expr(receiver, Want::Share);
                            self.require_string_clone();
                            let raw = format!("loom_string_clone(&({}))", recv);
                            self.finish_owned(&Type::String, raw, want)
                        }
                        "concat" => {
                            let (recv, _) = self.lower_expr(receiver, Want::Share);
                            let arg = if args.is_empty() {
                                "&loom_empty_string".to_string()
                            } else {
                                self.lower_call_arg(&args[0], ParamMode::In, &Type::String)
                            };
                            self.require_string_concat();
                            let raw = format!("loom_string_concat(&({}), {})", recv, arg);
                            self.finish_owned(&Type::String, raw, want)
                        }
                        _ => ("0".to_string(), Type::Int),
                    },
                    Type::Vec(elem) => {
                        let elem = *elem;
                        match method.as_str() {
                            "len" => {
                                let (recv, _) = self.lower_expr(receiver, Want::Share);
                                (format!("(({}).len)", recv), Type::Int)
                            }
                            "is_empty" => {
                                let (recv, _) = self.lower_expr(receiver, Want::Share);
                                (format!("((({}).len) == 0)", recv), Type::Bool)
                            }
                            "push" => {
                                let recv = self.lower_place(receiver);
                                let val = if args.is_empty() {
                                    "0".to_string()
                                } else {
                                    self.lower_call_arg(&args[0], ParamMode::Sink, &elem)
                                };
                                self.require_vec_op(&elem, VecOp::Push);
                                let m = elem_mangle(&elem);
                                (
                                    format!("loom_vec_{}_push(&({}), {})", m, recv, val),
                                    Type::Unit,
                                )
                            }
                            _ => ("0".to_string(), Type::Int),
                        }
                    }
                    Type::Struct(s) => {
                        let sig = match self.info.method_sig(&s, method) {
                            Some(sig) => sig.clone(),
                            None => return ("0".to_string(), Type::Int),
                        };
                        let self_mode = sig.params.first().map(|p| p.0).unwrap_or(ParamMode::In);
                        let mut c_args = Vec::new();
                        match self_mode {
                            ParamMode::In => {
                                let (recv, _) = self.lower_expr(receiver, Want::Share);
                                c_args.push(format!("&({})", recv));
                            }
                            ParamMode::InOut => {
                                let recv = self.lower_place(receiver);
                                c_args.push(format!("&({})", recv));
                            }
                            ParamMode::Sink => {
                                c_args.push(self.lower_sink(receiver));
                            }
                        }
                        for (arg, (pmode, pty)) in args.iter().zip(sig.params.iter().skip(1)) {
                            c_args.push(self.lower_call_arg(arg, *pmode, pty));
                        }
                        if self.info.structs[&s].interface {
                            let recv = c_args[0].clone();
                            c_args[0] = format!("({recv})->data");
                            let raw =
                                format!("({recv})->vtable->m_{method}({})", c_args.join(", "));
                            return self.finish_owned(&sig.ret, raw, want);
                        }
                        let raw = format!("loom_m_{}_{}({})", s, method, c_args.join(", "));
                        self.finish_owned(&sig.ret, raw, want)
                    }
                    _ => ("0".to_string(), Type::Int),
                }
            }
            Expr::StructLit { name, fields, .. } => {
                let ty = Type::Struct(name.clone());
                let tmp = self.next_tmp();
                let ct = c_type(&ty);
                self.push_line(&format!("{} {};", ct, tmp));
                self.usage.memset = true;
                self.push_line(&format!("memset(&{}, 0, sizeof({}));", tmp, tmp));
                // A later field may propagate an error. Keep the partially
                // initialized value live for cleanup until ownership transfers.
                let owned = !self.is_copy(&ty);
                let mark = self.scopes.last().expect("scope").temps.len();
                if owned {
                    self.require_drop(&ty);
                    self.scopes.last_mut().expect("scope").temps.push(OwnedVar {
                        c_name: tmp.clone(),
                        ty: ty.clone(),
                    });
                }
                for (fname, fexpr, _) in fields {
                    let (vcode, _) = self.lower_expr(fexpr, Want::Own);
                    let cfield = field_c_name(name, fname);
                    self.push_line(&format!("(({}).{}) = {};", tmp, cfield, vcode));
                }
                if owned && want == Want::Own {
                    self.scopes.last_mut().expect("scope").temps.remove(mark);
                }
                (tmp, ty)
            }
        }
    }
}

fn stmt_always_exits(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::ExprStmt { expr: Expr::Block { body, .. }, .. } => block_always_exits(body),
        Stmt::Return { .. } | Stmt::Break { .. } | Stmt::Continue { .. } => true,
        Stmt::If {
            then_body,
            else_body,
            ..
        } => block_always_exits(then_body) && block_always_exits(else_body),
        _ => false,
    }
}

fn block_always_exits(stmts: &[Stmt]) -> bool {
    stmts.iter().any(stmt_always_exits)
}

fn contains_box(ty: &Type) -> bool {
    match ty {
        Type::BoxInt => true,
        Type::Vec(inner) => contains_box(inner),
        _ => false,
    }
}

fn contains_string(ty: &Type) -> bool {
    match ty {
        Type::String => true,
        Type::Vec(inner) => contains_string(inner),
        _ => false,
    }
}

fn collect_types_program(program: &Program, usage: &mut Usage) {
    for sd in &program.structs {
        if is_json_struct(&sd.name) {
            continue;
        }
        for f in &sd.fields {
            collect_type(&f.ty, usage);
        }
    }
    for f in &program.functions {
        collect_func_types(f, usage);
    }
    for md in &program.methods {
        collect_func_types(&md.func, usage);
    }
}

fn collect_func_types(f: &Func, usage: &mut Usage) {
    usage.formals = f
        .params
        .iter()
        .enumerate()
        .map(|(i, p)| (p.name.clone(), (f.name.clone(), i)))
        .collect();
    for p in &f.params {
        collect_type(&p.ty, usage);
    }
    collect_type(&f.ret, usage);
    collect_stmt_types(&f.body, usage);
}

fn collect_type(ty: &Type, usage: &mut Usage) {
    match ty {
        Type::BoxInt => usage.uses_box = true,
        Type::String => usage.uses_string = true,
        Type::F64 => usage.uses_m5 = true,
        Type::Bytes => usage.uses_m5 = true,
        Type::Struct(n) if is_json_struct(n) => usage.uses_json = true,
        Type::Vec(inner) => {
            if is_json_vec_elem(inner) {
                usage.uses_json = true;
            } else {
                usage.vec_types.insert(ty.clone());
            }
            collect_type(inner, usage);
        }
        _ => {}
    }
}

fn collect_stmt_types(stmts: &[Stmt], usage: &mut Usage) {
    for s in stmts {
        match s {
            Stmt::Let { ty, init, .. } => {
                if let Some(t) = ty {
                    collect_type(t, usage);
                }
                if let Some(e) = init {
                    collect_expr_types(e, usage);
                }
            }
            Stmt::Assign { target, value, .. } => {
                collect_expr_types(target, usage);
                collect_expr_types(value, usage);
            }
            Stmt::Return { value: Some(e), .. } | Stmt::ExprStmt { expr: e, .. } => {
                collect_expr_types(e, usage);
            }
            Stmt::Return { value: None, .. }
            | Stmt::Break { .. }
            | Stmt::Continue { .. } => {}
            Stmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                collect_expr_types(cond, usage);
                collect_stmt_types(then_body, usage);
                collect_stmt_types(else_body, usage);
            }
            Stmt::While { cond, body, .. } => {
                collect_expr_types(cond, usage);
                collect_stmt_types(body, usage);
            }
            Stmt::For { iter, body, .. } => {
                collect_expr_types(iter, usage);
                collect_stmt_types(body, usage);
            }
            Stmt::Spawn { task, captures, .. } => {
                for (i, p) in captures.iter().enumerate() {
                    if let Some(arg) = usage.formals.get(&p.name) {
                        usage
                            .callers
                            .entry((task.clone(), i))
                            .or_default()
                            .push(arg.clone());
                    }
                }
            }
            Stmt::Select { .. } => {}
            Stmt::Defer { body, .. } => collect_stmt_types(body, usage),
        }
    }
}

fn collect_expr_types(expr: &Expr, usage: &mut Usage) {
    match expr {
        Expr::Block { body, .. } => collect_stmt_types(body, usage),
        Expr::Unary { expr, .. } => collect_expr_types(expr, usage),
        Expr::Binary { left, right, .. } => {
            collect_expr_types(left, usage);
            collect_expr_types(right, usage);
        }
        Expr::Call { callee, args, .. } => {
            for (i, a) in args.iter().enumerate() {
                if let Expr::Ident(n, _) = &a.expr {
                    if let Some(arg) = usage.formals.get(n) {
                        usage
                            .callers
                            .entry((callee.clone(), i))
                            .or_default()
                            .push(arg.clone());
                    }
                }
                collect_expr_types(&a.expr, usage);
            }
        }
        Expr::MethodCall { receiver, args, .. } => {
            collect_expr_types(receiver, usage);
            for a in args {
                collect_expr_types(&a.expr, usage);
            }
        }
        Expr::Field { base, .. } => collect_expr_types(base, usage),
        Expr::StructLit { name, fields, .. } => {
            if is_json_struct(name) {
                usage.uses_json = true;
            }
            for (_, e, _) in fields {
                collect_expr_types(e, usage);
            }
        }
        Expr::Index { base, index, .. } => {
            collect_expr_types(base, usage);
            collect_expr_types(index, usage);
        }
        Expr::VecNew { elem, .. } => {
            if is_json_vec_elem(elem) {
                usage.uses_json = true;
            } else {
                usage.vec_types.insert(Type::Vec(Box::new(elem.clone())));
            }
            collect_type(elem, usage);
        }
        Expr::FloatLit(_) => {
            usage.uses_m5 = true;
        }
        _ => {}
    }
}

fn collect_arith_usage(program: &Program) -> ArithUsage {
    let mut u = ArithUsage::default();
    for f in &program.functions {
        collect_arith_stmts(&f.body, &mut u);
    }
    for md in &program.methods {
        collect_arith_stmts(&md.func.body, &mut u);
    }
    u
}

fn collect_arith_stmts(stmts: &[Stmt], u: &mut ArithUsage) {
    for s in stmts {
        match s {
            Stmt::Let { init: Some(e), .. } => collect_arith_expr(e, u),
            Stmt::Let { init: None, .. } => {}
            Stmt::Assign { target, value, .. } => {
                collect_arith_expr(target, u);
                collect_arith_expr(value, u);
            }
            Stmt::Return { value: Some(e), .. } | Stmt::ExprStmt { expr: e, .. } => {
                collect_arith_expr(e, u);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                collect_arith_expr(cond, u);
                collect_arith_stmts(then_body, u);
                collect_arith_stmts(else_body, u);
            }
            Stmt::While { cond, body, .. } => {
                collect_arith_expr(cond, u);
                collect_arith_stmts(body, u);
            }
            Stmt::For { iter, body, .. } => {
                collect_arith_expr(iter, u);
                collect_arith_stmts(body, u);
            }
            Stmt::Spawn { .. } | Stmt::Select { .. } => {}
            Stmt::Defer { body, .. } => collect_arith_stmts(body, u),
            Stmt::Return { value: None, .. }
            | Stmt::Break { .. }
            | Stmt::Continue { .. } => {}
        }
    }
}

fn collect_arith_expr(expr: &Expr, u: &mut ArithUsage) {
    match expr {
        Expr::Block { body, .. } => collect_arith_stmts(body, u),
        Expr::Unary { op, expr, .. } => {
            if *op == UnaryOp::Neg {
                u.neg = true;
            }
            collect_arith_expr(expr, u);
        }
        Expr::Binary {
            op, left, right, ..
        } => {
            match op {
                BinOp::Add => u.add = true,
                BinOp::Sub => u.sub = true,
                BinOp::Mul => u.mul = true,
                BinOp::Div => u.div = true,
                BinOp::Mod => u.rem = true,
                _ => {}
            }
            collect_arith_expr(left, u);
            collect_arith_expr(right, u);
        }
        Expr::Call { args, .. } => {
            for a in args {
                collect_arith_expr(&a.expr, u);
            }
        }
        Expr::MethodCall { receiver, args, .. } => {
            collect_arith_expr(receiver, u);
            for a in args {
                collect_arith_expr(&a.expr, u);
            }
        }
        Expr::Field { base, .. } => collect_arith_expr(base, u),
        Expr::StructLit { fields, .. } => {
            for (_, e, _) in fields {
                collect_arith_expr(e, u);
            }
        }
        Expr::Index { base, index, .. } => {
            collect_arith_expr(base, u);
            collect_arith_expr(index, u);
        }
        _ => {}
    }
}

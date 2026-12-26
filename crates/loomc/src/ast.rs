use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: &'static str,
    pub message: String,
    pub file: String,
    pub line: usize,
    pub col: usize,
}

impl Diagnostic {
    pub fn new(
        code: &'static str,
        message: impl Into<String>,
        file: impl Into<String>,
        span: Span,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            file: file.into(),
            line: span.line,
            col: span.col,
        }
    }

    pub fn format_text(&self) -> String {
        format!(
            "error[{}]: {}\n  --> {}:{}:{}",
            self.code, self.message, self.file, self.line, self.col
        )
    }

    pub fn to_json(&self) -> String {
        format!(
            "{{\"code\":\"{}\",\"severity\":\"error\",\"message\":\"{}\",\"file\":\"{}\",\"line\":{},\"column\":{}}}",
            json_escape(self.code),
            json_escape(&self.message),
            json_escape(&self.file),
            self.line,
            self.col
        )
    }
}

pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

pub fn diagnostics_to_json(diags: &[Diagnostic]) -> String {
    let items: Vec<String> = diags.iter().map(Diagnostic::to_json).collect();
    format!(
        "{{\"ok\":{},\"diagnostics\":[{}]}}",
        diags.is_empty(),
        items.join(",")
    )
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Type {
    Int,
    Bool,
    Unit,
    BoxInt,
    String,
    F64,
    RawPtr,
    Bytes,
    Vec(Box<Type>),
    Struct(String),
    Borrow(ParamMode, Box<Type>),
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Type::Int => write!(f, "int"),
            Type::Bool => write!(f, "bool"),
            Type::Unit => write!(f, "()"),
            Type::BoxInt => write!(f, "BoxInt"),
            Type::String => write!(f, "String"),
            Type::F64 => write!(f, "f64"),
            Type::RawPtr => write!(f, "RawPtr"),
            Type::Bytes => write!(f, "Bytes"),
            Type::Vec(inner) => write!(f, "Vec[{}]", inner),
            Type::Struct(name) => write!(f, "{}", name),
            Type::Borrow(mode, inner) => write!(f, "{} {}", mode, inner),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ParamMode {
    In,
    InOut,
    Sink,
}

impl fmt::Display for ParamMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParamMode::In => write!(f, "in"),
            ParamMode::InOut => write!(f, "inout"),
            ParamMode::Sink => write!(f, "sink"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgMode {
    In,
    InOut,
    Move,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub mode: ParamMode,
    pub ty: Type,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FieldDecl {
    pub name: String,
    pub ty: Type,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Variant {
    pub name: String,
    pub payload: Vec<Type>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Arm {
    pub owner: Option<String>,
    pub name: String,
    pub bindings: Vec<String>,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Builtin {
    Map(Type, Type),
    Pool(Type),
    Id(Type),
    DesktopApp,
}

#[derive(Debug, Clone)]
pub struct DesktopUse {
    pub builtin: String,
    pub file: String,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct StructDecl {
    pub generics: Vec<String>,
    pub variants: Vec<Variant>,
    pub name: String,
    pub fields: Vec<FieldDecl>,
    pub span: Span,
    pub builtin: Option<Builtin>,
    pub is_pub: bool,
    pub module: usize,
    pub file: String,
}

#[derive(Debug, Clone)]
pub struct MethodDecl {
    pub signature: bool,
    pub struct_name: String,
    pub func: Func,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ExternDecl {
    pub name: String,
    pub params: Vec<Param>,
    pub ret: Type,
    pub span: Span,
    pub is_pub: bool,
    pub module: usize,
    pub file: String,
}

#[derive(Debug, Clone)]
pub struct ImportDecl {
    pub path: String,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ModuleMeta {
    pub id: usize,
    pub canonical: String,
    pub file: String,
    pub is_root: bool,
}

#[derive(Debug, Clone)]
pub struct Program {
    pub channels: std::collections::BTreeMap<String, Type>,
    pub natives: std::collections::BTreeMap<String, (Func, Native)>,
    pub interfaces: std::collections::BTreeSet<String>,
    pub obligations: Vec<(Type, String, Span, usize)>,
    pub imports: Vec<ImportDecl>,
    pub modules: Vec<ModuleMeta>,
    pub hash_width: usize,
    // Explicit type applications shared by type and expression syntax.
    pub applications: std::collections::BTreeMap<String, (String, Vec<Type>, Span)>,
    pub externs: Vec<ExternDecl>,
    pub functions: Vec<Func>,
    pub structs: Vec<StructDecl>,
    pub methods: Vec<MethodDecl>,
    pub desktop_use: Option<DesktopUse>,
}

#[derive(Debug, Clone)]
pub struct Func {
    pub bounds: Vec<(String, String)>,
    pub generics: Vec<String>,
    pub name: String,
    pub params: Vec<Param>,
    pub ret: Type,
    pub body: Vec<Stmt>,
    pub span: Span,
    pub is_pub: bool,
    pub module: usize,
    pub file: String,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum Native {
    New,
    Send,
    Recv,
    Close,
    Sender,
    Select(bool),
    MapNew(Type, Type),
    MapSet(Type, Type),
    MapGet(Type, Type),
    MapContains(Type, Type),
    MapRemove(Type, Type),
    MapLen(Type, Type),
    MapIsEmpty(Type, Type),
    PoolNew(Type),
    PoolInsert(Type),
    PoolGet(Type),
    PoolSet(Type),
    PoolRemove(Type),
    PoolContains(Type),
    PoolLen(Type),
    PoolIsEmpty(Type),
    ArgsLen,
    ArgsGet,
    FileWrite,
    FileRead,
    Assert,
    IntToString,
    M5(String),
}

#[derive(Debug, Clone)]
pub struct Receive {
    pub channel: String,
    pub binding: Option<String>,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Spawn {
        task: String,
        body: Vec<Stmt>,
        captures: Vec<Param>,
        span: Span,
    },
    Select {
        arms: Vec<Receive>,
        fallback: Option<Vec<Stmt>>,
        span: Span,
    },
    Let {
        name: String,
        mutable: bool,
        ty: Option<Type>,
        init: Option<Expr>,
        span: Span,
    },
    Assign {
        target: Expr,
        value: Expr,
        span: Span,
    },
    Return {
        value: Option<Expr>,
        span: Span,
    },
    If {
        cond: Expr,
        then_body: Vec<Stmt>,
        else_body: Vec<Stmt>,
        span: Span,
    },
    While {
        cond: Expr,
        body: Vec<Stmt>,
        span: Span,
    },
    For {
        var: String,
        iter: Expr,
        body: Vec<Stmt>,
        span: Span,
    },
    Defer {
        body: Vec<Stmt>,
        span: Span,
    },
    Break {
        span: Span,
    },
    Continue {
        span: Span,
    },
    ExprStmt {
        expr: Expr,
        _span: Span,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone)]
pub struct CallArg {
    pub mode: ArgMode,
    pub expr: Expr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum Expr {
    Match {
        value: Box<Expr>,
        arms: Vec<Arm>,
        span: Span,
    },
    Try {
        value: Box<Expr>,
        span: Span,
    },
    // Scoped, lowered expression. A non-unit result is moved out before cleanup.
    Block {
        body: Vec<Stmt>,
        result: String,
        ty: Type,
        span: Span,
    },
    IntLit(i64),
    FloatLit(f64),
    BoolLit(bool),
    StringLit(String),
    UnitLit,
    Ident(String, Span),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
        span: Span,
    },
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
        span: Span,
    },
    Call {
        callee: String,
        args: Vec<CallArg>,
        span: Span,
    },
    Field {
        base: Box<Expr>,
        field: String,
        span: Span,
    },
    MethodCall {
        receiver: Box<Expr>,
        method: String,
        args: Vec<CallArg>,
        span: Span,
    },
    StructLit {
        name: String,
        fields: Vec<(String, Expr, Span)>,
        span: Span,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
        span: Span,
    },
    VecNew {
        elem: Type,
        span: Span,
    },
}

#[derive(Debug, Clone)]
pub struct PathExpr {
    pub root: String,
    pub fields: Vec<String>,
    pub span: Span,
}

pub fn expr_path(expr: &Expr) -> Option<PathExpr> {
    match expr {
        Expr::Ident(name, span) => Some(PathExpr {
            root: name.clone(),
            fields: Vec::new(),
            span: *span,
        }),
        Expr::Field { base, field, .. } => {
            let mut p = expr_path(base)?;
            p.fields.push(field.clone());
            Some(p)
        }
        _ => None,
    }
}

pub fn format_path(root: &str, fields: &[String]) -> String {
    if fields.is_empty() {
        root.to_string()
    } else {
        format!("{}.{}", root, fields.join("."))
    }
}

pub fn paths_overlap(a_root: &str, a_fields: &[String], b_root: &str, b_fields: &[String]) -> bool {
    if a_root != b_root {
        return false;
    }
    let n = a_fields.len().min(b_fields.len());
    a_fields[..n] == b_fields[..n]
}

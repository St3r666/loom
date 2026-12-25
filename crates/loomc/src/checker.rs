use std::collections::{BTreeMap, HashMap};

use crate::ast::{
    ArgMode, BinOp, Diagnostic, Expr, Func, ParamMode, Program, Span, Stmt, Type, UnaryOp,
};

#[derive(Debug, Clone)]
pub struct FnSig {
    pub params: Vec<(ParamMode, Type)>,
    pub ret: Type,
}

#[derive(Debug, Clone)]
struct Binding {
    ty: Type,
    mutable: bool,
    borrow_mode: Option<ParamMode>,
    moved: bool,
}

pub fn check(program: &Program, file: &str) -> Result<BTreeMap<String, FnSig>, Vec<Diagnostic>> {
    let mut sigs = BTreeMap::new();
    let mut diags = Vec::new();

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

    for f in &program.functions {
        if sigs.contains_key(&f.name) {
            diags.push(Diagnostic::new(
                "E0103",
                format!("duplicate function definition '{}'", f.name),
                file,
                f.span,
            ));
            continue;
        }
        sigs.insert(
            f.name.clone(),
            FnSig {
                params: f.params.iter().map(|p| (p.mode, p.ty)).collect(),
                ret: f.ret,
            },
        );
    }

    match sigs.get("main") {
        None => {
            diags.push(Diagnostic::new(
                "E0104",
                "missing entry function 'fn main() -> int' or 'fn main()'",
                file,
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
                diags.push(Diagnostic::new(
                    "E0104",
                    "invalid 'main' signature: expected 'fn main() -> int' or 'fn main()'",
                    file,
                    main_span,
                ));
            }
        }
    }

    for f in &program.functions {
        let mut checker = FnChecker {
            file: file.to_string(),
            sigs: &sigs,
            ret_ty: f.ret,
            scopes: vec![HashMap::new()],
            diags: Vec::new(),
        };
        checker.check_func(f);
        diags.extend(checker.diags);
    }

    if diags.is_empty() {
        Ok(sigs)
    } else {
        Err(diags)
    }
}

struct FnChecker<'a> {
    file: String,
    sigs: &'a BTreeMap<String, FnSig>,
    ret_ty: Type,
    scopes: Vec<HashMap<String, Binding>>,
    diags: Vec<Diagnostic>,
}

impl<'a> FnChecker<'a> {
    fn err(&mut self, code: &'static str, msg: impl Into<String>, span: Span) {
        self.diags.push(Diagnostic::new(code, msg, &self.file, span));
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
            let (mutable, borrow_mode) = match p.mode {
                ParamMode::In => (false, Some(ParamMode::In)),
                ParamMode::InOut => (true, Some(ParamMode::InOut)),
                ParamMode::Sink => (true, None),
            };
            self.scopes[0].insert(
                p.name.clone(),
                Binding {
                    ty: p.ty,
                    mutable,
                    borrow_mode,
                    moved: false,
                },
            );
        }

        let always_returns = self.check_stmts(&func.body);
        if self.ret_ty != Type::Unit && !always_returns {
            self.err(
                "E0101",
                format!("function '{}' must return a value of type '{}'", func.name, self.ret_ty),
                func.span,
            );
        }
    }

    fn check_stmts(&mut self, stmts: &[Stmt]) -> bool {
        let mut guaranteed_return = false;
        for stmt in stmts {
            if self.check_stmt(stmt) {
                guaranteed_return = true;
            }
        }
        guaranteed_return
    }

    fn check_stmt(&mut self, stmt: &Stmt) -> bool {
        match stmt {
            Stmt::Let {
                name,
                mutable,
                ty,
                init,
                span,
            } => {
                let init_ty = self.check_expr(init, true);
                if let (Some(ann), Some(actual)) = (*ty, init_ty) {
                    if ann != actual {
                        self.err(
                            "E0101",
                            format!("type mismatch in binding '{}': expected '{}', got '{}'", name, ann, actual),
                            *span,
                        );
                    }
                }
                let final_ty = ty.or(init_ty).unwrap_or(Type::Int);
                if final_ty == Type::Unit {
                    self.err("E0101", format!("cannot bind unit value '()' to '{}'", name), *span);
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
                            ty: final_ty,
                            mutable: *mutable,
                            borrow_mode: None,
                            moved: false,
                        },
                    );
                }
                false
            }
            Stmt::Assign { name, value, span } => {
                let val_ty = self.check_expr(value, true);
                let target_info = self.lookup(name).cloned();
                match target_info {
                    None => self.err("E0102", format!("undefined variable '{}'", name), *span),
                    Some(b) => {
                        if !b.mutable {
                            self.err(
                                "E0205",
                                format!("cannot assign to immutable binding '{}'", name),
                                *span,
                            );
                        }
                        if let Some(vt) = val_ty {
                            if vt != b.ty {
                                self.err(
                                    "E0101",
                                    format!("cannot assign '{}' to '{}' of type '{}'", vt, name, b.ty),
                                    *span,
                                );
                            }
                        }
                        if let Some(bm) = self.lookup_mut(name) {
                            bm.moved = false;
                        }
                    }
                }
                false
            }
            Stmt::Return { value, span } => {
                match (self.ret_ty, value) {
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
                        if let Some(actual) = self.check_expr(expr, true) {
                            if actual != expected {
                                self.err(
                                    "E0101",
                                    format!("return type mismatch: expected '{}', got '{}'", expected, actual),
                                    *span,
                                );
                            }
                        }
                    }
                }
                true
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
                span,
            } => {
                if let Some(ct) = self.check_expr(cond, false) {
                    if ct != Type::Bool {
                        self.err(
                            "E0101",
                            format!("'if' condition must be 'bool', got '{}'", ct),
                            *span,
                        );
                    }
                }
                let before = self.scopes.clone();

                self.scopes.push(HashMap::new());
                let then_ret = self.check_stmts(then_body);
                self.scopes.pop();
                let after_then = self.scopes.clone();

                self.scopes = before;
                self.scopes.push(HashMap::new());
                let else_ret = self.check_stmts(else_body);
                self.scopes.pop();
                let after_else = self.scopes.clone();

                for (depth, scope) in self.scopes.iter_mut().enumerate() {
                    for (name, binding) in scope.iter_mut() {
                        let m_then = after_then[depth].get(name).map(|b| b.moved).unwrap_or(false);
                        let m_else = after_else[depth].get(name).map(|b| b.moved).unwrap_or(false);
                        binding.moved = match (then_ret, else_ret) {
                            (true, false) => m_else,
                            (false, true) => m_then,
                            _ => m_then || m_else,
                        };
                    }
                }
                then_ret && else_ret
            }
            Stmt::While { cond, body, span } => {
                if let Some(ct) = self.check_expr(cond, false) {
                    if ct != Type::Bool {
                        self.err(
                            "E0101",
                            format!("'while' condition must be 'bool', got '{}'", ct),
                            *span,
                        );
                    }
                }
                let before = self.scopes.clone();
                self.scopes.push(HashMap::new());
                let _ = self.check_stmts(body);
                self.scopes.pop();

                let mut moved_in_loop = Vec::new();
                for (depth, scope) in self.scopes.iter().enumerate() {
                    for (name, after_b) in scope {
                        let was_moved = before[depth].get(name).map(|b| b.moved).unwrap_or(false);
                        if !was_moved && after_b.moved {
                            moved_in_loop.push(name.clone());
                        }
                    }
                }
                for name in moved_in_loop {
                    self.err(
                        "E0201",
                        format!("value '{}' moved inside 'while' loop without re-initialization", name),
                        *span,
                    );
                }
                false
            }
            Stmt::ExprStmt { expr, .. } => {
                let _ = self.check_expr(expr, false);
                false
            }
        }
    }

    fn check_expr(&mut self, expr: &Expr, move_if_non_copy: bool) -> Option<Type> {
        match expr {
            Expr::IntLit(_) => Some(Type::Int),
            Expr::BoolLit(_) => Some(Type::Bool),
            Expr::Ident(name, span) => {
                let binding = self.lookup(name).cloned();
                match binding {
                    None => {
                        self.err("E0102", format!("undefined variable '{}'", name), *span);
                        None
                    }
                    Some(b) => {
                        if b.moved {
                            self.err("E0201", format!("use of moved value '{}'", name), *span);
                            return Some(b.ty);
                        }
                        if move_if_non_copy && !b.ty.is_copy() {
                            if b.borrow_mode.is_some() {
                                self.err(
                                    "E0203",
                                    format!("cannot move out of borrowed parameter '{}'", name),
                                    *span,
                                );
                            } else if let Some(bm) = self.lookup_mut(name) {
                                bm.moved = true;
                            }
                        }
                        Some(b.ty)
                    }
                }
            }
            Expr::Unary { op, expr, span } => {
                let ty = self.check_expr(expr, false)?;
                match (op, ty) {
                    (UnaryOp::Neg, Type::Int) => Some(Type::Int),
                    (UnaryOp::Not, Type::Bool) => Some(Type::Bool),
                    _ => {
                        self.err("E0101", format!("invalid unary operand type '{}'", ty), *span);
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
                let lt = self.check_expr(left, false)?;
                let rt = self.check_expr(right, false)?;
                match op {
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                        if lt == Type::Int && rt == Type::Int {
                            Some(Type::Int)
                        } else {
                            self.err(
                                "E0101",
                                format!("arithmetic operator requires 'int', got '{}' and '{}'", lt, rt),
                                *span,
                            );
                            None
                        }
                    }
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        if lt == Type::Int && rt == Type::Int {
                            Some(Type::Bool)
                        } else {
                            self.err(
                                "E0101",
                                format!("comparison operator requires 'int', got '{}' and '{}'", lt, rt),
                                *span,
                            );
                            None
                        }
                    }
                    BinOp::And | BinOp::Or => {
                        if lt == Type::Bool && rt == Type::Bool {
                            Some(Type::Bool)
                        } else {
                            self.err(
                                "E0101",
                                format!("logical operator requires 'bool', got '{}' and '{}'", lt, rt),
                                *span,
                            );
                            None
                        }
                    }
                    BinOp::Eq | BinOp::Ne => {
                        if lt == rt && lt.is_copy() && lt != Type::Unit {
                            Some(Type::Bool)
                        } else {
                            self.err(
                                "E0101",
                                format!("equality requires matching scalar types, got '{}' and '{}'", lt, rt),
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
                if args.len() != sig.params.len() {
                    self.err(
                        "E0101",
                        format!(
                            "function '{}' expects {} argument(s), got {}",
                            callee,
                            sig.params.len(),
                            args.len()
                        ),
                        *span,
                    );
                    return Some(sig.ret);
                }

                // Law of Exclusivity check across call arguments.
                let mut seen: HashMap<String, Vec<(ArgMode, Span)>> = HashMap::new();
                for arg in args {
                    if let Expr::Ident(name, _) = &arg.expr {
                        seen.entry(name.clone()).or_default().push((arg.mode, arg.span));
                    }
                }
                for (name, uses) in &seen {
                    if uses.len() > 1 {
                        let has_exclusive = uses
                            .iter()
                            .any(|(m, _)| matches!(m, ArgMode::InOut | ArgMode::Move));
                        if has_exclusive {
                            let conflict_span = uses[1].1;
                            self.err(
                                "E0202",
                                format!(
                                    "exclusivity violation: '{}' is borrowed mutably or moved while also accessed in the same call",
                                    name
                                ),
                                conflict_span,
                            );
                        }
                    }
                }

                let mut to_move: Vec<(String, Span)> = Vec::new();
                for (arg, (param_mode, param_ty)) in args.iter().zip(sig.params.iter()) {
                    match param_mode {
                        ParamMode::In => {
                            if arg.mode != ArgMode::In {
                                self.err(
                                    "E0206",
                                    format!(
                                        "parameter expects default 'in' borrow without 'inout' or 'move' marker"
                                    ),
                                    arg.span,
                                );
                            }
                            if let Some(actual) = self.check_expr(&arg.expr, false) {
                                if actual != *param_ty {
                                    self.err(
                                        "E0101",
                                        format!("argument type mismatch: expected '{}', got '{}'", param_ty, actual),
                                        arg.span,
                                    );
                                }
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
                            match &arg.expr {
                                Expr::Ident(name, ident_span) => {
                                    let binding = self.lookup(name).cloned();
                                    match binding {
                                        None => self.err(
                                            "E0102",
                                            format!("undefined variable '{}'", name),
                                            *ident_span,
                                        ),
                                        Some(b) => {
                                            if b.moved {
                                                self.err(
                                                    "E0201",
                                                    format!("use of moved value '{}'", name),
                                                    *ident_span,
                                                );
                                            }
                                            if !b.mutable {
                                                self.err(
                                                    "E0205",
                                                    format!(
                                                        "cannot pass immutable binding '{}' as 'inout'",
                                                        name
                                                    ),
                                                    *ident_span,
                                                );
                                            }
                                            if b.ty != *param_ty {
                                                self.err(
                                                    "E0101",
                                                    format!(
                                                        "argument type mismatch: expected '{}', got '{}'",
                                                        param_ty, b.ty
                                                    ),
                                                    arg.span,
                                                );
                                            }
                                        }
                                    }
                                }
                                _ => {
                                    self.err(
                                        "E0206",
                                        "'inout' argument must be a mutable variable",
                                        arg.span,
                                    );
                                }
                            }
                        }
                        ParamMode::Sink => {
                            if !param_ty.is_copy() {
                                if let Expr::Ident(name, ident_span) = &arg.expr {
                                    if arg.mode != ArgMode::Move {
                                        self.err(
                                            "E0206",
                                            format!(
                                                "passing owned '{}' to 'sink' parameter requires explicit 'move {}'",
                                                param_ty, name
                                            ),
                                            arg.span,
                                        );
                                    }
                                    let binding = self.lookup(name).cloned();
                                    match binding {
                                        None => self.err(
                                            "E0102",
                                            format!("undefined variable '{}'", name),
                                            *ident_span,
                                        ),
                                        Some(b) => {
                                            if b.moved {
                                                self.err(
                                                    "E0201",
                                                    format!("use of moved value '{}'", name),
                                                    *ident_span,
                                                );
                                            } else if b.borrow_mode.is_some() {
                                                self.err(
                                                    "E0203",
                                                    format!(
                                                        "cannot move out of borrowed parameter '{}'",
                                                        name
                                                    ),
                                                    *ident_span,
                                                );
                                            } else {
                                                to_move.push((name.clone(), *ident_span));
                                            }
                                            if b.ty != *param_ty {
                                                self.err(
                                                    "E0101",
                                                    format!(
                                                        "argument type mismatch: expected '{}', got '{}'",
                                                        param_ty, b.ty
                                                    ),
                                                    arg.span,
                                                );
                                            }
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
                                    if let Some(actual) = self.check_expr(&arg.expr, true) {
                                        if actual != *param_ty {
                                            self.err(
                                                "E0101",
                                                format!(
                                                    "argument type mismatch: expected '{}', got '{}'",
                                                    param_ty, actual
                                                ),
                                                arg.span,
                                            );
                                        }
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
                                if let Some(actual) = self.check_expr(&arg.expr, false) {
                                    if actual != *param_ty {
                                        self.err(
                                            "E0101",
                                            format!(
                                                "argument type mismatch: expected '{}', got '{}'",
                                                param_ty, actual
                                            ),
                                            arg.span,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }

                for (name, _) in to_move {
                    if let Some(b) = self.lookup_mut(&name) {
                        b.moved = true;
                    }
                }

                Some(sig.ret)
            }
        }
    }
}

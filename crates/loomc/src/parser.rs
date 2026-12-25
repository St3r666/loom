use crate::ast::{
    ArgMode, BinOp, CallArg, Diagnostic, Expr, Func, Param, ParamMode, Program, Span, Stmt, Type,
    UnaryOp,
};
use crate::lexer::{Token, TokenKind};

const MAX_DEPTH: usize = 64;

pub fn parse(tokens: &[Token], file: &str) -> Result<Program, Vec<Diagnostic>> {
    let mut parser = Parser {
        tokens,
        pos: 0,
        file: file.to_string(),
        depth: 0,
        diags: Vec::new(),
    };
    let program = parser.parse_program();
    if parser.diags.is_empty() {
        Ok(program)
    } else {
        Err(parser.diags)
    }
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    file: String,
    depth: usize,
    diags: Vec<Diagnostic>,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("eof token"))
    }

    fn peek_next(&self) -> Option<&Token> {
        self.tokens.get(self.pos + 1)
    }

    fn advance(&mut self) -> &'a Token {
        let idx = self.pos;
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        self.tokens
            .get(idx)
            .unwrap_or_else(|| self.tokens.last().expect("eof token"))
    }

    fn eat_semicolons(&mut self) {
        while matches!(self.peek().kind, TokenKind::Semicolon) {
            self.advance();
        }
    }

    fn err(&mut self, code: &'static str, msg: impl Into<String>, span: Span) {
        self.diags.push(Diagnostic::new(code, msg, &self.file, span));
    }

    fn enter_depth(&mut self, span: Span) -> bool {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.err("E0002", "maximum syntax nesting depth exceeded", span);
            return false;
        }
        true
    }

    fn leave_depth(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn expect(&mut self, expected: TokenKind, label: &str) -> bool {
        if self.peek().kind == expected {
            self.advance();
            true
        } else {
            let span = self.peek().span;
            self.err("E0002", format!("expected {}", label), span);
            false
        }
    }

    fn parse_program(&mut self) -> Program {
        let mut functions = Vec::new();
        while !matches!(self.peek().kind, TokenKind::Eof) {
            self.eat_semicolons();
            if matches!(self.peek().kind, TokenKind::Eof) {
                break;
            }
            match &self.peek().kind {
                TokenKind::Fn => {
                    if let Some(func) = self.parse_func() {
                        functions.push(func);
                    } else {
                        self.sync_top_level();
                    }
                }
                TokenKind::FutureKw(kw) => {
                    let kw = kw.clone();
                    let span = self.peek().span;
                    self.err(
                        "E0501",
                        format!("construct '{}' is planned for a later milestone (not yet implemented in M0)", kw),
                        span,
                    );
                    self.advance();
                    self.sync_top_level();
                }
                _ => {
                    let span = self.peek().span;
                    self.err("E0002", "expected top-level 'fn' declaration", span);
                    self.advance();
                    self.sync_top_level();
                }
            }
        }
        Program { functions }
    }

    fn sync_top_level(&mut self) {
        while !matches!(self.peek().kind, TokenKind::Eof | TokenKind::Fn | TokenKind::FutureKw(_)) {
            self.advance();
        }
    }

    fn parse_func(&mut self) -> Option<Func> {
        let span = self.peek().span;
        self.expect(TokenKind::Fn, "'fn'");
        let name = match &self.peek().kind {
            TokenKind::Ident(s) => {
                let s = s.clone();
                self.advance();
                s
            }
            _ => {
                let s = self.peek().span;
                self.err("E0002", "expected function name", s);
                return None;
            }
        };
        if !self.expect(TokenKind::LParen, "'('") {
            return None;
        }
        let mut params = Vec::new();
        if !matches!(self.peek().kind, TokenKind::RParen) {
            loop {
                let p_span = self.peek().span;
                let p_name = match &self.peek().kind {
                    TokenKind::Ident(s) => {
                        let s = s.clone();
                        self.advance();
                        s
                    }
                    _ => {
                        self.err("E0002", "expected parameter name", p_span);
                        return None;
                    }
                };
                if !self.expect(TokenKind::Colon, "':'") {
                    return None;
                }
                let mode = match self.peek().kind {
                    TokenKind::In => {
                        self.advance();
                        ParamMode::In
                    }
                    TokenKind::InOut => {
                        self.advance();
                        ParamMode::InOut
                    }
                    TokenKind::Sink => {
                        self.advance();
                        ParamMode::Sink
                    }
                    _ => ParamMode::In,
                };
                let ty = self.parse_type()?;
                params.push(Param {
                    name: p_name,
                    mode,
                    ty,
                    span: p_span,
                });
                if matches!(self.peek().kind, TokenKind::Comma) {
                    self.advance();
                    if matches!(self.peek().kind, TokenKind::RParen) {
                        break;
                    }
                } else {
                    break;
                }
            }
        }
        if !self.expect(TokenKind::RParen, "')'") {
            return None;
        }
        let ret = if matches!(self.peek().kind, TokenKind::Arrow) {
            self.advance();
            self.parse_type()?
        } else {
            Type::Unit
        };
        let body = self.parse_block()?;
        Some(Func {
            name,
            params,
            ret,
            body,
            span,
        })
    }

    fn parse_type(&mut self) -> Option<Type> {
        let span = self.peek().span;
        match &self.peek().kind {
            TokenKind::TyInt => {
                self.advance();
                Some(Type::Int)
            }
            TokenKind::TyBool => {
                self.advance();
                Some(Type::Bool)
            }
            TokenKind::TyBoxInt => {
                self.advance();
                Some(Type::BoxInt)
            }
            TokenKind::LParen => {
                self.advance();
                if self.expect(TokenKind::RParen, "')' for unit type '()'") {
                    Some(Type::Unit)
                } else {
                    None
                }
            }
            TokenKind::FutureKw(kw) => {
                let kw = kw.clone();
                self.err("E0501", format!("type '{}' is not yet implemented in M0", kw), span);
                self.advance();
                None
            }
            _ => {
                self.err("E0002", "expected type ('int', 'bool', 'BoxInt', or '()')", span);
                None
            }
        }
    }

    fn parse_block(&mut self) -> Option<Vec<Stmt>> {
        let span = self.peek().span;
        if !self.enter_depth(span) {
            return None;
        }
        if !self.expect(TokenKind::LBrace, "'{'") {
            self.leave_depth();
            return None;
        }
        let mut stmts = Vec::new();
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            self.eat_semicolons();
            if matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
                break;
            }
            if let Some(stmt) = self.parse_stmt() {
                stmts.push(stmt);
            } else {
                while !matches!(
                    self.peek().kind,
                    TokenKind::Semicolon | TokenKind::RBrace | TokenKind::Eof
                ) {
                    self.advance();
                }
                self.eat_semicolons();
            }
        }
        let ok = self.expect(TokenKind::RBrace, "'}'");
        self.leave_depth();
        if ok { Some(stmts) } else { None }
    }

    fn parse_stmt(&mut self) -> Option<Stmt> {
        let span = self.peek().span;
        match &self.peek().kind {
            TokenKind::Let | TokenKind::Var => {
                let mutable = matches!(self.peek().kind, TokenKind::Var);
                self.advance();
                let name = match &self.peek().kind {
                    TokenKind::Ident(s) => {
                        let s = s.clone();
                        self.advance();
                        s
                    }
                    _ => {
                        let s = self.peek().span;
                        self.err("E0002", "expected variable name", s);
                        return None;
                    }
                };
                let ty = if matches!(self.peek().kind, TokenKind::Colon) {
                    self.advance();
                    Some(self.parse_type()?)
                } else {
                    None
                };
                if !self.expect(TokenKind::Eq, "'='") {
                    return None;
                }
                let init = self.parse_expr()?;
                self.eat_semicolons();
                Some(Stmt::Let {
                    name,
                    mutable,
                    ty,
                    init,
                    span,
                })
            }
            TokenKind::Return => {
                self.advance();
                let value = if matches!(
                    self.peek().kind,
                    TokenKind::Semicolon | TokenKind::RBrace | TokenKind::Eof
                ) {
                    None
                } else {
                    Some(self.parse_expr()?)
                };
                self.eat_semicolons();
                Some(Stmt::Return { value, span })
            }
            TokenKind::If => {
                self.advance();
                let cond = self.parse_expr()?;
                let then_body = self.parse_block()?;
                let else_body = if matches!(self.peek().kind, TokenKind::Else) {
                    self.advance();
                    if matches!(self.peek().kind, TokenKind::If) {
                        vec![self.parse_stmt()?]
                    } else {
                        self.parse_block()?
                    }
                } else {
                    Vec::new()
                };
                Some(Stmt::If {
                    cond,
                    then_body,
                    else_body,
                    span,
                })
            }
            TokenKind::While => {
                self.advance();
                let cond = self.parse_expr()?;
                let body = self.parse_block()?;
                Some(Stmt::While { cond, body, span })
            }
            TokenKind::FutureKw(kw) => {
                let kw = kw.clone();
                self.err(
                    "E0501",
                    format!("construct '{}' is planned for a later milestone (not yet implemented in M0)", kw),
                    span,
                );
                self.advance();
                None
            }
            TokenKind::Ident(name) => {
                if matches!(self.peek_next().map(|t| &t.kind), Some(TokenKind::Eq)) {
                    let name = name.clone();
                    self.advance();
                    self.advance();
                    let value = self.parse_expr()?;
                    self.eat_semicolons();
                    Some(Stmt::Assign { name, value, span })
                } else {
                    let expr = self.parse_expr()?;
                    self.eat_semicolons();
                    Some(Stmt::ExprStmt { expr, _span: span })
                }
            }
            _ => {
                let expr = self.parse_expr()?;
                self.eat_semicolons();
                Some(Stmt::ExprStmt { expr, _span: span })
            }
        }
    }

    fn parse_expr(&mut self) -> Option<Expr> {
        self.parse_prec(1)
    }

    fn binop_prec(kind: &TokenKind) -> Option<(u8, BinOp)> {
        match kind {
            TokenKind::PipePipe => Some((1, BinOp::Or)),
            TokenKind::AmpAmp => Some((2, BinOp::And)),
            TokenKind::EqEq => Some((3, BinOp::Eq)),
            TokenKind::BangEq => Some((3, BinOp::Ne)),
            TokenKind::Lt => Some((4, BinOp::Lt)),
            TokenKind::LtEq => Some((4, BinOp::Le)),
            TokenKind::Gt => Some((4, BinOp::Gt)),
            TokenKind::GtEq => Some((4, BinOp::Ge)),
            TokenKind::Plus => Some((5, BinOp::Add)),
            TokenKind::Minus => Some((5, BinOp::Sub)),
            TokenKind::Star => Some((6, BinOp::Mul)),
            TokenKind::Slash => Some((6, BinOp::Div)),
            TokenKind::Percent => Some((6, BinOp::Mod)),
            _ => None,
        }
    }

    fn parse_prec(&mut self, min_prec: u8) -> Option<Expr> {
        let span = self.peek().span;
        if !self.enter_depth(span) {
            return None;
        }
        let mut left = match self.parse_unary() {
            Some(e) => e,
            None => {
                self.leave_depth();
                return None;
            }
        };
        while let Some((prec, op)) = Self::binop_prec(&self.peek().kind) {
            if prec < min_prec {
                break;
            }
            let op_span = self.peek().span;
            self.advance();
            let right = match self.parse_prec(prec + 1) {
                Some(r) => r,
                None => {
                    self.leave_depth();
                    return None;
                }
            };
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
                span: op_span,
            };
        }
        self.leave_depth();
        Some(left)
    }

    fn parse_unary(&mut self) -> Option<Expr> {
        let span = self.peek().span;
        match self.peek().kind {
            TokenKind::Minus => {
                self.advance();
                let expr = self.parse_unary()?;
                Some(Expr::Unary {
                    op: UnaryOp::Neg,
                    expr: Box::new(expr),
                    span,
                })
            }
            TokenKind::Bang => {
                self.advance();
                let expr = self.parse_unary()?;
                Some(Expr::Unary {
                    op: UnaryOp::Not,
                    expr: Box::new(expr),
                    span,
                })
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Option<Expr> {
        let span = self.peek().span;
        match self.peek().kind.clone() {
            TokenKind::IntLit(v) => {
                self.advance();
                Some(Expr::IntLit(v))
            }
            TokenKind::True => {
                self.advance();
                Some(Expr::BoolLit(true))
            }
            TokenKind::False => {
                self.advance();
                Some(Expr::BoolLit(false))
            }
            TokenKind::Ident(name) => {
                self.advance();
                if matches!(self.peek().kind, TokenKind::LParen) {
                    self.advance();
                    let mut args = Vec::new();
                    if !matches!(self.peek().kind, TokenKind::RParen) {
                        loop {
                            let arg_span = self.peek().span;
                            let mode = match self.peek().kind {
                                TokenKind::InOut => {
                                    self.advance();
                                    ArgMode::InOut
                                }
                                TokenKind::Move => {
                                    self.advance();
                                    ArgMode::Move
                                }
                                _ => ArgMode::In,
                            };
                            let expr = self.parse_expr()?;
                            args.push(CallArg {
                                mode,
                                expr,
                                span: arg_span,
                            });
                            if matches!(self.peek().kind, TokenKind::Comma) {
                                self.advance();
                                if matches!(self.peek().kind, TokenKind::RParen) {
                                    break;
                                }
                            } else {
                                break;
                            }
                        }
                    }
                    if !self.expect(TokenKind::RParen, "')'") {
                        return None;
                    }
                    Some(Expr::Call {
                        callee: name,
                        args,
                        span,
                    })
                } else {
                    Some(Expr::Ident(name, span))
                }
            }
            TokenKind::LParen => {
                self.advance();
                let expr = self.parse_expr()?;
                if !self.expect(TokenKind::RParen, "')'") {
                    return None;
                }
                Some(expr)
            }
            TokenKind::FutureKw(kw) => {
                self.err(
                    "E0501",
                    format!("construct '{}' is planned for a later milestone (not yet implemented in M0)", kw),
                    span,
                );
                self.advance();
                None
            }
            _ => {
                self.err("E0002", "expected expression", span);
                None
            }
        }
    }
}

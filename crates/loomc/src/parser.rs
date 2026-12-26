use crate::ast::{
    ArgMode, Arm, BinOp, CallArg, Diagnostic, Expr, ExternDecl, FieldDecl, Func, ImportDecl,
    MethodDecl, ModuleMeta, Param, ParamMode, Program, Receive, Span, Stmt, StructDecl, Type,
    UnaryOp, Variant,
};
use crate::lexer::{Token, TokenKind};

const MAX_DEPTH: usize = 64;

#[allow(dead_code)]
pub fn parse(tokens: &[Token], file: &str) -> Result<Program, Vec<Diagnostic>> {
    let program = parse_raw(tokens, file)?;
    crate::specialize::lower(program, file)
}

#[allow(dead_code)]
pub fn parse_raw(tokens: &[Token], file: &str) -> Result<Program, Vec<Diagnostic>> {
    parse_raw_module(tokens, file, 0)
}

pub fn parse_raw_module(
    tokens: &[Token],
    file: &str,
    module: usize,
) -> Result<Program, Vec<Diagnostic>> {
    let mut parser = Parser {
        scope: None,
        tokens,
        pos: 0,
        applications: Default::default(),
        import_names: Default::default(),
        module,
        file: file.to_string(),
        depth: 0,
        diags: Vec::new(),
        allow_struct_lit: true,
        loop_depth: 0,
        defer_depth: 0,
    };
    let program = parser.parse_program();
    if parser.diags.is_empty() {
        Ok(program)
    } else {
        Err(parser.diags)
    }
}

struct Parser<'a> {
    scope: Option<(String, usize)>,
    tokens: &'a [Token],
    pos: usize,
    applications: std::collections::BTreeMap<String, (String, Vec<Type>, Span)>,
    import_names: std::collections::BTreeSet<String>,
    module: usize,
    file: String,
    depth: usize,
    diags: Vec<Diagnostic>,
    allow_struct_lit: bool,
    loop_depth: usize,
    defer_depth: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("eof token"))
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
        self.diags
            .push(Diagnostic::new(code, msg, &self.file, span));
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
        let mut interfaces = std::collections::BTreeSet::new();
        let mut functions = Vec::new();
        let mut structs = Vec::new();
        let mut methods = Vec::new();
        let mut externs = Vec::new();
        let mut imports = Vec::new();
        let mut saw_item = false;
        while !matches!(self.peek().kind, TokenKind::Eof) {
            self.eat_semicolons();
            if matches!(self.peek().kind, TokenKind::Eof) {
                break;
            }
            // `test "name" { ... }` blocks are handled by `loomc test`; when a
            // module containing tests is compiled normally, skip them.
            if matches!(&self.peek().kind, TokenKind::Ident(s) if s == "test") {
                let test_span = self.advance().span;
                if !matches!(self.peek().kind, TokenKind::StringLit(_)) {
                    self.err("E0002", "expected test name string after 'test'", test_span);
                    self.sync_top_level();
                    continue;
                }
                self.advance();
                if !matches!(self.peek().kind, TokenKind::LBrace) {
                    let sp = self.peek().span;
                    self.err("E0002", "expected '{' to start test block", sp);
                    self.sync_top_level();
                    continue;
                }
                self.advance();
                let mut depth = 1usize;
                while depth > 0 && !matches!(self.peek().kind, TokenKind::Eof) {
                    match self.peek().kind {
                        TokenKind::LBrace => depth += 1,
                        TokenKind::RBrace => depth -= 1,
                        _ => {}
                    }
                    self.advance();
                }
                if depth > 0 {
                    self.err("E0002", "unterminated test block", test_span);
                }
                continue;
            }
            if matches!(self.peek().kind, TokenKind::Import) {
                let kw_span = self.advance().span;
                if saw_item {
                    self.err(
                        "E0002",
                        "import declarations must appear before other top-level items",
                        kw_span,
                    );
                }
                let path_span = self.peek().span;
                let path = match self.peek().kind.clone() {
                    TokenKind::StringLit(p) => {
                        self.advance();
                        p
                    }
                    _ => {
                        self.err("E0002", "expected module path string after 'import'", path_span);
                        self.sync_top_level();
                        continue;
                    }
                };
                if let Some(last) = path.rsplit('/').next() {
                    if !last.is_empty() {
                        self.import_names.insert(last.to_string());
                    }
                }
                imports.push(ImportDecl {
                    path,
                    span: path_span,
                });
                self.eat_semicolons();
                continue;
            }
            saw_item = true;
            let is_pub = matches!(self.peek().kind, TokenKind::Pub);
            if is_pub {
                let decl_span = self.advance().span;
                if matches!(self.peek().kind, TokenKind::Impl) {
                    self.err("E0002", "'pub' is not allowed on 'impl' blocks", decl_span);
                    self.advance();
                    self.sync_top_level();
                    continue;
                }
            }
            match &self.peek().kind {
                TokenKind::Fn => {
                    if let Some(func) = self.parse_func_decl(None, false, is_pub) {
                        functions.push(func);
                    } else {
                        self.sync_top_level();
                    }
                }
                TokenKind::Enum => {
                    if let Some(decl) = self.parse_enum(is_pub) {
                        structs.push(decl);
                    } else {
                        self.sync_top_level();
                    }
                }
                TokenKind::Struct => {
                    if let Some(decl) = self.parse_struct_decl(is_pub) {
                        structs.push(decl);
                    } else {
                        self.sync_top_level();
                    }
                }
                TokenKind::Impl => {
                    self.parse_impl_decl(&mut methods, None, false);
                }
                TokenKind::Interface => {
                    self.parse_impl_decl(
                        &mut methods,
                        Some((&mut interfaces, &mut structs)),
                        is_pub,
                    );
                }
                TokenKind::Extern => {
                    if self.parse_extern_block(&mut externs, is_pub).is_none() {
                        self.sync_top_level();
                    }
                }
                _ => {
                    let span = self.peek().span;
                    self.err(
                        "E0002",
                        "expected top-level declaration ('fn', 'struct', 'enum', 'impl', 'interface', or 'extern')",
                        span,
                    );
                    self.advance();
                    self.sync_top_level();
                }
            }
        }
        Program {
            channels: Default::default(),
            natives: Default::default(),
            interfaces,
            obligations: vec![],
            imports,
            modules: vec![ModuleMeta {
                id: self.module,
                canonical: "<root>".to_string(),
                file: self.file.clone(),
                is_root: true,
            }],
            hash_width: 12,
            applications: std::mem::take(&mut self.applications),
            externs,
            functions,
            structs,
            methods,
            desktop_use: None,
        }
    }

    fn parse_qualified_ident(&mut self, msg: &str) -> Option<String> {
        let name = self.parse_ident(msg)?;
        if self.import_names.contains(&name) && matches!(self.peek().kind, TokenKind::Dot) {
            self.advance();
            let sym = self.parse_ident("expected item name after '.'")?;
            Some(format!("@mod:{}.{}", name, sym))
        } else {
            Some(name)
        }
    }

    fn parse_extern_block(
        &mut self,
        externs: &mut Vec<ExternDecl>,
        block_pub: bool,
    ) -> Option<()> {
        let span = self.advance().span;
        let abi = match self.peek().kind.clone() {
            TokenKind::StringLit(s) => {
                self.advance();
                s
            }
            _ => {
                let s = self.peek().span;
                self.err("E0002", "expected ABI string after 'extern'", s);
                return None;
            }
        };
        if abi != "C" {
            self.err(
                "E0002",
                format!("unsupported extern ABI \"{}\"; only \"C\" is supported", abi),
                span,
            );
        }
        if !matches!(self.peek().kind, TokenKind::LBrace) {
            // Single extern declaration form: `extern "C" fn name(...) -> T`.
            let mut decl_pub = block_pub;
            if matches!(self.peek().kind, TokenKind::Pub) {
                self.advance();
                decl_pub = true;
            }
            if matches!(self.peek().kind, TokenKind::Fn) {
                self.parse_extern_decl(externs, decl_pub)?;
                self.eat_semicolons();
                return Some(());
            }
            let s = self.peek().span;
            self.err("E0002", "'{' after extern ABI", s);
            return None;
        }
        self.advance();
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            self.eat_semicolons();
            if matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
                break;
            }
            let mut decl_pub = block_pub;
            if matches!(self.peek().kind, TokenKind::Pub) {
                self.advance();
                decl_pub = true;
            }
            if !matches!(self.peek().kind, TokenKind::Fn) {
                let s = self.peek().span;
                self.err("E0002", "expected 'fn' in extern \"C\" block", s);
                self.advance();
                continue;
            }
            self.parse_extern_decl(externs, decl_pub)?;
            self.eat_semicolons();
        }
        self.expect(TokenKind::RBrace, "'}' to close extern block");
        Some(())
    }

    fn parse_extern_decl(
        &mut self,
        externs: &mut Vec<ExternDecl>,
        is_pub: bool,
    ) -> Option<()> {
        let fspan = self.peek().span;
        self.advance();
        let name = self.parse_ident("expected extern function name")?;
        if !self.expect(TokenKind::LParen, "'('") {
            return None;
        }
        let mut params = Vec::new();
        if !matches!(self.peek().kind, TokenKind::RParen) {
            loop {
                let p_span = self.peek().span;
                let p_name = self.parse_ident("expected parameter name")?;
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
        externs.push(ExternDecl {
            name,
            params,
            ret,
            span: fspan,
            is_pub,
            module: self.module,
            file: self.file.clone(),
        });
        Some(())
    }

    fn sync_top_level(&mut self) {
        while !matches!(
            self.peek().kind,
            TokenKind::Eof
                | TokenKind::Fn
                | TokenKind::Enum
                | TokenKind::Struct
                | TokenKind::Impl
                | TokenKind::Interface
                | TokenKind::Extern
                | TokenKind::Import
                | TokenKind::Pub
        ) {
            self.advance();
        }
    }

    fn parse_struct_decl(&mut self, is_pub: bool) -> Option<StructDecl> {
        let span = self.peek().span;
        self.expect(TokenKind::Struct, "'struct'");
        let name = self.parse_ident("expected struct name")?;
        let generics = self.generics()?;
        if !self.expect(TokenKind::LBrace, "'{'") {
            return None;
        }
        let mut fields = Vec::new();
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            self.eat_semicolons();
            if matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
                break;
            }
            let f_span = self.peek().span;
            let fname = self.parse_ident("expected field name")?;
            if !self.expect(TokenKind::Colon, "':'") {
                return None;
            }
            let fty = self.parse_type()?;
            fields.push(FieldDecl {
                name: fname,
                ty: fty,
                span: f_span,
            });
            if matches!(self.peek().kind, TokenKind::Comma | TokenKind::Semicolon) {
                self.advance();
            } else if !matches!(self.peek().kind, TokenKind::RBrace) {
                let s = self.peek().span;
                self.err("E0002", "expected ',' or '}' after struct field", s);
                return None;
            }
        }
        self.expect(TokenKind::RBrace, "'}'");
        Some(StructDecl {
            name,
            fields,
            span,
            generics,
            variants: vec![],
            builtin: None,
            is_pub,
            module: self.module,
            file: self.file.clone(),
        })
    }

    fn parse_impl_decl(
        &mut self,
        methods: &mut Vec<MethodDecl>,
        declaration: Option<(
            &mut std::collections::BTreeSet<String>,
            &mut Vec<StructDecl>,
        )>,
        interface_pub: bool,
    ) {
        let signature = declaration.is_some();
        let span = self.advance().span;
        let Some(generics) = self.generics() else {
            return;
        };
        let struct_name = match self.parse_qualified_ident("expected struct name after 'impl'") {
            Some(s) => s,
            None => {
                self.sync_impl();
                return;
            }
        };
        if let Some((names, structs)) = declaration {
            if !generics.is_empty() {
                self.err("E0101", "interfaces cannot be generic", span);
            }
            names.insert(struct_name.clone());
            structs.push(StructDecl {
                name: struct_name.clone(),
                fields: vec![],
                variants: vec![],
                generics: vec![],
                span,
                builtin: None,
                is_pub: interface_pub,
                module: self.module,
                file: self.file.clone(),
            });
        }
        let Some(struct_name) = self.application(struct_name) else {
            return;
        };
        if !self.expect(TokenKind::LBrace, "'{'") {
            self.sync_impl();
            return;
        }
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            self.eat_semicolons();
            if matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
                break;
            }
            let mut method_pub = false;
            if matches!(self.peek().kind, TokenKind::Pub) {
                self.advance();
                method_pub = true;
            }
            if matches!(self.peek().kind, TokenKind::Fn) {
                let mspan = self.peek().span;
                let effective_pub = method_pub || (signature && interface_pub);
                if let Some(mut func) = self.parse_func_decl(Some(&struct_name), signature, effective_pub) {
                    if !func.generics.is_empty() {
                        self.err("E0101", "put method type parameters on impl", mspan);
                    }
                    func.generics = generics.clone();
                    methods.push(MethodDecl {
                        signature,
                        struct_name: struct_name.clone(),
                        func,
                        span: mspan,
                    });
                } else {
                    self.sync_impl();
                }
            } else {
                let s = self.peek().span;
                self.err("E0002", "expected method 'fn' inside 'impl' block", s);
                self.advance();
                self.sync_impl();
            }
        }
        self.expect(TokenKind::RBrace, "'}'");
    }

    fn sync_impl(&mut self) {
        while !matches!(
            self.peek().kind,
            TokenKind::Eof | TokenKind::Fn | TokenKind::RBrace
        ) {
            self.advance();
        }
    }

    fn parse_ident(&mut self, msg: &str) -> Option<String> {
        match self.peek().kind.clone() {
            TokenKind::Ident(s) => {
                self.advance();
                Some(s)
            }
            _ => {
                let s = self.peek().span;
                self.err("E0002", msg, s);
                None
            }
        }
    }

    fn parse_func_decl(
        &mut self,
        method_owner: Option<&str>,
        signature: bool,
        is_pub: bool,
    ) -> Option<Func> {
        let span = self.peek().span;
        self.expect(TokenKind::Fn, "'fn'");
        let name = self.parse_ident("expected function name")?;
        let mut bounds = vec![];
        let generics = self.generic_params(Some(&mut bounds))?;
        if !self.expect(TokenKind::LParen, "'('") {
            return None;
        }
        let mut params = Vec::new();
        if let Some(owner) = method_owner {
            let p_span = self.peek().span;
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
            if matches!(self.peek().kind, TokenKind::SelfKw) {
                self.advance();
                params.push(Param {
                    name: "self".to_string(),
                    mode,
                    ty: Type::Struct(owner.to_string()),
                    span: p_span,
                });
            } else {
                let s = self.peek().span;
                self.err("E0002", "method must start with a 'self' parameter", s);
                return None;
            }
            if matches!(self.peek().kind, TokenKind::Comma) {
                self.advance();
            } else if !matches!(self.peek().kind, TokenKind::RParen) {
                let s = self.peek().span;
                self.err("E0002", "expected ',' or ')' after 'self' parameter", s);
                return None;
            }
        }
        if !matches!(self.peek().kind, TokenKind::RParen) {
            loop {
                let p_span = self.peek().span;
                let p_name = self.parse_ident("expected parameter name")?;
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
        let saved_loop = self.loop_depth;
        let saved_defer = self.defer_depth;
        self.loop_depth = 0;
        self.defer_depth = 0;
        let body_res = if signature {
            Some(vec![])
        } else {
            self.parse_block()
        };
        self.loop_depth = saved_loop;
        self.defer_depth = saved_defer;
        let body = body_res?;
        Some(Func {
            bounds,
            generics,
            name,
            params,
            ret,
            body,
            span,
            is_pub,
            module: self.module,
            file: self.file.clone(),
        })
    }

    fn parse_type(&mut self) -> Option<Type> {
        if !self.enter_depth(self.peek().span) {
            return None;
        }
        let result = self.parse_type_inner();
        self.leave_depth();
        result
    }

    fn parse_type_inner(&mut self) -> Option<Type> {
        let span = self.peek().span;
        match self.peek().kind.clone() {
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
            TokenKind::TyString => {
                self.advance();
                Some(Type::String)
            }
            TokenKind::TyF64 => {
                self.advance();
                Some(Type::F64)
            }
            TokenKind::TyRawPtr => {
                self.advance();
                Some(Type::RawPtr)
            }
            TokenKind::TyBytes => {
                self.advance();
                Some(Type::Bytes)
            }
            TokenKind::TyVec => {
                self.advance();
                if !self.expect(TokenKind::LBracket, "'[' after 'Vec'") {
                    return None;
                }
                let inner = self.parse_type()?;
                if !self.expect(TokenKind::RBracket, "']'") {
                    return None;
                }
                Some(Type::Vec(Box::new(inner)))
            }
            TokenKind::LParen => {
                self.advance();
                if self.expect(TokenKind::RParen, "')' for unit type '()'") {
                    Some(Type::Unit)
                } else {
                    None
                }
            }
            TokenKind::Ident(_) => {
                let name = self.parse_qualified_ident("expected type")?;
                Some(Type::Struct(self.application(name)?))
            }
            TokenKind::In => {
                self.advance();
                let inner = self.parse_type()?;
                Some(Type::Borrow(ParamMode::In, Box::new(inner)))
            }
            TokenKind::InOut => {
                self.advance();
                let inner = self.parse_type()?;
                Some(Type::Borrow(ParamMode::InOut, Box::new(inner)))
            }
            _ => {
                self.err(
                    "E0002",
                    "expected type ('int', 'bool', 'BoxInt', 'String', 'Vec[T]', a struct, or '()')",
                    span,
                );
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
        if ok {
            Some(stmts)
        } else {
            None
        }
    }

    fn parse_cond_expr(&mut self) -> Option<Expr> {
        let saved = self.allow_struct_lit;
        self.allow_struct_lit = false;
        let res = self.parse_expr();
        self.allow_struct_lit = saved;
        res
    }

    fn parse_select(&mut self, span: Span) -> Option<Stmt> {
        self.advance();
        self.expect(TokenKind::LBrace, "'{'");
        let mut arms = vec![];
        let mut fallback = None;
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            if matches!(&self.peek().kind,TokenKind::Ident(n) if n=="default") {
                self.advance();
                if fallback.is_some() {
                    self.err("E0302", "duplicate default", span);
                }
                self.expect(TokenKind::FatArrow, "'=>'");
                fallback = Some(self.parse_block()?);
            } else {
                if self.peek().kind == TokenKind::Let {
                    self.advance();
                }
                let first = self.parse_ident("expected channel or binding")?;
                let (channel, binding) = if self.peek().kind == TokenKind::Eq {
                    self.advance();
                    (self.parse_ident("expected channel")?, Some(first))
                } else {
                    (first, None)
                };
                self.expect(TokenKind::Dot, "'.'");
                if self.parse_ident("expected recv")? != "recv" {
                    self.err("E0101", "select requires recv()", span);
                }
                self.expect(TokenKind::LParen, "'('");
                self.expect(TokenKind::RParen, "')'");
                self.expect(TokenKind::FatArrow, "'=>'");
                arms.push(Receive {
                    channel,
                    binding,
                    body: self.parse_block()?,
                });
            }
            if self.peek().kind == TokenKind::Comma {
                self.advance();
            }
            self.eat_semicolons();
        }
        if arms.is_empty() {
            self.err("E0002", "select needs a receive arm", span);
        }
        self.expect(TokenKind::RBrace, "'}'");
        Some(Stmt::Select {
            arms,
            fallback,
            span,
        })
    }

    fn parse_stmt(&mut self) -> Option<Stmt> {
        let span = self.peek().span;
        match &self.peek().kind {
            TokenKind::Ident(n) if n == "scope" => {
                self.advance();
                self.expect(TokenKind::Pipe, "'|'");
                let name = self.parse_ident("expected scope binding")?;
                self.expect(TokenKind::Pipe, "'|'");
                let old = self.scope.replace((name, self.depth + 1));
                let body = self.parse_block();
                self.scope = old;
                Some(Stmt::ExprStmt {
                    expr: Expr::Block {
                        body: body?,
                        result: String::new(),
                        ty: Type::Unit,
                        span,
                    },
                    _span: span,
                })
            }
            TokenKind::Ident(n) if n == "select" => self.parse_select(span),
            TokenKind::Ident(n)
                if self
                    .tokens
                    .get(self.pos + 1)
                    .is_some_and(|t| t.kind == TokenKind::Dot)
                    && matches!(self.tokens.get(self.pos+2).map(|t|&t.kind),Some(TokenKind::Ident(m)) if m=="spawn") =>
            {
                if self.scope.as_ref() != Some(&(n.clone(), self.depth)) {
                    self.err(
                        "E0401",
                        "spawn requires the enclosing scope handle and its immediate block",
                        span,
                    );
                }
                self.advance();
                self.advance();
                self.advance();
                self.expect(TokenKind::LParen, "'('");
                self.expect(TokenKind::PipePipe, "'||'");
                let old = std::mem::take(&mut self.loop_depth);
                let body = self.parse_block();
                self.loop_depth = old;
                self.expect(TokenKind::RParen, "')'");
                Some(Stmt::Spawn {
                    task: String::new(),
                    body: body?,
                    captures: vec![],
                    span,
                })
            }
            TokenKind::Let | TokenKind::Var => {
                let mutable = matches!(self.peek().kind, TokenKind::Var);
                self.advance();
                let name = self.parse_ident("expected variable name")?;
                let ty = if matches!(self.peek().kind, TokenKind::Colon) {
                    self.advance();
                    Some(self.parse_type()?)
                } else {
                    None
                };
                let init = if matches!(self.peek().kind, TokenKind::Eq) {
                    self.advance();
                    Some(self.parse_expr()?)
                } else {
                    None
                };
                if ty.is_none() && init.is_none() {
                    let s = self.peek().span;
                    self.err(
                        "E0002",
                        "binding requires '=' initializer or type annotation",
                        s,
                    );
                    return None;
                }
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
                if self.defer_depth > 0 {
                    self.err("E0002", "'return' is not allowed inside 'defer'", span);
                }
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
                let cond = self.parse_cond_expr()?;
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
                let cond = self.parse_cond_expr()?;
                self.loop_depth += 1;
                let body_res = self.parse_block();
                self.loop_depth -= 1;
                let body = body_res?;
                Some(Stmt::While { cond, body, span })
            }
            TokenKind::For => {
                self.advance();
                let var = self.parse_ident("expected loop variable name")?;
                if !self.expect(TokenKind::In, "'in'") {
                    return None;
                }
                let iter = self.parse_cond_expr()?;
                self.loop_depth += 1;
                let body_res = self.parse_block();
                self.loop_depth -= 1;
                let body = body_res?;
                Some(Stmt::For {
                    var,
                    iter,
                    body,
                    span,
                })
            }
            TokenKind::Defer => {
                self.advance();
                let saved_loop = self.loop_depth;
                self.loop_depth = 0;
                self.defer_depth += 1;
                let body_res = if matches!(self.peek().kind, TokenKind::LBrace) {
                    self.parse_block()
                } else {
                    self.parse_stmt().map(|s| vec![s])
                };
                self.defer_depth -= 1;
                self.loop_depth = saved_loop;
                let body = body_res?;
                Some(Stmt::Defer { body, span })
            }
            TokenKind::Break => {
                self.advance();
                if self.loop_depth == 0 {
                    self.err("E0002", "'break' outside of loop", span);
                }
                self.eat_semicolons();
                Some(Stmt::Break { span })
            }
            TokenKind::Continue => {
                self.advance();
                if self.loop_depth == 0 {
                    self.err("E0002", "'continue' outside of loop", span);
                }
                self.eat_semicolons();
                Some(Stmt::Continue { span })
            }
            _ => {
                let expr = self.parse_expr()?;
                if matches!(self.peek().kind, TokenKind::Eq) {
                    let valid = matches!(
                        expr,
                        Expr::Ident(_, _) | Expr::Field { .. } | Expr::Index { .. }
                    );
                    if !valid {
                        self.err("E0002", "invalid assignment target", span);
                        return None;
                    }
                    self.advance();
                    let value = self.parse_expr()?;
                    self.eat_semicolons();
                    Some(Stmt::Assign {
                        target: expr,
                        value,
                        span,
                    })
                } else {
                    self.eat_semicolons();
                    Some(Stmt::ExprStmt { expr, _span: span })
                }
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
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Option<Expr> {
        let mut expr = self.parse_primary()?;
        let mut chain = 0;
        loop {
            chain += 1;
            if chain > MAX_DEPTH {
                self.err(
                    "E0002",
                    "maximum postfix nesting depth exceeded",
                    self.peek().span,
                );
                return None;
            }
            match self.peek().kind {
                TokenKind::Try => {
                    let span = self.advance().span;
                    if self.defer_depth > 0 {
                        self.err("E0002", "cannot propagate inside defer", span);
                    }
                    expr = Expr::Try {
                        value: Box::new(expr),
                        span,
                    };
                }
                TokenKind::Dot => {
                    let dot_span = self.peek().span;
                    self.advance();
                    let name = self.parse_ident("expected field or method name after '.'")?;
                    if matches!(self.peek().kind, TokenKind::LParen) {
                        self.advance();
                        let args = self.parse_call_args_inner()?;
                        expr = Expr::MethodCall {
                            receiver: Box::new(expr),
                            method: name,
                            args,
                            span: dot_span,
                        };
                    } else {
                        expr = Expr::Field {
                            base: Box::new(expr),
                            field: name,
                            span: dot_span,
                        };
                    }
                }
                TokenKind::LBracket => {
                    let b_span = self.peek().span;
                    self.advance();
                    let saved = self.allow_struct_lit;
                    self.allow_struct_lit = true;
                    let idx_res = self.parse_expr();
                    self.allow_struct_lit = saved;
                    let index = idx_res?;
                    if !self.expect(TokenKind::RBracket, "']'") {
                        return None;
                    }
                    expr = Expr::Index {
                        base: Box::new(expr),
                        index: Box::new(index),
                        span: b_span,
                    };
                }
                _ => break,
            }
        }
        Some(expr)
    }

    fn parse_call_args_inner(&mut self) -> Option<Vec<CallArg>> {
        let saved = self.allow_struct_lit;
        self.allow_struct_lit = true;
        let res = self.parse_call_args_loop();
        self.allow_struct_lit = saved;
        res
    }

    fn parse_call_args_loop(&mut self) -> Option<Vec<CallArg>> {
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
        Some(args)
    }

    fn parse_primary(&mut self) -> Option<Expr> {
        let span = self.peek().span;
        match self.peek().kind.clone() {
            TokenKind::IntLit(v) => {
                self.advance();
                Some(Expr::IntLit(v))
            }
            TokenKind::FloatLit(v) => {
                self.advance();
                Some(Expr::FloatLit(v))
            }
            TokenKind::True => {
                self.advance();
                Some(Expr::BoolLit(true))
            }
            TokenKind::False => {
                self.advance();
                Some(Expr::BoolLit(false))
            }
            TokenKind::StringLit(s) => {
                self.advance();
                Some(Expr::StringLit(s))
            }
            TokenKind::SelfKw => {
                self.advance();
                Some(Expr::Ident("self".to_string(), span))
            }
            TokenKind::TyVec => {
                self.advance();
                if !self.expect(TokenKind::LBracket, "'[' after 'Vec'") {
                    return None;
                }
                let elem = self.parse_type()?;
                if !self.expect(TokenKind::RBracket, "']'") {
                    return None;
                }
                if !self.expect(TokenKind::Dot, "'.new()'") {
                    return None;
                }
                let mname = self.parse_ident("expected 'new'")?;
                if mname != "new" {
                    let s = self.peek().span;
                    self.err("E0002", "expected 'Vec[T].new()'", s);
                    return None;
                }
                if !self.expect(TokenKind::LParen, "'('") {
                    return None;
                }
                if !self.expect(TokenKind::RParen, "')'") {
                    return None;
                }
                Some(Expr::VecNew { elem, span })
            }
            TokenKind::TyBytes => {
                self.advance();
                if !self.expect(TokenKind::Dot, "'.new()' after 'Bytes'") {
                    return None;
                }
                let mname = self.parse_ident("expected 'new'")?;
                if mname != "new" {
                    let s = self.peek().span;
                    self.err("E0002", "expected 'Bytes.new()'", s);
                    return None;
                }
                if !self.expect(TokenKind::LParen, "'('") {
                    return None;
                }
                if !self.expect(TokenKind::RParen, "')'") {
                    return None;
                }
                Some(Expr::Call {
                    callee: "Bytes.new".to_string(),
                    args: Vec::new(),
                    span,
                })
            }
            TokenKind::Match => self.parse_match(span),
            TokenKind::Ident(name) => {
                let qualified = self.import_names.contains(&name)
                    && matches!(
                        self.tokens.get(self.pos + 1).map(|t| &t.kind),
                        Some(TokenKind::Dot)
                    );
                let name = if qualified {
                    self.parse_qualified_ident("expected identifier")?
                } else {
                    self.advance();
                    name
                };
                let name = if self.is_application() {
                    self.application(name)?
                } else {
                    name
                };
                if matches!(self.peek().kind, TokenKind::LParen) {
                    self.advance();
                    let args = self.parse_call_args_inner()?;
                    Some(Expr::Call {
                        callee: name,
                        args,
                        span,
                    })
                } else if matches!(self.peek().kind, TokenKind::LBrace) && self.allow_struct_lit {
                    self.advance();
                    let mut fields = Vec::new();
                    while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
                        let f_span = self.peek().span;
                        let fname = self.parse_ident("expected struct literal field name")?;
                        if !self.expect(TokenKind::Colon, "':'") {
                            return None;
                        }
                        let value = self.parse_expr()?;
                        fields.push((fname, value, f_span));
                        if matches!(self.peek().kind, TokenKind::Comma) {
                            self.advance();
                        } else {
                            break;
                        }
                    }
                    if !self.expect(TokenKind::RBrace, "'}'") {
                        return None;
                    }
                    Some(Expr::StructLit { name, fields, span })
                } else {
                    Some(Expr::Ident(name, span))
                }
            }
            TokenKind::LParen => {
                self.advance();
                if matches!(self.peek().kind, TokenKind::RParen) {
                    self.advance();
                    return Some(Expr::UnitLit);
                }
                let saved = self.allow_struct_lit;
                self.allow_struct_lit = true;
                let res = self.parse_expr();
                self.allow_struct_lit = saved;
                let expr = res?;
                if !self.expect(TokenKind::RParen, "')'") {
                    return None;
                }
                Some(expr)
            }
            _ => {
                self.err("E0002", "expected expression", span);
                None
            }
        }
    }

    fn generics(&mut self) -> Option<Vec<String>> {
        self.generic_params(None)
    }
    fn generic_params(
        &mut self,
        mut bounds: Option<&mut Vec<(String, String)>>,
    ) -> Option<Vec<String>> {
        let mut names = vec![];
        if self.peek().kind == TokenKind::LBracket {
            self.advance();
            loop {
                let name = self.parse_ident("expected type parameter")?;
                if names.contains(&name) {
                    self.err("E0103", "duplicate type parameter", self.peek().span);
                }
                if self.peek().kind == TokenKind::Colon {
                    self.advance();
                    let bound = self.parse_qualified_ident("expected interface bound")?;
                    if let Some(b) = &mut bounds {
                        b.push((name.clone(), bound));
                    } else {
                        self.err("E0101", "bounds require a function", self.peek().span);
                    }
                }
                names.push(name);
                if self.peek().kind != TokenKind::Comma {
                    break;
                }
                self.advance();
            }
            self.expect(TokenKind::RBracket, "']'");
        }
        Some(names)
    }

    // A bracket followed by a call, literal or qualified variant can introduce
    // type arguments. Preserve ordinary index expressions such as v[i].len().
    fn is_application(&self) -> bool {
        if self.peek().kind != TokenKind::LBracket {
            return false;
        }
        let mut depth = 0;
        for (i, t) in self.tokens.iter().enumerate().skip(self.pos) {
            match t.kind {
                TokenKind::LBracket => depth += 1,
                TokenKind::RBracket => {
                    depth -= 1;
                    if depth == 0 {
                        return match self.tokens[i + 1].kind {
                            TokenKind::LParen => true,
                            TokenKind::LBrace => self.allow_struct_lit,
                            TokenKind::Dot => {
                                matches!(
                                    &self.tokens[self.pos + 1].kind,
                                    TokenKind::TyInt
                                        | TokenKind::TyBool
                                        | TokenKind::TyString
                                        | TokenKind::TyBoxInt
                                        | TokenKind::TyVec
                                        | TokenKind::TyF64
                                        | TokenKind::TyRawPtr
                                        | TokenKind::TyBytes
                                ) || matches!(&self.tokens[self.pos+1].kind,TokenKind::Ident(n) if n.starts_with(char::is_uppercase))
                            }
                            _ => false,
                        };
                    }
                }
                _ => {}
            }
        }
        false
    }

    fn application(&mut self, name: String) -> Option<String> {
        if self.peek().kind != TokenKind::LBracket {
            return Some(name);
        }
        let span = self.peek().span;
        self.advance();
        let mut args = vec![];
        loop {
            args.push(self.parse_type()?);
            if self.peek().kind != TokenKind::Comma {
                break;
            }
            self.advance();
        }
        self.expect(TokenKind::RBracket, "']'");
        let key = format!("@{}", self.applications.len());
        self.applications.insert(key.clone(), (name, args, span));
        Some(key)
    }

    fn parse_enum(&mut self, is_pub: bool) -> Option<StructDecl> {
        let span = self.advance().span;
        let name = self.parse_ident("expected enum name")?;
        let generics = self.generics()?;
        if !self.expect(TokenKind::LBrace, "'{'") {
            return None;
        }
        let mut variants: Vec<Variant> = vec![];
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            let span = self.peek().span;
            let name = self.parse_ident("expected variant")?;
            if variants.iter().any(|v| v.name == name) {
                self.err("E0103", "duplicate variant", span);
            }
            let mut payload = vec![];
            if self.peek().kind == TokenKind::LParen {
                self.advance();
                while self.peek().kind != TokenKind::RParen {
                    payload.push(self.parse_type()?);
                    if self.peek().kind != TokenKind::Comma {
                        break;
                    }
                    self.advance();
                }
                self.expect(TokenKind::RParen, "')'");
            }
            variants.push(Variant {
                name,
                payload,
                span,
            });
            if !matches!(self.peek().kind, TokenKind::Comma | TokenKind::Semicolon) {
                break;
            }
            self.advance();
        }
        self.expect(TokenKind::RBrace, "'}'");
        if variants.is_empty() {
            self.err("E0002", "expected at least one variant", span);
        }
        Some(StructDecl {
            name,
            generics,
            variants,
            fields: vec![],
            span,
            builtin: None,
            is_pub,
            module: self.module,
            file: self.file.clone(),
        })
    }

    fn parse_match(&mut self, span: Span) -> Option<Expr> {
        self.advance();
        if self.peek().kind == TokenKind::Move {
            self.advance();
        }
        let value = Box::new(self.parse_cond_expr()?);
        if !self.expect(TokenKind::LBrace, "'{'") {
            return None;
        }
        let mut arms = vec![];
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            let span = self.peek().span;
            let mut name = self.parse_qualified_ident("expected pattern")?;
            let owner = if self.peek().kind == TokenKind::Dot {
                self.advance();
                Some(std::mem::replace(
                    &mut name,
                    self.parse_ident("expected variant")?,
                ))
            } else {
                None
            };
            let mut bindings = vec![];
            if self.peek().kind == TokenKind::LParen {
                self.advance();
                while self.peek().kind != TokenKind::RParen {
                    bindings.push(self.parse_ident("expected binding")?);
                    if self.peek().kind != TokenKind::Comma {
                        break;
                    }
                    self.advance();
                }
                self.expect(TokenKind::RParen, "')'");
            }
            if !self.expect(TokenKind::FatArrow, "'=>'") {
                return None;
            }
            let body = if self.peek().kind == TokenKind::LBrace {
                self.parse_block()?
            } else {
                vec![Stmt::ExprStmt {
                    expr: self.parse_expr()?,
                    _span: span,
                }]
            };
            arms.push(Arm {
                owner,
                name,
                bindings,
                body,
                span,
            });
            if matches!(self.peek().kind, TokenKind::Comma | TokenKind::Semicolon) {
                self.advance();
            }
        }
        self.expect(TokenKind::RBrace, "'}'");
        Some(Expr::Match { value, arms, span })
    }
}

use crate::ast::{Diagnostic, Span};

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    Enum,
    Match,
    FatArrow,
    Try,
    Fn,
    Let,
    Var,
    In,
    InOut,
    Sink,
    Move,
    If,
    Else,
    While,
    For,
    Return,
    Defer,
    Break,
    Continue,
    Struct,
    Interface,
    Impl,
    SelfKw,
    True,
    False,
    TyInt,
    TyBool,
    TyBoxInt,
    TyString,
    TyVec,
    TyF64,
    TyRawPtr,
    TyBytes,
    Extern,
    Import,
    Pub,
    Ident(String),
    IntLit(i64),
    FloatLit(f64),
    StringLit(String),
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Colon,
    Semicolon,
    Dot,
    Arrow,
    Eq,
    EqEq,
    Bang,
    BangEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    AmpAmp,
    Pipe,
    PipePipe,
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

pub fn lex(source: &str, file: &str) -> Result<Vec<Token>, Vec<Diagnostic>> {
    let chars: Vec<char> = source.chars().collect();
    let mut tokens = Vec::new();
    let mut diags = Vec::new();
    let mut i = 0;
    let mut line = 1usize;
    let mut col = 1usize;

    while i < chars.len() {
        let ch = chars[i];
        if ch == ' ' || ch == '\t' || ch == '\r' {
            i += 1;
            col += 1;
            continue;
        }
        if ch == '\n' {
            i += 1;
            line += 1;
            col = 1;
            continue;
        }
        if ch == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            i += 2;
            col += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
                col += 1;
            }
            continue;
        }
        if ch == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            let start = Span { line, col };
            i += 2;
            col += 2;
            let mut closed = false;
            while i + 1 < chars.len() {
                if chars[i] == '*' && chars[i + 1] == '/' {
                    i += 2;
                    col += 2;
                    closed = true;
                    break;
                }
                if chars[i] == '\n' {
                    line += 1;
                    col = 1;
                } else {
                    col += 1;
                }
                i += 1;
            }
            if !closed {
                diags.push(Diagnostic::new(
                    "E0001",
                    "unterminated block comment",
                    file,
                    start,
                ));
                break;
            }
            continue;
        }

        let span = Span { line, col };
        if ch.is_ascii_digit() {
            let start_i = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '_') {
                i += 1;
                col += 1;
            }
            let mut is_float = false;
            if i + 1 < chars.len()
                && chars[i] == '.'
                && (chars[i + 1].is_ascii_digit() || chars[i + 1] == '_')
            {
                is_float = true;
                i += 1;
                col += 1;
                while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '_') {
                    i += 1;
                    col += 1;
                }
            }
            if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                is_float = true;
                i += 1;
                col += 1;
                if i < chars.len() && (chars[i] == '+' || chars[i] == '-') {
                    i += 1;
                    col += 1;
                }
                let digits_start = i;
                while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '_') {
                    i += 1;
                    col += 1;
                }
                if i == digits_start {
                    diags.push(Diagnostic::new(
                        "E0001",
                        "invalid float literal: exponent requires digits",
                        file,
                        span,
                    ));
                    continue;
                }
            }
            let raw: String = chars[start_i..i].iter().filter(|c| **c != '_').collect();
            if is_float {
                match raw.parse::<f64>() {
                    Ok(v) => tokens.push(Token {
                        kind: TokenKind::FloatLit(v),
                        span,
                    }),
                    Err(_) => diags.push(Diagnostic::new(
                        "E0001",
                        format!("invalid float literal: '{}'", raw),
                        file,
                        span,
                    )),
                }
            } else {
                match raw.parse::<i64>() {
                    Ok(v) => tokens.push(Token {
                        kind: TokenKind::IntLit(v),
                        span,
                    }),
                    Err(_) => diags.push(Diagnostic::new(
                        "E0001",
                        format!("integer literal out of 64-bit signed range: '{}'", raw),
                        file,
                        span,
                    )),
                }
            }
            continue;
        }

        if ch.is_ascii_alphabetic() || ch == '_' {
            let start_i = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
                col += 1;
            }
            let word: String = chars[start_i..i].iter().collect();
            if word == "async" {
                diags.push(Diagnostic::new(
                    "E0501",
                    "keyword 'async' is reserved for a future milestone",
                    file,
                    span,
                ));
                continue;
            }
            let kind = match word.as_str() {
                "fn" => TokenKind::Fn,
                "let" => TokenKind::Let,
                "var" => TokenKind::Var,
                "in" => TokenKind::In,
                "inout" => TokenKind::InOut,
                "sink" => TokenKind::Sink,
                "move" => TokenKind::Move,
                "if" => TokenKind::If,
                "else" => TokenKind::Else,
                "while" => TokenKind::While,
                "for" => TokenKind::For,
                "return" => TokenKind::Return,
                "defer" => TokenKind::Defer,
                "break" => TokenKind::Break,
                "continue" => TokenKind::Continue,
                "struct" => TokenKind::Struct,
                "impl" => TokenKind::Impl,
                "self" => TokenKind::SelfKw,
                "true" => TokenKind::True,
                "false" => TokenKind::False,
                "int" => TokenKind::TyInt,
                "bool" => TokenKind::TyBool,
                "BoxInt" => TokenKind::TyBoxInt,
                "String" => TokenKind::TyString,
                "Vec" => TokenKind::TyVec,
                "f64" => TokenKind::TyF64,
                "RawPtr" => TokenKind::TyRawPtr,
                "Bytes" => TokenKind::TyBytes,
                "enum" => TokenKind::Enum,
                "match" => TokenKind::Match,
                "interface" => TokenKind::Interface,
                "extern" => TokenKind::Extern,
                "import" => TokenKind::Import,
                "pub" => TokenKind::Pub,
                _ => TokenKind::Ident(word),
            };
            tokens.push(Token { kind, span });
            continue;
        }

        if ch == '"' {
            let start = span;
            i += 1;
            col += 1;
            let mut out = String::new();
            let mut closed = false;
            while i < chars.len() {
                let c = chars[i];
                if c == '"' {
                    i += 1;
                    col += 1;
                    closed = true;
                    break;
                }
                if c == '\n' {
                    break;
                }
                if c == '\\' {
                    if i + 1 >= chars.len() {
                        break;
                    }
                    let esc = chars[i + 1];
                    match esc {
                        'n' => out.push('\n'),
                        't' => out.push('\t'),
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        _ => {
                            diags.push(Diagnostic::new(
                                "E0001",
                                format!("unknown escape sequence '\\{}' in string literal", esc),
                                file,
                                start,
                            ));
                        }
                    }
                    i += 2;
                    col += 2;
                    continue;
                }
                out.push(c);
                i += 1;
                col += 1;
            }
            if !closed {
                diags.push(Diagnostic::new(
                    "E0001",
                    "unterminated string literal",
                    file,
                    start,
                ));
                continue;
            }
            tokens.push(Token {
                kind: TokenKind::StringLit(out),
                span,
            });
            continue;
        }

        let next = if i + 1 < chars.len() {
            Some(chars[i + 1])
        } else {
            None
        };
        let two = match (ch, next) {
            ('=', Some('>')) => Some(TokenKind::FatArrow),
            ('-', Some('>')) => Some(TokenKind::Arrow),
            ('=', Some('=')) => Some(TokenKind::EqEq),
            ('!', Some('=')) => Some(TokenKind::BangEq),
            ('<', Some('=')) => Some(TokenKind::LtEq),
            ('>', Some('=')) => Some(TokenKind::GtEq),
            ('&', Some('&')) => Some(TokenKind::AmpAmp),
            ('|', Some('|')) => Some(TokenKind::PipePipe),
            _ => None,
        };
        if let Some(kind) = two {
            tokens.push(Token { kind, span });
            i += 2;
            col += 2;
            continue;
        }

        let one = match ch {
            '|' => Some(TokenKind::Pipe),
            '?' => Some(TokenKind::Try),
            '(' => Some(TokenKind::LParen),
            ')' => Some(TokenKind::RParen),
            '{' => Some(TokenKind::LBrace),
            '}' => Some(TokenKind::RBrace),
            '[' => Some(TokenKind::LBracket),
            ']' => Some(TokenKind::RBracket),
            ',' => Some(TokenKind::Comma),
            ':' => Some(TokenKind::Colon),
            ';' => Some(TokenKind::Semicolon),
            '.' => Some(TokenKind::Dot),
            '=' => Some(TokenKind::Eq),
            '!' => Some(TokenKind::Bang),
            '<' => Some(TokenKind::Lt),
            '>' => Some(TokenKind::Gt),
            '+' => Some(TokenKind::Plus),
            '-' => Some(TokenKind::Minus),
            '*' => Some(TokenKind::Star),
            '/' => Some(TokenKind::Slash),
            '%' => Some(TokenKind::Percent),
            _ => None,
        };
        if let Some(kind) = one {
            tokens.push(Token { kind, span });
            i += 1;
            col += 1;
            continue;
        }

        diags.push(Diagnostic::new(
            "E0001",
            format!("unexpected character '{}'", ch.escape_debug()),
            file,
            span,
        ));
        i += 1;
        col += 1;
    }

    tokens.push(Token {
        kind: TokenKind::Eof,
        span: Span { line, col },
    });

    if diags.is_empty() {
        Ok(tokens)
    } else {
        Err(diags)
    }
}

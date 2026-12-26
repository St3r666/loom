//! Deterministic, idempotent formatter for Loom source (M0-M4 syntax).
//!
//! Self-contained: only uses `std`. The formatter is token-based, so it never
//! rewrites string literals or comment text, and preserves every syntactic
//! token except whitespace.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Word,
    Number,
    Str,
    LineComment,
    BlockComment,
    Punct,
}

#[derive(Debug, Clone)]
struct Tok {
    kind: Kind,
    text: String,
    newlines_before: usize,
}

impl Tok {
    fn is_punct(&self, s: &str) -> bool {
        self.kind == Kind::Punct && self.text == s
    }

    fn is_word(&self, s: &str) -> bool {
        self.kind == Kind::Word && self.text == s
    }
}

fn synthetic_punct(text: &str) -> Tok {
    Tok {
        kind: Kind::Punct,
        text: text.to_string(),
        newlines_before: 0,
    }
}

fn lex(src: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = src.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0usize;
    let mut nl = 0usize;
    let mut line = 1usize;

    while i < chars.len() {
        let ch = chars[i];
        match ch {
            ' ' | '\t' | '\r' => {
                i += 1;
            }
            '\n' => {
                nl += 1;
                line += 1;
                i += 1;
            }
            '\u{feff}' if i == 0 => {
                i += 1;
            }
            '/' if i + 1 < chars.len() && chars[i + 1] == '/' => {
                let start = i;
                i += 2;
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                let text: String = chars[start..i].iter().collect();
                toks.push(Tok {
                    kind: Kind::LineComment,
                    text: text.trim_end().to_string(),
                    newlines_before: nl,
                });
                nl = 0;
            }
            '/' if i + 1 < chars.len() && chars[i + 1] == '*' => {
                let start = i;
                let start_line = line;
                i += 2;
                let mut closed = false;
                while i < chars.len() {
                    if chars[i] == '*' && i + 1 < chars.len() && chars[i + 1] == '/' {
                        i += 2;
                        closed = true;
                        break;
                    }
                    if chars[i] == '\n' {
                        line += 1;
                    }
                    i += 1;
                }
                if !closed {
                    return Err(format!(
                        "unterminated block comment starting at line {}",
                        start_line
                    ));
                }
                let text: String = chars[start..i].iter().collect();
                toks.push(Tok {
                    kind: Kind::BlockComment,
                    text,
                    newlines_before: nl,
                });
                nl = 0;
            }
            '"' => {
                let start = i;
                let start_line = line;
                i += 1;
                let mut closed = false;
                while i < chars.len() {
                    let c = chars[i];
                    if c == '"' {
                        i += 1;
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
                        if chars[i + 1] == '\n' {
                            break;
                        }
                        i += 2;
                        continue;
                    }
                    i += 1;
                }
                if !closed {
                    return Err(format!(
                        "unterminated string literal starting at line {}",
                        start_line
                    ));
                }
                let text: String = chars[start..i].iter().collect();
                toks.push(Tok {
                    kind: Kind::Str,
                    text,
                    newlines_before: nl,
                });
                nl = 0;
            }
            c if c.is_ascii_digit() => {
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '_') {
                    i += 1;
                }
                if i + 1 < chars.len()
                    && chars[i] == '.'
                    && (chars[i + 1].is_ascii_digit() || chars[i + 1] == '_')
                {
                    i += 1;
                    while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '_') {
                        i += 1;
                    }
                }
                if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                    let save = i;
                    let mut j = i + 1;
                    if j < chars.len() && (chars[j] == '+' || chars[j] == '-') {
                        j += 1;
                    }
                    let digits_start = j;
                    while j < chars.len() && (chars[j].is_ascii_digit() || chars[j] == '_') {
                        j += 1;
                    }
                    if j > digits_start {
                        i = j;
                    } else {
                        i = save;
                    }
                }
                let text: String = chars[start..i].iter().collect();
                toks.push(Tok {
                    kind: Kind::Number,
                    text,
                    newlines_before: nl,
                });
                nl = 0;
            }
            c if c.is_ascii_alphabetic() || c == '_' => {
                let start = i;
                while i < chars.len()
                    && (chars[i].is_ascii_alphanumeric() || chars[i] == '_')
                {
                    i += 1;
                }
                let text: String = chars[start..i].iter().collect();
                toks.push(Tok {
                    kind: Kind::Word,
                    text,
                    newlines_before: nl,
                });
                nl = 0;
            }
            _ => {
                let two = if i + 1 < chars.len() {
                    match (ch, chars[i + 1]) {
                        ('-', '>') => Some("->"),
                        ('=', '>') => Some("=>"),
                        ('=', '=') => Some("=="),
                        ('!', '=') => Some("!="),
                        ('<', '=') => Some("<="),
                        ('>', '=') => Some(">="),
                        ('&', '&') => Some("&&"),
                        ('|', '|') => Some("||"),
                        _ => None,
                    }
                } else {
                    None
                };
                if let Some(op) = two {
                    toks.push(Tok {
                        kind: Kind::Punct,
                        text: op.to_string(),
                        newlines_before: nl,
                    });
                    nl = 0;
                    i += 2;
                    continue;
                }
                let single = matches!(
                    ch,
                    '{' | '}' | '(' | ')' | '[' | ']' | ',' | ':' | ';' | '.' | '=' | '!' | '<'
                        | '>' | '+' | '-' | '*' | '/' | '%' | '|' | '?'
                );
                if !single {
                    return Err(format!(
                        "unexpected character '{}' at line {}",
                        ch.escape_default(),
                        line
                    ));
                }
                toks.push(Tok {
                    kind: Kind::Punct,
                    text: ch.to_string(),
                    newlines_before: nl,
                });
                nl = 0;
                i += 1;
            }
        }
    }
    Ok(toks)
}

fn can_end_expr(t: &Tok) -> bool {
    match t.kind {
        Kind::Word => !matches!(
            t.text.as_str(),
            "let"
                | "var"
                | "if"
                | "else"
                | "while"
                | "for"
                | "in"
                | "return"
                | "defer"
                | "struct"
                | "enum"
                | "impl"
                | "interface"
                | "extern"
                | "fn"
                | "test"
                | "move"
                | "sink"
                | "inout"
                | "match"
                | "select"
                | "scope"
                | "pub"
                | "import"
        ),
        Kind::Number | Kind::Str => true,
        Kind::Punct => matches!(t.text.as_str(), ")" | "]" | "}" | "?"),
        _ => false,
    }
}

fn starts_stmt(t: &Tok) -> bool {
    if t.kind != Kind::Word {
        return false;
    }
    !matches!(
        t.text.as_str(),
        "in" | "else"
            | "inout"
            | "sink"
            | "move"
            | "true"
            | "false"
            | "self"
            | "int"
            | "bool"
            | "BoxInt"
            | "String"
            | "Vec"
            | "f64"
            | "RawPtr"
            | "Bytes"
            | "default"
    )
}

fn is_top_level_start(t: &Tok) -> bool {
    t.kind == Kind::Word
        && matches!(
            t.text.as_str(),
            "fn" | "struct" | "enum" | "impl" | "interface" | "extern" | "test" | "import" | "pub"
        )
}

fn is_line_attaching(t: &Tok) -> bool {
    match t.kind {
        Kind::Punct => matches!(
            t.text.as_str(),
            "," | ";" | ")" | "]" | "." | "?" | ":" | "(" | "[" | "{" | "|" | "||"
        ),
        Kind::Word => t.text == "else",
        _ => false,
    }
}

fn is_paren_space_keyword(s: &str) -> bool {
    matches!(
        s,
        "if" | "while"
            | "for"
            | "return"
            | "let"
            | "var"
            | "match"
            | "select"
            | "scope"
            | "in"
            | "move"
            | "sink"
            | "inout"
            | "defer"
            | "else"
            | "fn"
            | "struct"
            | "enum"
            | "impl"
            | "interface"
            | "extern"
            | "test"
    )
}

fn needs_space(prev: &Tok, cur: &Tok, pipe_open: bool, prev_prefix: bool) -> bool {
    let p = prev.text.as_str();
    let c = cur.text.as_str();

    if matches!(c, "," | ";" | ")" | "]" | "." | "?" | ":") {
        return false;
    }
    if c == "(" {
        if prev_prefix {
            return false;
        }
        if matches!(p, "(" | "[" | "." | "!" | "|") {
            return false;
        }
        if prev.kind == Kind::Word {
            return is_paren_space_keyword(p);
        }
        if matches!(p, ")" | "]" | "}") {
            return false;
        }
        return true;
    }
    if c == "[" {
        return false;
    }
    if c == "{" {
        return true;
    }
    if c == "}" {
        return false;
    }
    if c == "|" {
        if pipe_open {
            return false;
        }
        return p == "scope";
    }
    if c == "||" {
        if can_end_expr(prev) {
            return true;
        }
        if matches!(p, "(" | "[" | ".") || prev_prefix {
            return false;
        }
        return true;
    }
    let cur_is_prefix = c == "!"
        || ((c == "-" || c == "+") && !can_end_expr(prev));
    if cur_is_prefix {
        if prev_prefix || matches!(p, "(" | "[" | "." | "!" | "|") {
            return false;
        }
        return true;
    }
    if prev_prefix {
        return false;
    }
    if matches!(p, "(" | "[" | "." | "!" | "|") {
        return false;
    }
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Delim {
    Brace,
    Paren,
    Bracket,
}

struct Printer {
    out: Vec<String>,
    cur: String,
    indent: usize,
    delims: Vec<Delim>,
    prev_code: Option<Tok>,
    prev_prefix: bool,
    pipe_open: bool,
    last_was_comment: bool,
}

impl Printer {
    fn new() -> Self {
        Self {
            out: Vec::new(),
            cur: String::new(),
            indent: 0,
            delims: Vec::new(),
            prev_code: None,
            prev_prefix: false,
            pipe_open: false,
            last_was_comment: false,
        }
    }

    fn start_cur(&mut self) {
        if self.cur.is_empty() {
            for _ in 0..self.indent {
                self.cur.push_str("    ");
            }
        }
    }

    fn ensure_space(&mut self) {
        if !self.cur.is_empty() && !self.cur.ends_with(' ') {
            self.cur.push(' ');
        }
    }

    fn append(&mut self, s: &str) {
        self.start_cur();
        self.cur.push_str(s);
    }

    fn flush(&mut self) {
        if self.cur.is_empty() {
            return;
        }
        let line = self.cur.trim_end().to_string();
        if !line.trim().is_empty() {
            self.out.push(line);
        }
        self.cur.clear();
    }

    fn maybe_blank_line(&mut self) {
        if self.cur.is_empty() {
            let prev_ok = self
                .out
                .last()
                .map(|l| !l.trim().is_empty() && !l.trim_end().ends_with('{'))
                .unwrap_or(false);
            if prev_ok {
                self.out.push(String::new());
            }
        }
    }

    fn apply_source_newlines(&mut self, tok: &Tok) {
        if tok.newlines_before == 0 || is_line_attaching(tok) {
            return;
        }
        if !self.cur.is_empty() {
            self.flush();
        }
        if tok.newlines_before >= 2 && self.cur.is_empty() {
            self.maybe_blank_line();
        }
    }

    fn append_with_spacing(&mut self, tok: &Tok) {
        if self.cur.is_empty() {
            self.append(&tok.text);
            return;
        }
        if self.last_was_comment {
            if !matches!(
                tok.text.as_str(),
                "," | ";" | ")" | "]" | "." | "?" | ":" | "(" | "["
            ) {
                self.ensure_space();
            }
        } else if let Some(prev) = &self.prev_code {
            if needs_space(prev, tok, self.pipe_open, self.prev_prefix) {
                self.ensure_space();
            }
        }
        self.append(&tok.text);
    }

    fn emit_line_comment(&mut self, tok: &Tok) {
        if !self.cur.is_empty() {
            self.ensure_space();
            self.append(tok.text.trim_end());
        } else {
            self.append(tok.text.trim_end());
        }
        self.flush();
        self.last_was_comment = true;
    }

    fn emit_block_comment(&mut self, tok: &Tok) {
        let raw_lines: Vec<&str> = tok.text.split('\n').collect();
        if raw_lines.len() == 1 {
            if !self.cur.is_empty() {
                self.ensure_space();
            }
            self.append(raw_lines[0].trim_end_matches('\r').trim_end());
            self.last_was_comment = true;
            return;
        }

        if !self.cur.is_empty() {
            self.ensure_space();
        }
        self.append(raw_lines[0].trim_end_matches('\r').trim_end());
        self.flush();

        let prefix = "    ".repeat(self.indent);
        for raw in raw_lines.iter().skip(1) {
            let content = raw.trim_end_matches('\r').trim();
            if content.is_empty() {
                if self.out.last().map(|l| !l.is_empty()).unwrap_or(false) {
                    self.out.push(String::new());
                }
            } else {
                let mut line = String::new();
                line.push_str(&prefix);
                line.push(' ');
                line.push_str(content);
                self.out.push(line);
            }
        }
        self.last_was_comment = true;
    }
}

fn format_tokens(toks: &[Tok]) -> Result<String, String> {
    let mut p = Printer::new();
    let mut i = 0usize;

    while i < toks.len() {
        let tok = &toks[i];

        if tok.kind == Kind::LineComment {
            p.apply_source_newlines(tok);
            p.emit_line_comment(tok);
            i += 1;
            continue;
        }
        if tok.kind == Kind::BlockComment {
            p.apply_source_newlines(tok);
            p.emit_block_comment(tok);
            i += 1;
            continue;
        }

        if tok.is_punct("}") {
            match p.delims.pop() {
                Some(Delim::Brace) => {}
                _ => return Err("unmatched '}'".to_string()),
            }
            p.indent = p.indent.saturating_sub(1);
            p.flush();
            p.append("}");
            let attach = match toks.get(i + 1) {
                None => false,
                Some(next) => {
                    (next.kind == Kind::Word && next.text == "else")
                        || (next.kind == Kind::Punct
                            && matches!(next.text.as_str(), "," | ";" | ")" | "]" | "." | "?"))
                        || (matches!(next.kind, Kind::LineComment | Kind::BlockComment)
                            && next.newlines_before == 0)
                }
            };
            if !attach {
                p.flush();
            }
            p.prev_code = Some(synthetic_punct("}"));
            p.prev_prefix = false;
            p.last_was_comment = false;
            p.pipe_open = false;
            i += 1;
            continue;
        }

        if tok.is_punct("{") {
            let empty = toks
                .get(i + 1)
                .map(|t| t.is_punct("}"))
                .unwrap_or(false);
            if empty {
                if !p.cur.is_empty() {
                    p.ensure_space();
                }
                p.append("{}");
                p.prev_code = Some(synthetic_punct("}"));
                p.prev_prefix = false;
                p.last_was_comment = false;
                p.pipe_open = false;
                i += 2;
                continue;
            }
            p.ensure_space();
            p.append("{");
            p.flush();
            p.delims.push(Delim::Brace);
            p.indent += 1;
            p.prev_code = Some(synthetic_punct("{"));
            p.prev_prefix = false;
            p.last_was_comment = false;
            p.pipe_open = false;
            i += 1;
            continue;
        }

        p.apply_source_newlines(tok);

        // Top-level declarations are always separated by a line break. The
        // `fn` in `extern "C" fn name(...)` belongs to the extern declaration.
        if p.indent == 0
            && !p.cur.is_empty()
            && is_top_level_start(tok)
            && !(p
                .prev_code
                .as_ref()
                .map(|prev| prev.kind == Kind::Word && prev.text == "pub")
                .unwrap_or(false))
            && !(tok.is_word("fn")
                && p.prev_code
                    .as_ref()
                    .map(|prev| prev.kind == Kind::Str)
                    .unwrap_or(false)
                && p.cur.trim_start().starts_with("extern"))
        {
            p.flush();
        }

        // Split adjacent expression statements that were written without a
        // newline (e.g. `foo() bar()`). Loom ignores whitespace, so a line
        // break here is cosmetic only.
        if p.indent > 0
            && !p.cur.is_empty()
            && p.prev_code.as_ref().map(can_end_expr).unwrap_or(false)
            && starts_stmt(tok)
        {
            p.flush();
        }

        if tok.is_punct(",") {
            p.append(",");
            if matches!(p.delims.last(), Some(Delim::Brace)) {
                p.flush();
            }
            p.prev_code = Some(tok.clone());
            p.prev_prefix = false;
            p.last_was_comment = false;
            i += 1;
            continue;
        }
        if tok.is_punct(";") {
            p.append(";");
            p.flush();
            p.prev_code = Some(tok.clone());
            p.prev_prefix = false;
            p.last_was_comment = false;
            i += 1;
            continue;
        }
        if tok.is_punct("(") {
            p.append_with_spacing(tok);
            p.delims.push(Delim::Paren);
            p.prev_code = Some(tok.clone());
            p.prev_prefix = false;
            p.last_was_comment = false;
            i += 1;
            continue;
        }
        if tok.is_punct("[") {
            p.append_with_spacing(tok);
            p.delims.push(Delim::Bracket);
            p.prev_code = Some(tok.clone());
            p.prev_prefix = false;
            p.last_was_comment = false;
            i += 1;
            continue;
        }
        if tok.is_punct(")") {
            match p.delims.pop() {
                Some(Delim::Paren) => {}
                _ => return Err("unmatched ')'".to_string()),
            }
            p.append(")");
            p.prev_code = Some(tok.clone());
            p.prev_prefix = false;
            p.last_was_comment = false;
            p.pipe_open = false;
            i += 1;
            continue;
        }
        if tok.is_punct("]") {
            match p.delims.pop() {
                Some(Delim::Bracket) => {}
                _ => return Err("unmatched ']'".to_string()),
            }
            p.append("]");
            p.prev_code = Some(tok.clone());
            p.prev_prefix = false;
            p.last_was_comment = false;
            i += 1;
            continue;
        }

        let is_pipe = tok.is_punct("|");
        let is_pipepipe = tok.is_punct("||");
        let is_bang = tok.is_punct("!");
        let is_unary_sign = (tok.is_punct("-") || tok.is_punct("+"))
            && !p.prev_code.as_ref().map(can_end_expr).unwrap_or(false);
        let prefix = is_pipe
            || is_bang
            || is_unary_sign
            || (is_pipepipe
                && !p.prev_code.as_ref().map(can_end_expr).unwrap_or(false));

        p.append_with_spacing(tok);

        if is_pipe {
            let opening = !p.pipe_open;
            p.pipe_open = opening;
            p.prev_prefix = true;
        } else {
            p.prev_prefix = prefix;
        }
        p.prev_code = Some(tok.clone());
        p.last_was_comment = false;
        i += 1;
    }

    p.flush();
    if let Some(d) = p.delims.last() {
        let what = match d {
            Delim::Brace => "'{'",
            Delim::Paren => "'('",
            Delim::Bracket => "'['",
        };
        return Err(format!("unclosed {}", what));
    }

    let mut lines = p.out;
    while lines.first().map(|l| l.trim().is_empty()).unwrap_or(false) {
        lines.remove(0);
    }
    while lines.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
        lines.pop();
    }
    let mut collapsed: Vec<String> = Vec::new();
    for line in lines {
        if line.trim().is_empty() {
            if !collapsed.is_empty() && !collapsed.last().unwrap().is_empty() {
                collapsed.push(String::new());
            }
        } else {
            collapsed.push(line);
        }
    }

    let mut out = String::new();
    for (idx, line) in collapsed.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(line);
    }
    out.push('\n');
    Ok(out)
}

/// Format one Loom source file into canonical, idempotent form.
pub fn format_source(src: &str) -> Result<String, String> {
    let toks = lex(src)?;
    format_tokens(&toks)
}

fn collect_lm_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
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
            collect_lm_files(&path, out)?;
        } else if path.is_file()
            && path.extension().and_then(|e| e.to_str()) == Some("lm")
        {
            out.push(path);
        }
    }
    Ok(())
}

fn collect_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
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
    Ok(files)
}

fn fmt_main(args: &[String]) -> Result<i32, String> {
    let mut check = false;
    let mut paths: Vec<PathBuf> = Vec::new();
    for arg in args {
        if arg == "--check" {
            check = true;
        } else if arg.starts_with('-') {
            return Err(format!("unknown option '{}' for fmt", arg));
        } else {
            paths.push(PathBuf::from(arg));
        }
    }
    if paths.is_empty() {
        return Err("usage: loomc fmt [--check] <path...>".to_string());
    }

    let files = collect_files(&paths)?;
    let mut any_diff = false;

    for path in files {
        let bytes = fs::read(&path)
            .map_err(|e| format!("failed to read '{}': {}", path.display(), e))?;
        let src = String::from_utf8(bytes)
            .map_err(|_| format!("source file '{}' is not valid UTF-8", path.display()))?;
        let formatted = format_source(&src)
            .map_err(|e| format!("failed to format '{}': {}", path.display(), e))?;
        if formatted == src {
            continue;
        }
        if check {
            println!("{}", path.display());
            any_diff = true;
        } else {
            fs::write(&path, formatted)
                .map_err(|e| format!("failed to write '{}': {}", path.display(), e))?;
        }
    }

    Ok(if check && any_diff { 1 } else { 0 })
}

/// CLI entry point for `loomc fmt [--check] <path...>`.
pub fn cmd_fmt(args: &[String]) -> ExitCode {
    match fmt_main(args) {
        Ok(code) => ExitCode::from(code as u8),
        Err(msg) => {
            eprintln!("error: {}", msg);
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn fmt(src: &str) -> String {
        format_source(src).unwrap()
    }

    fn assert_idempotent(src: &str) -> String {
        let once = fmt(src);
        let twice = fmt(&once);
        assert_eq!(once, twice, "formatter must be idempotent");
        once
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "loom-fmt-test-{}-{}-{}",
            std::process::id(),
            tag,
            n
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn formats_basic_function_and_operators() {
        let src = "fn  main( ){let x=1+2*3\nif x>=7{print_int(x)}else{print_int(0)}\nreturn 0}";
        let expected = "fn main() {\n    let x = 1 + 2 * 3\n    if x >= 7 {\n        print_int(x)\n    } else {\n        print_int(0)\n    }\n    return 0\n}\n";
        let out = assert_idempotent(src);
        assert_eq!(out, expected);
    }

    #[test]
    fn formats_unary_and_binary_minus() {
        let src = "fn main(){let a=-1+2\nlet b=a-3\nif !(a<b&&b!=0||a==0){box_set(inout x,-9223372036854775807 - 1)}}";
        let out = assert_idempotent(src);
        assert!(out.contains("let a = -1 + 2\n"));
        assert!(out.contains("let b = a - 3\n"));
        assert!(out.contains("if !(a < b && b != 0 || a == 0) {\n"));
        assert!(out.contains("box_set(inout x, -9223372036854775807 - 1)"));
    }

    #[test]
    fn preserves_line_comments_and_strings() {
        let src = "// header  \nfn main(){let s=\"a } // not comment  x\" // tail  \nprint_str(s)}";
        let out = assert_idempotent(src);
        assert!(out.starts_with("// header\n"));
        assert!(out.contains("\"a } // not comment  x\""));
        assert!(out.contains("    let s = \"a } // not comment  x\" // tail\n"));
        assert!(out.contains("    print_str(s)\n"));
    }

    #[test]
    fn preserves_block_comments_inline_and_multiline() {
        let src = "/* top\n  line two\n*/\nfn main(){let x=1/* mid */+2\n/* inside }\n  still comment */\nprint_int(x)}";
        let out = assert_idempotent(src);
        assert!(out.contains("/* top\n line two\n */\n"));
        assert!(out.contains("let x = 1 /* mid */ + 2\n"));
        assert!(out.contains("/* inside }\n     still comment */\n"));
    }

    #[test]
    fn formats_m2_and_m3_constructs() {
        let src = "struct Pair[A,B]{first:A,second:B}\nimpl[A,B] Pair[A,B]{fn first(self)->A{return self.first}}\ninterface Counter{fn get(self)->int;fn add(inout self,delta:int)}\nenum Choice[A,B]{Left(A),Right(B)}\nfn main(){let p=Pair[int,bool]{first:1,second:true}\nmatch Some(1){Some(v)=>print_int(v),None=>{}}\nscope |s|{s.spawn(||{print_int(1)})}\nselect {x=a.recv()=>{print_int(1)},default=>{print_int(0)}}\ndefer print_int(2)}";
        let out = assert_idempotent(src);
        assert!(out.contains("struct Pair[A, B] {\n    first: A,\n    second: B\n}\n"));
        assert!(out.contains("impl[A, B] Pair[A, B] {\n    fn first(self) -> A {\n        return self.first\n    }\n}\n"));
        assert!(out.contains(
            "interface Counter {\n    fn get(self) -> int;\n    fn add(inout self, delta: int)\n}\n"
        ));
        assert!(out.contains("enum Choice[A, B] {\n    Left(A),\n    Right(B)\n}\n"));
        assert!(out.contains("scope |s| {\n        s.spawn(|| {\n            print_int(1)\n        })\n    }\n"));
        assert!(out.contains("select {\n        x = a.recv() => {\n            print_int(1)\n        },\n        default => {\n            print_int(0)\n        }\n    }\n"));
        assert!(out.contains("    defer print_int(2)\n"));
    }

    #[test]
    fn formats_extern_and_test_blocks() {
        let src = "extern \"C\" fn external(x:int)->int\ntest \"works with } and //\"{let s=\"{ }\"\nassert(1==1)}\nfn main(){}";
        let out = assert_idempotent(src);
        assert!(out.contains("extern \"C\" fn external(x: int) -> int\n"));
        assert!(out.contains("test \"works with } and //\" {\n"));
        assert!(out.contains("    let s = \"{ }\"\n"));
        assert!(out.contains("    assert(1 == 1)\n"));
        assert!(out.ends_with("fn main() {}\n"));
    }

    #[test]
    fn empty_blocks_and_empty_input() {
        assert_eq!(fmt(""), "\n");
        assert_eq!(fmt("  \n\n\t\n"), "\n");
        assert_eq!(assert_idempotent("fn main(){}"), "fn main() {}\n");
        assert_eq!(assert_idempotent("fn f() { }"), "fn f() {}\n");
    }

    #[test]
    fn collapses_blank_lines_and_trailing_spaces() {
        let src = "fn a() {   \n\n\n\n    let x = 1   \n\n\n}\n\n\nfn b() {}";
        let out = assert_idempotent(src);
        assert_eq!(out, "fn a() {\n    let x = 1\n}\n\nfn b() {}\n");
        assert!(!out.contains("\n\n\n"));
    }

    #[test]
    fn separates_adjacent_statements_and_declarations() {
        let out = assert_idempotent(
            "fn main(){var b=box_new(3) while true{let x=b continue}\nb=box_new(4)\nprint_int(box_get(b))}\nfn helper(){}",
        );
        assert!(out.contains("    var b = box_new(3)\n"));
        assert!(out.contains("    while true {\n"));
        assert!(out.contains("        let x = b\n"));
        assert!(out.contains("        continue\n"));
        assert!(out.contains("\nfn helper() {}\n"));
    }

    #[test]
    fn invalid_source_reports_error() {
        assert!(format_source("fn main() { let s = \"oops }").is_err());
        assert!(format_source("/* unterminated").is_err());
        assert!(format_source("fn main() {").is_err());
        assert!(format_source("fn main() }").is_err());
    }

    fn find_fixtures_dir() -> Option<PathBuf> {
        let rel = Path::new(".cursor/skills/verify-loom/fixtures");
        if let Some(m) = option_env!("CARGO_MANIFEST_DIR") {
            let p = PathBuf::from(m).join(rel);
            if p.is_dir() {
                return Some(p);
            }
        }
        let mut dir = std::env::current_dir().ok()?;
        for _ in 0..8 {
            let p = dir.join(rel);
            if p.is_dir() {
                return Some(p);
            }
            if !dir.pop() {
                break;
            }
        }
        None
    }

    #[test]
    fn all_real_fixtures_format_idempotently() {
        let dir = find_fixtures_dir().expect("fixture directory not found");
        let mut files = Vec::new();
        collect_lm_files(&dir, &mut files).unwrap();
        assert!(files.len() >= 80, "expected real Loom fixtures, got {}", files.len());
        for path in files {
            let src = fs::read_to_string(&path).unwrap();
            let once = format_source(&src)
                .unwrap_or_else(|e| panic!("format failed for {}: {}", path.display(), e));
            let twice = format_source(&once)
                .unwrap_or_else(|e| panic!("reformat failed for {}: {}", path.display(), e));
            assert_eq!(once, twice, "not idempotent for {}", path.display());
            assert!(once.ends_with('\n'), "missing trailing newline for {}", path.display());
            assert!(!once.contains("\n\n\n"), "too many blank lines for {}", path.display());
            for (n, line) in once.lines().enumerate() {
                assert!(
                    line.trim_end() == line,
                    "trailing whitespace at {}:{}",
                    path.display(),
                    n + 1
                );
                let indent = line.len() - line.trim_start_matches(' ').len();
                assert_eq!(
                    indent % 4,
                    0,
                    "non-4-space indentation at {}:{}",
                    path.display(),
                    n + 1
                );
            }
        }
    }

    #[test]
    fn cmd_fmt_check_and_directory_modes() {
        let dir = temp_dir("cmd");
        let nested = dir.join("nested");
        fs::create_dir_all(&nested).unwrap();
        let a = dir.join("a.lm");
        let b = nested.join("b.lm");
        let other = nested.join("ignore.txt");
        fs::write(&a, "fn main(){let x=1+2}").unwrap();
        fs::write(&b, "fn helper() {}\n").unwrap();
        fs::write(&other, "fn not_loom(){}\n").unwrap();

        let check_args = vec![
            "--check".to_string(),
            dir.to_string_lossy().to_string(),
        ];
        assert_eq!(fmt_main(&check_args).unwrap(), 1);
        assert_eq!(fs::read_to_string(&a).unwrap(), "fn main(){let x=1+2}");

        let write_args = vec![dir.to_string_lossy().to_string()];
        assert_eq!(fmt_main(&write_args).unwrap(), 0);
        assert_eq!(fs::read_to_string(&a).unwrap(), "fn main() {\n    let x = 1 + 2\n}\n");
        assert_eq!(fs::read_to_string(&b).unwrap(), "fn helper() {}\n");
        assert_eq!(fs::read_to_string(&other).unwrap(), "fn not_loom(){}\n");

        assert_eq!(fmt_main(&check_args).unwrap(), 0);
        assert_eq!(fmt_main(&[]).unwrap_err().contains("usage"), true);
        assert_eq!(
            fmt_main(&["--bogus".to_string(), a.to_string_lossy().to_string()]).unwrap_err().contains("unknown option"),
            true
        );
        assert_eq!(
            fmt_main(&[dir.join("missing.lm").to_string_lossy().to_string()]).unwrap_err().contains("does not exist"),
            true
        );

        let _ = fs::remove_dir_all(&dir);
    }
}

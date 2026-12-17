//! JavaScript-to-Mantlescript emulation front end.
//!
//! This module does **not** implement JavaScript. It tokenizes page script text
//! and recognizes a bounded set of JavaScript source patterns, lowering each
//! recognized pattern into Mantlescript operations ([`Stmt`]). Anything outside
//! that set is recorded as [`Stmt::Unemulated`] with a reason and is skipped at
//! run time. There is no JavaScript parser, bytecode, JIT, object model,
//! prototype chain, coercion table or standard library here.

use std::fmt;
#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Num(f64),
    Str(String),
    Ident(String),
    Punct(&'static str),
    /// A construct the tokenizer itself cannot represent.
    Unsupported(String),
    Newline,
    Eof,
}

const PUNCTS: &[&str] = &[
    "===", "!==", "=>", "==", "!=", "<=", ">=", "&&", "||", "++", "--", "+=", "-=", "*=", "/=",
    "{", "}", "(", ")", "[", "]", ";", ",", ".", "=", "<", ">", "+", "-", "*", "/", "%", "!",
];

fn regex_allowed(previous: Option<&Tok>) -> bool {
    match previous {
        None | Some(Tok::Newline) => true,
        Some(Tok::Punct(p)) => !matches!(*p, ")" | "]"),
        Some(Tok::Ident(word)) => matches!(
            word.as_str(),
            "return" | "typeof" | "case" | "in" | "of" | "new" | "delete" | "void" | "do" | "else"
        ),
        _ => false,
    }
}

pub fn tokenize(source: &str) -> Vec<Tok> {
    let chars: Vec<char> = source.chars().collect();
    let mut out: Vec<Tok> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' {
            if out.last() != Some(&Tok::Newline) {
                out.push(Tok::Newline);
            }
            i += 1;
            continue;
        }
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                if chars[i] == '\n' && out.last() != Some(&Tok::Newline) {
                    out.push(Tok::Newline);
                }
                i += 1;
            }
            i = (i + 2).min(chars.len());
            continue;
        }
        if c == '/' && regex_allowed(out.last()) {
            let start = i;
            i += 1;
            let mut class = false;
            while i < chars.len() && chars[i] != '\n' && (class || chars[i] != '/') {
                if chars[i] == '\\' {
                    i += 1;
                } else if chars[i] == '[' {
                    class = true;
                } else if chars[i] == ']' {
                    class = false;
                }
                i += 1;
            }
            i = (i + 1).min(chars.len());
            while i < chars.len() && chars[i].is_ascii_alphabetic() {
                i += 1;
            }
            let literal: String = chars[start..i].iter().collect();
            out.push(Tok::Unsupported(format!(
                "regular expression literal {literal}"
            )));
            continue;
        }
        if c == '`' {
            i += 1;
            while i < chars.len() && chars[i] != '`' {
                if chars[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i = (i + 1).min(chars.len());
            out.push(Tok::Unsupported("template literal".into()));
            continue;
        }
        if c == '\'' || c == '"' {
            i += 1;
            let mut value = String::new();
            let mut terminated = false;
            while i < chars.len() {
                let d = chars[i];
                if d == c {
                    terminated = true;
                    i += 1;
                    break;
                }
                if d == '\n' {
                    break;
                }
                if d == '\\' {
                    i += 1;
                    let Some(&e) = chars.get(i) else { break };
                    match e {
                        'n' => value.push('\n'),
                        't' => value.push('\t'),
                        'r' => value.push('\r'),
                        '\n' => {}
                        'u' => {
                            let hex: String =
                                chars.get(i + 1..i + 5).unwrap_or(&[]).iter().collect();
                            if let Some(ch) =
                                u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
                            {
                                value.push(ch);
                            }
                            i += 4;
                        }
                        other => value.push(other),
                    }
                    i += 1;
                    continue;
                }
                value.push(d);
                i += 1;
            }
            if terminated {
                out.push(Tok::Str(value));
            } else {
                out.push(Tok::Unsupported("unterminated string literal".into()));
            }
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(char::is_ascii_digit)) {
            let start = i;
            if c == '0' && matches!(chars.get(i + 1), Some('x' | 'X')) {
                i += 2;
                while i < chars.len() && chars[i].is_ascii_hexdigit() {
                    i += 1;
                }
                let hex: String = chars[start + 2..i].iter().collect();
                out.push(Tok::Num(u64::from_str_radix(&hex, 16).unwrap_or(0) as f64));
                continue;
            }
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            if matches!(chars.get(i), Some('e' | 'E')) {
                i += 1;
                if matches!(chars.get(i), Some('+' | '-')) {
                    i += 1;
                }
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
            }
            let text: String = chars[start..i].iter().collect();
            out.push(Tok::Num(text.parse().unwrap_or(f64::NAN)));
            continue;
        }
        if c.is_alphabetic() || c == '_' || c == '$' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '$')
            {
                i += 1;
            }
            out.push(Tok::Ident(chars[start..i].iter().collect()));
            continue;
        }
        let rest: String = chars[i..chars.len().min(i + 3)].iter().collect();
        if let Some(p) = PUNCTS.iter().find(|p| rest.starts_with(**p)) {
            out.push(Tok::Punct(p));
            i += p.len();
            continue;
        }
        out.push(Tok::Unsupported(format!("operator or character '{c}'")));
        i += 1;
    }
    out.push(Tok::Eof);
    out
}

// ---------------------------------------------------------------------------
// Mantlescript operations lowered from recognized JavaScript patterns.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Number(f64),
    Str(String),
    Bool(bool),
    Null,
    Undefined,
    Var(String),
    Unary(&'static str, Box<Expr>),
    Binary(&'static str, Box<Expr>, Box<Expr>),
    /// Property read such as `el.textContent`, `document.title`, `event.target`.
    Member(Box<Expr>, String),
    /// Call such as `document.getElementById("x")` or `Number(x)`.
    Call(Box<Expr>, Vec<Expr>),
    /// `function () { ... }` used as an event listener.
    Listener(Vec<Stmt>),
}

impl fmt::Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Expr::Number(n) => write!(f, "{}", crate::format_number(*n)),
            Expr::Str(s) => write!(f, "{s:?}"),
            Expr::Bool(b) => write!(f, "{b}"),
            Expr::Null => write!(f, "null"),
            Expr::Undefined => write!(f, "undefined"),
            Expr::Var(name) => write!(f, "{name}"),
            Expr::Unary(op, e) => write!(f, "{op}{e}"),
            Expr::Binary(op, a, b) => write!(f, "({a} {op} {b})"),
            Expr::Member(base, name) => write!(f, "{base}.{name}"),
            Expr::Call(callee, args) => {
                write!(f, "{callee}(")?;
                for (index, arg) in args.iter().enumerate() {
                    if index > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{arg}")?;
                }
                write!(f, ")")
            }
            Expr::Listener(body) => write!(f, "listener[{} ops]", body.len()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    /// Declare or assign a script binding.
    Bind {
        name: String,
        value: Expr,
        declare: bool,
    },
    AssignMember {
        object: Expr,
        property: String,
        value: Expr,
    },
    /// Evaluate an expression for its effect (usually a call).
    Eval(Expr),
    If {
        cond: Expr,
        then_body: Vec<Stmt>,
        else_body: Vec<Stmt>,
    },
    While {
        cond: Expr,
        body: Vec<Stmt>,
    },
    For {
        init: Option<Box<Stmt>>,
        cond: Option<Expr>,
        step: Option<Box<Stmt>>,
        body: Vec<Stmt>,
    },
    Function {
        name: String,
        params: Vec<String>,
        body: Vec<Stmt>,
    },
    Return(Option<Expr>),
    /// Recognized as JavaScript, but not emulated. Never executed.
    Unemulated {
        snippet: String,
        reason: String,
    },
}

fn indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push_str("  ");
    }
}

/// Render lowered operations as a readable Mantlescript listing.
pub fn format_program(program: &[Stmt]) -> String {
    let mut out = String::new();
    format_block(program, 0, &mut out);
    out
}

fn format_block(body: &[Stmt], depth: usize, out: &mut String) {
    for stmt in body {
        indent(out, depth);
        match stmt {
            Stmt::Bind {
                name,
                value,
                declare,
            } => {
                let op = if *declare { "bind" } else { "set" };
                out.push_str(&format!("{op} {name} = {value}\n"));
            }
            Stmt::AssignMember {
                object,
                property,
                value,
            } => {
                out.push_str(&format!("set-property {object}.{property} = {value}\n"));
            }
            Stmt::Eval(expr) => out.push_str(&format!("eval {expr}\n")),
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                out.push_str(&format!("if {cond}\n"));
                format_block(then_body, depth + 1, out);
                if !else_body.is_empty() {
                    indent(out, depth);
                    out.push_str("else\n");
                    format_block(else_body, depth + 1, out);
                }
            }
            Stmt::While { cond, body } => {
                out.push_str(&format!("while {cond}\n"));
                format_block(body, depth + 1, out);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                out.push_str("for\n");
                if let Some(init) = init {
                    format_block(std::slice::from_ref(init), depth + 1, out);
                }
                if let Some(cond) = cond {
                    indent(out, depth + 1);
                    out.push_str(&format!("condition {cond}\n"));
                }
                format_block(body, depth + 1, out);
                if let Some(step) = step {
                    format_block(std::slice::from_ref(step), depth + 1, out);
                }
            }
            Stmt::Function { name, params, body } => {
                out.push_str(&format!("function {name}({})\n", params.join(", ")));
                format_block(body, depth + 1, out);
            }
            Stmt::Return(value) => match value {
                Some(value) => out.push_str(&format!("return {value}\n")),
                None => out.push_str("return\n"),
            },
            Stmt::Unemulated { snippet, reason } => {
                out.push_str(&format!("UNEMULATED {snippet:?}: {reason}\n"));
            }
        }
    }
}

#[derive(Debug)]
struct LowerError {
    reason: String,
}

impl LowerError {
    fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
}

type Lowered<T> = Result<T, LowerError>;

const UNSUPPORTED_KEYWORDS: &[(&str, &str)] = &[
    ("var", ""),
    ("class", "class declarations"),
    ("async", "async functions/await"),
    ("await", "async functions/await"),
    ("yield", "generators"),
    ("try", "exception handling"),
    ("throw", "exception handling"),
    ("switch", "switch statements"),
    ("do", "do/while loops"),
    ("import", "modules"),
    ("export", "modules"),
    ("with", "with statements"),
    ("new", "constructors"),
    ("typeof", "typeof"),
    ("delete", "delete"),
    ("debugger", "debugger"),
];

struct Lowerer {
    toks: Vec<Tok>,
    pos: usize,
}

/// Lower JavaScript source text into Mantlescript operations.
pub fn lower(source: &str) -> Vec<Stmt> {
    let mut lowerer = Lowerer {
        toks: tokenize(source),
        pos: 0,
    };
    lowerer.statements(false)
}

impl Lowerer {
    fn peek(&self) -> &Tok {
        self.skip_newlines_ref()
    }

    fn skip_newlines_ref(&self) -> &Tok {
        let mut i = self.pos;
        while self.toks[i] == Tok::Newline {
            i += 1;
        }
        &self.toks[i]
    }

    fn skip_newlines(&mut self) {
        while self.toks[self.pos] == Tok::Newline {
            self.pos += 1;
        }
    }

    fn next(&mut self) -> Tok {
        self.skip_newlines();
        let tok = self.toks[self.pos].clone();
        if tok != Tok::Eof {
            self.pos += 1;
        }
        tok
    }

    fn at_punct(&self, p: &str) -> bool {
        matches!(self.peek(), Tok::Punct(q) if *q == p)
    }

    fn eat_punct(&mut self, p: &str) -> bool {
        if self.at_punct(p) {
            self.next();
            true
        } else {
            false
        }
    }

    fn expect_punct(&mut self, p: &str) -> Lowered<()> {
        if self.eat_punct(p) {
            Ok(())
        } else {
            Err(LowerError::new(format!("expected '{p}'")))
        }
    }

    fn at_keyword(&self, word: &str) -> bool {
        matches!(self.peek(), Tok::Ident(w) if w == word)
    }

    fn statements(&mut self, in_block: bool) -> Vec<Stmt> {
        let mut out = Vec::new();
        loop {
            self.skip_newlines();
            match &self.toks[self.pos] {
                Tok::Eof => break,
                Tok::Punct("}") if in_block => {
                    self.pos += 1;
                    break;
                }
                Tok::Punct(";") => {
                    self.pos += 1;
                    continue;
                }
                _ => {}
            }
            let start = self.pos;
            match self.statement() {
                Ok(stmt) => out.push(stmt),
                Err(error) => {
                    let snippet = self.recover(start, in_block);
                    out.push(Stmt::Unemulated {
                        snippet,
                        reason: error.reason,
                    });
                }
            }
        }
        out
    }

    /// Skip the rest of the failed statement and return its source-like text.
    fn recover(&mut self, start: usize, in_block: bool) -> String {
        let mut i = start;
        let mut depth = 0i32;
        while i < self.toks.len() {
            match &self.toks[i] {
                Tok::Eof => break,
                Tok::Punct("{") | Tok::Punct("(") | Tok::Punct("[") => depth += 1,
                Tok::Punct("}") if depth == 0 => {
                    // End of the enclosing block; leave it for the block parser.
                    if in_block {
                        break;
                    }
                }
                Tok::Punct("}") | Tok::Punct(")") | Tok::Punct("]") => depth -= 1,
                Tok::Punct(";") if depth <= 0 => {
                    i += 1;
                    break;
                }
                Tok::Newline if depth <= 0 => {
                    // A statement continues onto the next line only if a brace block follows.
                    let mut look = i;
                    while look < self.toks.len() && self.toks[look] == Tok::Newline {
                        look += 1;
                    }
                    if self.toks.get(look) != Some(&Tok::Punct("{")) {
                        break;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        let snippet = render_tokens(&self.toks[start..i]);
        self.pos = i.max(start + 1).min(self.toks.len() - 1);
        snippet
    }

    fn block_or_statement(&mut self) -> Lowered<Vec<Stmt>> {
        if self.eat_punct("{") {
            Ok(self.statements(true))
        } else {
            let start = self.pos;
            match self.statement() {
                Ok(stmt) => Ok(vec![stmt]),
                Err(error) => {
                    let snippet = self.recover(start, false);
                    Ok(vec![Stmt::Unemulated {
                        snippet,
                        reason: error.reason,
                    }])
                }
            }
        }
    }

    fn statement(&mut self) -> Lowered<Stmt> {
        self.skip_newlines();
        if let Tok::Unsupported(reason) = self.toks[self.pos].clone() {
            return Err(LowerError::new(format!("{reason} is not emulated")));
        }
        if let Tok::Ident(word) = self.toks[self.pos].clone() {
            match word.as_str() {
                "let" | "const" | "var" => return self.declaration(),
                "function" => return self.function_declaration(),
                "if" => return self.if_statement(),
                "while" => return self.while_statement(),
                "for" => return self.for_statement(),
                "return" => return self.return_statement(),
                other => {
                    if let Some((_, what)) = UNSUPPORTED_KEYWORDS.iter().find(|(k, _)| *k == other)
                        && !what.is_empty()
                    {
                        return Err(LowerError::new(format!("{what} are not emulated")));
                    }
                }
            }
        }
        if self.at_punct("{") {
            self.next();
            let body = self.statements(true);
            return Ok(if body.len() == 1 {
                body.into_iter().next().unwrap()
            } else {
                Stmt::Eval(Expr::Undefined)
            });
        }
        // Expression statement or assignment.
        let target = self.expression()?;
        let assign = match self.peek() {
            Tok::Punct(p @ ("=" | "+=" | "-=" | "*=" | "/=")) => Some(*p),
            _ => None,
        };
        if let Some(op) = assign {
            self.next();
            let mut value = self.expression()?;
            if op != "=" {
                let binary = match op {
                    "+=" => "+",
                    "-=" => "-",
                    "*=" => "*",
                    _ => "/",
                };
                value = Expr::Binary(binary, Box::new(target.clone()), Box::new(value));
            }
            self.end_statement()?;
            return match target {
                Expr::Var(name) => Ok(Stmt::Bind {
                    name,
                    value,
                    declare: false,
                }),
                Expr::Member(object, property) => Ok(Stmt::AssignMember {
                    object: *object,
                    property,
                    value,
                }),
                _ => Err(LowerError::new("unsupported assignment target")),
            };
        }
        if matches!(self.peek(), Tok::Punct("++" | "--")) {
            let op = if self.at_punct("++") { "+" } else { "-" };
            self.next();
            self.end_statement()?;
            let Expr::Var(name) = target.clone() else {
                return Err(LowerError::new("unsupported increment target"));
            };
            return Ok(Stmt::Bind {
                name,
                value: Expr::Binary(op, Box::new(target), Box::new(Expr::Number(1.0))),
                declare: false,
            });
        }
        self.end_statement()?;
        Ok(Stmt::Eval(target))
    }

    fn end_statement(&mut self) -> Lowered<()> {
        // Semicolons, newlines, block ends and EOF terminate a statement.
        let mut i = self.pos;
        if self.toks[i] == Tok::Punct(";") {
            self.pos += 1;
            return Ok(());
        }
        while i < self.toks.len() && self.toks[i] == Tok::Newline {
            i += 1;
        }
        match &self.toks[i] {
            Tok::Eof | Tok::Punct("}") => Ok(()),
            _ if i > self.pos => Ok(()),
            other => Err(LowerError::new(format!(
                "unexpected {} after statement",
                describe(other)
            ))),
        }
    }

    fn identifier(&mut self) -> Lowered<String> {
        match self.next() {
            Tok::Ident(name) => Ok(name),
            other => Err(LowerError::new(format!(
                "expected identifier, found {}",
                describe(&other)
            ))),
        }
    }

    fn declaration(&mut self) -> Lowered<Stmt> {
        self.next();
        let name = self.identifier()?;
        let value = if self.eat_punct("=") {
            self.expression()?
        } else {
            Expr::Undefined
        };
        if self.at_punct(",") {
            return Err(LowerError::new(
                "multiple declarators in one declaration are not emulated",
            ));
        }
        self.end_statement()?;
        Ok(Stmt::Bind {
            name,
            value,
            declare: true,
        })
    }

    fn function_declaration(&mut self) -> Lowered<Stmt> {
        self.next();
        let name = self.identifier()?;
        let params = self.parameters()?;
        self.expect_punct("{")?;
        let body = self.statements(true);
        Ok(Stmt::Function { name, params, body })
    }

    fn parameters(&mut self) -> Lowered<Vec<String>> {
        self.expect_punct("(")?;
        let mut params = Vec::new();
        if !self.eat_punct(")") {
            loop {
                params.push(self.identifier()?);
                if self.eat_punct(")") {
                    break;
                }
                self.expect_punct(",")?;
                if self.eat_punct(")") {
                    break;
                }
            }
        }
        Ok(params)
    }

    fn parenthesized(&mut self) -> Lowered<Expr> {
        self.expect_punct("(")?;
        let expr = self.expression()?;
        self.expect_punct(")")?;
        Ok(expr)
    }

    fn if_statement(&mut self) -> Lowered<Stmt> {
        self.next();
        let cond = self.parenthesized()?;
        let then_body = self.block_or_statement()?;
        let mut else_body = Vec::new();
        if self.at_keyword("else") {
            self.next();
            else_body = if self.at_keyword("if") {
                vec![self.if_statement()?]
            } else {
                self.block_or_statement()?
            };
        }
        Ok(Stmt::If {
            cond,
            then_body,
            else_body,
        })
    }

    fn while_statement(&mut self) -> Lowered<Stmt> {
        self.next();
        let cond = self.parenthesized()?;
        let body = self.block_or_statement()?;
        Ok(Stmt::While { cond, body })
    }

    fn for_statement(&mut self) -> Lowered<Stmt> {
        self.next();
        self.expect_punct("(")?;
        if matches!(self.peek(), Tok::Ident(w) if w == "let" || w == "const" || w == "var") {
            // handled below
        }
        let init = if self.eat_punct(";") {
            None
        } else {
            let stmt = self.statement()?; // consumes trailing ';'
            if matches!(
                self.toks.get(self.pos.wrapping_sub(1)),
                Some(Tok::Punct(";"))
            ) {
                // ok
            }
            Some(Box::new(stmt))
        };
        let cond = if self.at_punct(";") {
            None
        } else {
            Some(self.expression()?)
        };
        self.expect_punct(";")?;
        let step = if self.at_punct(")") {
            None
        } else {
            let target = self.expression()?;
            let stmt = if let Some(op) = match self.peek() {
                Tok::Punct(p @ ("=" | "+=" | "-=")) => Some(*p),
                _ => None,
            } {
                self.next();
                let mut value = self.expression()?;
                if op != "=" {
                    value = Expr::Binary(
                        if op == "+=" { "+" } else { "-" },
                        Box::new(target.clone()),
                        Box::new(value),
                    );
                }
                match target {
                    Expr::Var(name) => Stmt::Bind {
                        name,
                        value,
                        declare: false,
                    },
                    _ => return Err(LowerError::new("unsupported for-loop step")),
                }
            } else if matches!(self.peek(), Tok::Punct("++" | "--")) {
                let op = if self.at_punct("++") { "+" } else { "-" };
                self.next();
                match target.clone() {
                    Expr::Var(name) => Stmt::Bind {
                        name,
                        value: Expr::Binary(op, Box::new(target), Box::new(Expr::Number(1.0))),
                        declare: false,
                    },
                    _ => return Err(LowerError::new("unsupported for-loop step")),
                }
            } else {
                Stmt::Eval(target)
            };
            Some(Box::new(stmt))
        };
        self.expect_punct(")")?;
        let body = self.block_or_statement()?;
        Ok(Stmt::For {
            init,
            cond,
            step,
            body,
        })
    }

    fn return_statement(&mut self) -> Lowered<Stmt> {
        self.next();
        let mut i = self.pos;
        let newline = self.toks[i] == Tok::Newline;
        while self.toks[i] == Tok::Newline {
            i += 1;
        }
        if newline || matches!(self.toks[i], Tok::Punct(";") | Tok::Punct("}") | Tok::Eof) {
            return Ok(Stmt::Return(None));
        }
        let value = self.expression()?;
        self.end_statement()?;
        Ok(Stmt::Return(Some(value)))
    }

    // Expression grammar, lowest precedence first.
    fn expression(&mut self) -> Lowered<Expr> {
        self.logical_or()
    }

    fn binary_level(
        &mut self,
        ops: &[&'static str],
        mut next: impl FnMut(&mut Self) -> Lowered<Expr>,
    ) -> Lowered<Expr> {
        let mut left = next(self)?;
        loop {
            let op = match self.peek() {
                Tok::Punct(p) if ops.contains(p) => *p,
                _ => break,
            };
            self.next();
            let right = next(self)?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn logical_or(&mut self) -> Lowered<Expr> {
        self.binary_level(&["||"], Self::logical_and)
    }
    fn logical_and(&mut self) -> Lowered<Expr> {
        self.binary_level(&["&&"], Self::equality)
    }
    fn equality(&mut self) -> Lowered<Expr> {
        self.binary_level(&["==", "!=", "===", "!=="], Self::comparison)
    }
    fn comparison(&mut self) -> Lowered<Expr> {
        self.binary_level(&["<", "<=", ">", ">="], Self::additive)
    }
    fn additive(&mut self) -> Lowered<Expr> {
        self.binary_level(&["+", "-"], Self::multiplicative)
    }
    fn multiplicative(&mut self) -> Lowered<Expr> {
        self.binary_level(&["*", "/", "%"], Self::unary)
    }

    fn unary(&mut self) -> Lowered<Expr> {
        if let Tok::Punct(p @ ("!" | "-" | "+")) = self.peek() {
            let op = *p;
            self.next();
            let operand = self.unary()?;
            return Ok(Expr::Unary(op, Box::new(operand)));
        }
        if matches!(self.peek(), Tok::Punct("++" | "--")) {
            return Err(LowerError::new(
                "prefix increment/decrement is not emulated",
            ));
        }
        self.postfix()
    }

    fn postfix(&mut self) -> Lowered<Expr> {
        let mut expr = self.primary()?;
        loop {
            // Member access does not cross newlines? It may.
            let save = self.pos;
            self.skip_newlines();
            if self.toks[self.pos] == Tok::Punct(".") {
                self.pos += 1;
                self.skip_newlines();
                let name = self.identifier()?;
                expr = Expr::Member(Box::new(expr), name);
            } else if self.toks[self.pos] == Tok::Punct("(") {
                self.pos += 1;
                let mut args = Vec::new();
                if !self.eat_punct(")") {
                    loop {
                        args.push(self.expression()?);
                        if self.eat_punct(")") {
                            break;
                        }
                        self.expect_punct(",")?;
                    }
                }
                expr = Expr::Call(Box::new(expr), args);
            } else if self.toks[self.pos] == Tok::Punct("[") {
                return Err(LowerError::new("indexed property access is not emulated"));
            } else {
                self.pos = save;
                break;
            }
        }
        Ok(expr)
    }

    fn primary(&mut self) -> Lowered<Expr> {
        match self.next() {
            Tok::Num(n) => Ok(Expr::Number(n)),
            Tok::Str(s) => Ok(Expr::Str(s)),
            Tok::Punct("(") => {
                let expr = self.expression()?;
                self.expect_punct(")")?;
                if self.at_punct("=>") {
                    return Err(LowerError::new(
                        "arrow functions are emulated only as addEventListener listeners",
                    ));
                }
                Ok(expr)
            }
            Tok::Ident(word) => match word.as_str() {
                "true" => Ok(Expr::Bool(true)),
                "false" => Ok(Expr::Bool(false)),
                "null" => Ok(Expr::Null),
                "undefined" => Ok(Expr::Undefined),
                "function" => self.function_expression(),
                other
                    if UNSUPPORTED_KEYWORDS
                        .iter()
                        .any(|(k, what)| *k == other && !what.is_empty()) =>
                {
                    Err(LowerError::new(format!("'{other}' is not emulated")))
                }
                _ => Ok(Expr::Var(word)),
            },
            Tok::Unsupported(reason) => Err(LowerError::new(format!("{reason} is not emulated"))),
            other => Err(LowerError::new(format!("unexpected {}", describe(&other)))),
        }
    }

    fn function_expression(&mut self) -> Lowered<Expr> {
        self.parameters()?;
        self.expect_punct("{")?;
        Ok(Expr::Listener(self.statements(true)))
    }
}

fn describe(tok: &Tok) -> String {
    match tok {
        Tok::Num(n) => format!("number {n}"),
        Tok::Str(s) => format!("string {s:?}"),
        Tok::Ident(s) => format!("'{s}'"),
        Tok::Punct(p) => format!("'{p}'"),
        Tok::Unsupported(reason) => reason.clone(),
        Tok::Newline => "end of line".into(),
        Tok::Eof => "end of script".into(),
    }
}

fn render_tokens(toks: &[Tok]) -> String {
    let mut out = String::new();
    for tok in toks {
        let piece = match tok {
            Tok::Num(n) => crate::format_number(*n),
            Tok::Str(s) => format!("{s:?}"),
            Tok::Ident(s) => s.clone(),
            Tok::Punct(p) => (*p).to_owned(),
            Tok::Unsupported(reason) => format!("<{reason}>"),
            Tok::Newline => " ".into(),
            Tok::Eof => String::new(),
        };
        if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
        out.push_str(&piece);
    }
    let out = out.trim().to_owned();
    if out.chars().count() > 80 {
        format!("{}...", out.chars().take(77).collect::<String>())
    } else {
        out
    }
}

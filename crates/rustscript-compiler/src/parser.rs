use crate::{
    CompileLimits, Diagnostic,
    lexer::{Kind, Token},
};
use rustscript_vm::bytecode::{Constant, Span, Type};

pub(crate) struct Ast {
    pub functions: Vec<Function>,
    pub statements: Vec<Stmt>,
}
pub(crate) struct Function {
    pub name: String,
    pub params: Vec<(String, Type, Span)>,
    pub result: Option<Type>,
    pub is_async: bool,
    pub body: Stmt,
    pub span: Span,
}
pub(crate) struct Stmt {
    pub kind: Statement,
    pub span: Span,
}
pub(crate) enum Statement {
    Block(Vec<Stmt>),
    Variable {
        name: String,
        mutable: bool,
        ty: Option<Type>,
        value: Expr,
    },
    Expr(Expr),
    If {
        condition: Expr,
        yes: Box<Stmt>,
        no: Option<Box<Stmt>>,
    },
    While {
        condition: Expr,
        body: Box<Stmt>,
    },
    For {
        init: Option<Box<Stmt>>,
        condition: Option<Expr>,
        update: Option<Expr>,
        body: Box<Stmt>,
    },
    Return(Option<Expr>),
    Empty,
}
pub(crate) struct Expr {
    pub kind: Expression,
    pub span: Span,
    depth: usize,
}
pub(crate) enum Expression {
    Literal(Constant),
    Name(String),
    Array(Vec<Expr>),
    Record(Vec<(String, Expr)>),
    Unary(String, Box<Expr>),
    Binary(String, Box<Expr>, Box<Expr>),
    Assign(String, Box<Expr>, Box<Expr>),
    Update(String, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    Index(Box<Expr>, Box<Expr>),
    Field(Box<Expr>, String),
}
impl Expr {
    pub(crate) fn new(kind: Expression, span: Span, limit: usize) -> Result<Self, Diagnostic> {
        use Expression::*;
        let depth = 1 + match &kind {
            Literal(_) | Name(_) => 0,
            Array(v) => v.iter().map(|e| e.depth).max().unwrap_or(0),
            Record(v) => v.iter().map(|(_, e)| e.depth).max().unwrap_or(0),
            Unary(_, e) | Field(e, _) | Update(_, e) => e.depth,
            Binary(_, a, b) | Assign(_, a, b) | Index(a, b) => a.depth.max(b.depth),
            Call(c, args) => c.depth.max(args.iter().map(|e| e.depth).max().unwrap_or(0)),
        };
        if depth > limit {
            return Err(Diagnostic::new(span, "expression nesting limit exceeded"));
        }
        Ok(Self { kind, span, depth })
    }
}

pub(crate) fn parse(tokens: Vec<Token>, limits: CompileLimits) -> Result<Ast, Diagnostic> {
    let mut p = Parser {
        tokens,
        pos: 0,
        limits,
        depth: 0,
    };
    let mut ast = Ast {
        functions: vec![],
        statements: vec![],
    };
    while !matches!(p.current().kind, Kind::Eof) {
        if p.at("function") || p.at("async") {
            if ast.functions.len() >= limits.max_functions {
                return Err(p.error("function limit exceeded"));
            }
            ast.functions.push(p.function()?);
        } else {
            ast.statements.push(p.statement()?);
        }
    }
    Ok(ast)
}
struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    limits: CompileLimits,
    depth: usize,
}
impl Parser {
    fn current(&self) -> &Token {
        &self.tokens[self.pos]
    }
    fn at(&self, s: &str) -> bool {
        match &self.current().kind {
            Kind::Ident(v) | Kind::Symbol(v) => v == s,
            _ => false,
        }
    }
    fn take(&mut self, s: &str) -> bool {
        if self.at(s) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, s: &str) -> Result<(), Diagnostic> {
        if self.take(s) {
            Ok(())
        } else {
            Err(self.error(format!("expected '{s}'")))
        }
    }
    fn error(&self, message: impl Into<String>) -> Diagnostic {
        Diagnostic::new(self.current().span, message)
    }
    fn enter(&mut self) -> Result<(), Diagnostic> {
        if self.depth >= self.limits.max_nesting {
            return Err(self.error("syntax nesting limit exceeded"));
        }
        self.depth += 1;
        Ok(())
    }
    fn name(&mut self) -> Result<(String, Span), Diagnostic> {
        if let Kind::Ident(name) = &self.current().kind {
            if [
                "let",
                "const",
                "function",
                "async",
                "await",
                "return",
                "if",
                "else",
                "while",
                "for",
                "true",
                "false",
                "class",
                "new",
                "null",
                "undefined",
                "any",
                "break",
                "continue",
                "throw",
                "try",
                "catch",
                "import",
                "export",
                "this",
                "interface",
                "type",
                "var",
                "switch",
                "case",
                "do",
                "yield",
                "delete",
                "typeof",
                "instanceof",
                "in",
                "of",
            ]
            .contains(&name.as_str())
            {
                return Err(self.error(format!("'{name}' is reserved or unsupported")));
            }
            let result = (name.clone(), self.current().span);
            self.pos += 1;
            Ok(result)
        } else {
            Err(self.error("expected identifier"))
        }
    }
    fn semicolon(&mut self) -> Result<(), Diagnostic> {
        if self.take(";") || self.at("}") || matches!(self.current().kind, Kind::Eof) {
            Ok(())
        } else {
            Err(self.error("expected ';' (automatic semicolon insertion is unsupported)"))
        }
    }
    fn function(&mut self) -> Result<Function, Diagnostic> {
        let start = self.current().span.start;
        let is_async = self.take("async");
        self.expect("function")?;
        let (name, _) = self.name()?;
        self.expect("(")?;
        let mut params = vec![];
        if !self.at(")") {
            loop {
                let (name, span) = self.name()?;
                self.expect(":")?;
                let ty = self.ty()?;
                params.push((name, ty, span));
                if !self.take(",") {
                    break;
                }
            }
        }
        self.expect(")")?;
        let result = if self.take(":") {
            Some(self.ty()?)
        } else {
            None
        };
        if !self.at("{") {
            return Err(self.error("function body must be a block"));
        }
        let body = self.statement()?;
        let end = body.span.end;
        Ok(Function {
            name,
            params,
            result,
            is_async,
            body,
            span: Span { start, end },
        })
    }
    fn ty(&mut self) -> Result<Type, Diagnostic> {
        self.enter()?;
        let mut ty = if self.take("number") {
            Type::Number
        } else if self.take("boolean") {
            Type::Boolean
        } else if self.take("string") {
            Type::String
        } else if self.take("void") {
            Type::Void
        } else if self.take("Task") {
            self.expect("<")?;
            let inner = self.ty()?;
            self.expect(">")?;
            Type::Task(Box::new(inner))
        } else if self.take("{") {
            let mut fields = vec![];
            while !self.at("}") {
                if fields.len() >= 1024 {
                    return Err(self.error("record property limit exceeded"));
                }
                let (name, span) = self.name()?;
                self.expect(":")?;
                let ty = self.ty()?;
                if fields.iter().any(|(n, _)| n == &name) {
                    return Err(Diagnostic::new(span, "duplicate record property"));
                }
                fields.push((name, ty));
                if !self.take(";") && !self.take(",") {
                    break;
                }
            }
            self.expect("}")?;
            fields.sort_by(|a, b| a.0.cmp(&b.0));
            Type::Record(fields)
        } else {
            return Err(self.error(
                "expected supported type: number, boolean, string, void, record, array, or Task<T>",
            ));
        };
        let mut arrays = 0;
        while self.take("[") {
            self.expect("]")?;
            arrays += 1;
            if arrays + self.depth >= self.limits.max_nesting {
                return Err(self.error("type nesting limit exceeded"));
            }
            ty = Type::Array(Box::new(ty));
        }
        self.depth -= 1;
        Ok(ty)
    }
    fn variable(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.current().span.start;
        let mutable = if self.take("let") {
            true
        } else {
            self.expect("const")?;
            false
        };
        let (name, _) = self.name()?;
        let ty = if self.take(":") {
            Some(self.ty()?)
        } else {
            None
        };
        self.expect("=")?;
        let value = self.expr(0)?;
        let end = value.span.end;
        Ok(Stmt {
            kind: Statement::Variable {
                name,
                mutable,
                ty,
                value,
            },
            span: Span { start, end },
        })
    }
    fn statement(&mut self) -> Result<Stmt, Diagnostic> {
        self.enter()?;
        let start = self.current().span.start;
        let kind = if self.take("{") {
            let mut statements = vec![];
            while !self.at("}") {
                if matches!(self.current().kind, Kind::Eof) {
                    return Err(self.error("unterminated block"));
                }
                statements.push(self.statement()?);
            }
            self.expect("}")?;
            Statement::Block(statements)
        } else if self.at("let") || self.at("const") {
            let s = self.variable()?;
            self.semicolon()?;
            s.kind
        } else if self.take("if") {
            self.expect("(")?;
            let condition = self.expr(0)?;
            self.expect(")")?;
            let yes = Box::new(self.statement()?);
            let no = if self.take("else") {
                Some(Box::new(self.statement()?))
            } else {
                None
            };
            Statement::If { condition, yes, no }
        } else if self.take("while") {
            self.expect("(")?;
            let condition = self.expr(0)?;
            self.expect(")")?;
            Statement::While {
                condition,
                body: Box::new(self.statement()?),
            }
        } else if self.take("for") {
            self.expect("(")?;
            let init = if self.at(";") {
                None
            } else if self.at("let") || self.at("const") {
                Some(Box::new(self.variable()?))
            } else {
                let e = self.expr(0)?;
                let span = e.span;
                Some(Box::new(Stmt {
                    kind: Statement::Expr(e),
                    span,
                }))
            };
            self.expect(";")?;
            let condition = if self.at(";") {
                None
            } else {
                Some(self.expr(0)?)
            };
            self.expect(";")?;
            let update = if self.at(")") {
                None
            } else {
                Some(self.expr(0)?)
            };
            self.expect(")")?;
            Statement::For {
                init,
                condition,
                update,
                body: Box::new(self.statement()?),
            }
        } else if self.take("return") {
            let value = if self.at(";") || self.at("}") || matches!(self.current().kind, Kind::Eof)
            {
                None
            } else {
                Some(self.expr(0)?)
            };
            self.semicolon()?;
            Statement::Return(value)
        } else if self.take(";") {
            Statement::Empty
        } else {
            let value = self.expr(0)?;
            self.semicolon()?;
            Statement::Expr(value)
        };
        self.depth -= 1;
        Ok(Stmt {
            kind,
            span: Span {
                start,
                end: self.tokens[self.pos.saturating_sub(1)].span.end,
            },
        })
    }
    fn expr(&mut self, min: u8) -> Result<Expr, Diagnostic> {
        self.enter()?;
        let token = self.current().clone();
        let mut lhs = if self.take("-") || self.take("!") || self.take("await") {
            let op = match token.kind {
                Kind::Ident(s) | Kind::Symbol(s) => s,
                _ => unreachable!(),
            };
            let value = self.expr(8)?;
            let span = Span {
                start: token.span.start,
                end: value.span.end,
            };
            Expr::new(
                Expression::Unary(op, Box::new(value)),
                span,
                self.limits.max_nesting,
            )?
        } else if self.take("(") {
            let value = self.expr(0)?;
            self.expect(")")?;
            value
        } else if self.take("[") {
            let mut items = vec![];
            while !self.at("]") {
                items.push(self.expr(0)?);
                if !self.take(",") {
                    break;
                }
            }
            self.expect("]")?;
            Expr::new(
                Expression::Array(items),
                Span {
                    start: token.span.start,
                    end: self.tokens[self.pos - 1].span.end,
                },
                self.limits.max_nesting,
            )?
        } else if self.take("{") {
            let mut fields = vec![];
            while !self.at("}") {
                if fields.len() >= 1024 {
                    return Err(self.error("record property limit exceeded"));
                }
                let (name, span) = self.name()?;
                if fields.iter().any(|(n, _)| n == &name) {
                    return Err(Diagnostic::new(span, "duplicate record property"));
                }
                let value = if self.take(":") {
                    self.expr(0)?
                } else {
                    Expr::new(
                        Expression::Name(name.clone()),
                        span,
                        self.limits.max_nesting,
                    )?
                };
                fields.push((name, value));
                if !self.take(",") {
                    break;
                }
            }
            self.expect("}")?;
            Expr::new(
                Expression::Record(fields),
                Span {
                    start: token.span.start,
                    end: self.tokens[self.pos - 1].span.end,
                },
                self.limits.max_nesting,
            )?
        } else {
            let kind = match token.kind {
                Kind::Number(n) => {
                    self.pos += 1;
                    Expression::Literal(Constant::Number(n))
                }
                Kind::String(s) => {
                    self.pos += 1;
                    Expression::Literal(Constant::String(s))
                }
                Kind::Ident(ref s) if s == "true" || s == "false" => {
                    self.pos += 1;
                    Expression::Literal(Constant::Boolean(s == "true"))
                }
                Kind::Ident(_) => {
                    let (name, _) = self.name()?;
                    Expression::Name(name)
                }
                _ => return Err(self.error("expected expression")),
            };
            Expr::new(kind, token.span, self.limits.max_nesting)?
        };
        loop {
            let start = lhs.span.start;
            if self.at("(") && min <= 9 {
                self.pos += 1;
                let mut args = vec![];
                while !self.at(")") {
                    args.push(self.expr(0)?);
                    if !self.take(",") {
                        break;
                    }
                }
                self.expect(")")?;
                lhs = Expr::new(
                    Expression::Call(Box::new(lhs), args),
                    Span {
                        start,
                        end: self.tokens[self.pos - 1].span.end,
                    },
                    self.limits.max_nesting,
                )?;
                continue;
            }
            if self.at("[") && min <= 9 {
                self.pos += 1;
                let index = self.expr(0)?;
                self.expect("]")?;
                lhs = Expr::new(
                    Expression::Index(Box::new(lhs), Box::new(index)),
                    Span {
                        start,
                        end: self.tokens[self.pos - 1].span.end,
                    },
                    self.limits.max_nesting,
                )?;
                continue;
            }
            if self.at(".") && min <= 9 {
                self.pos += 1;
                let (name, span) = self.name()?;
                lhs = Expr::new(
                    Expression::Field(Box::new(lhs), name),
                    Span {
                        start,
                        end: span.end,
                    },
                    self.limits.max_nesting,
                )?;
                continue;
            }
            if (self.at("++") || self.at("--")) && min <= 9 {
                let op = if self.take("++") {
                    "++"
                } else {
                    self.pos += 1;
                    "--"
                };
                lhs = Expr::new(
                    Expression::Update(op.into(), Box::new(lhs)),
                    Span {
                        start,
                        end: self.tokens[self.pos - 1].span.end,
                    },
                    self.limits.max_nesting,
                )?;
                continue;
            }
            let op = match &self.current().kind {
                Kind::Symbol(s) => s.clone(),
                _ => break,
            };
            let prec = match op.as_str() {
                "=" | "+=" | "-=" | "*=" | "/=" | "%=" => 1,
                "||" => 2,
                "&&" => 3,
                "==" | "!=" | "===" | "!==" => 4,
                "<" | "<=" | ">" | ">=" => 5,
                "+" | "-" => 6,
                "*" | "/" | "%" => 7,
                _ => break,
            };
            if prec < min {
                break;
            }
            self.pos += 1;
            let rhs = self.expr(if prec == 1 { prec } else { prec + 1 })?;
            let end = rhs.span.end;
            let kind = if prec == 1 {
                Expression::Assign(op, Box::new(lhs), Box::new(rhs))
            } else {
                Expression::Binary(op, Box::new(lhs), Box::new(rhs))
            };
            lhs = Expr::new(kind, Span { start, end }, self.limits.max_nesting)?;
        }
        self.depth -= 1;
        Ok(lhs)
    }
}

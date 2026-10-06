//! AST-level trailing host defaults; strings/comments cannot masquerade as calls.
use crate::{
    CompileLimits, Diagnostic,
    parser::{Ast, Expr, Expression, Statement, Stmt},
};
use rustscript_vm::bytecode::{Constant, HostSignature, Span, Type};
use std::cell::Cell;
use std::collections::HashMap;

pub(crate) fn apply(
    ast: &mut Ast,
    hosts: &[HostSignature],
    defaults: &[(String, Vec<Constant>)],
    limits: CompileLimits,
) -> Result<(), Diagnostic> {
    let mut map = HashMap::new();
    let mut bytes = 0usize;
    for (name, values) in defaults {
        let host = hosts
            .iter()
            .find(|h| &h.name == name)
            .ok_or_else(|| Diagnostic::new(Span::default(), "defaults require an existing host"))?;
        if values.len() > host.params.len() || map.contains_key(name.as_str()) {
            return Err(Diagnostic::new(
                Span::default(),
                "invalid or duplicate host defaults",
            ));
        }
        for (value, ty) in values
            .iter()
            .zip(&host.params[host.params.len() - values.len()..])
        {
            let valid = match (value, ty) {
                (Constant::Number(n), Type::Number) => n.is_finite(),
                (Constant::Boolean(_), Type::Boolean) => true,
                (Constant::String(s), Type::String) => {
                    bytes = bytes.saturating_add(s.len());
                    true
                }
                _ => false,
            };
            if !valid || bytes > limits.max_source_bytes {
                return Err(Diagnostic::new(
                    Span::default(),
                    "host default type or size mismatch",
                ));
            }
        }
        map.insert(name.as_str(), (host.params.len(), values.as_slice()));
    }
    let defaults = Defaults {
        values: map,
        expanded_bytes: Cell::new(0),
        maximum_bytes: limits.max_source_bytes,
    };
    for function in &mut ast.functions {
        statement(&mut function.body, &defaults, limits)?;
    }
    for stmt in &mut ast.statements {
        statement(stmt, &defaults, limits)?;
    }
    Ok(())
}
struct Defaults<'a> {
    values: HashMap<&'a str, (usize, &'a [Constant])>,
    expanded_bytes: Cell<usize>,
    maximum_bytes: usize,
}
fn path(expr: &Expr) -> Option<String> {
    match &expr.kind {
        Expression::Name(n) => Some(n.clone()),
        Expression::Field(e, n) => Some(format!("{}.{n}", path(e)?)),
        _ => None,
    }
}
fn expression(
    expr: &mut Expr,
    defaults: &Defaults<'_>,
    limits: CompileLimits,
) -> Result<(), Diagnostic> {
    match &mut expr.kind {
        Expression::Literal(_) | Expression::Name(_) => {}
        Expression::Array(items) => {
            for item in items {
                expression(item, defaults, limits)?;
            }
        }
        Expression::Record(items) => {
            for (_, item) in items {
                expression(item, defaults, limits)?;
            }
        }
        Expression::Unary(_, e) | Expression::Update(_, e) | Expression::Field(e, _) => {
            expression(e, defaults, limits)?
        }
        Expression::Binary(_, a, b) | Expression::Assign(_, a, b) | Expression::Index(a, b) => {
            expression(a, defaults, limits)?;
            expression(b, defaults, limits)?;
        }
        Expression::Call(callee, args) => {
            expression(callee, defaults, limits)?;
            for arg in args.iter_mut() {
                expression(arg, defaults, limits)?;
            }
            if let Some(name) = path(callee)
                && let Some((arity, values)) = defaults.values.get(name.as_str())
                && args.len() <= *arity
                && args.len() >= arity - values.len()
            {
                for value in &values[args.len() - (arity - values.len())..] {
                    let bytes = std::mem::size_of::<Expr>()
                        + if let Constant::String(s) = value {
                            s.len()
                        } else {
                            0
                        };
                    let total = defaults.expanded_bytes.get().saturating_add(bytes);
                    if total > defaults.maximum_bytes {
                        return Err(Diagnostic::new(
                            expr.span,
                            "expanded host defaults exceed compiler byte limit",
                        ));
                    }
                    defaults.expanded_bytes.set(total);
                    args.push(Expr::new(
                        Expression::Literal(value.clone()),
                        expr.span,
                        limits.max_nesting,
                    )?);
                }
            }
        }
    }
    Ok(())
}
fn statement(
    stmt: &mut Stmt,
    defaults: &Defaults<'_>,
    limits: CompileLimits,
) -> Result<(), Diagnostic> {
    match &mut stmt.kind {
        Statement::Block(items) => {
            for item in items {
                statement(item, defaults, limits)?;
            }
        }
        Statement::Variable { value, .. } | Statement::Expr(value) => {
            expression(value, defaults, limits)?
        }
        Statement::If { condition, yes, no } => {
            expression(condition, defaults, limits)?;
            statement(yes, defaults, limits)?;
            if let Some(no) = no {
                statement(no, defaults, limits)?;
            }
        }
        Statement::While { condition, body } => {
            expression(condition, defaults, limits)?;
            statement(body, defaults, limits)?;
        }
        Statement::For {
            init,
            condition,
            update,
            body,
        } => {
            if let Some(init) = init {
                statement(init, defaults, limits)?;
            }
            if let Some(condition) = condition {
                expression(condition, defaults, limits)?;
            }
            if let Some(update) = update {
                expression(update, defaults, limits)?;
            }
            statement(body, defaults, limits)?;
        }
        Statement::Return(value) => {
            if let Some(value) = value {
                expression(value, defaults, limits)?;
            }
        }
        Statement::Empty => {}
    }
    Ok(())
}

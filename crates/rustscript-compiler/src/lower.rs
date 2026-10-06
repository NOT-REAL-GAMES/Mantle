use crate::{
    CompileLimits, Diagnostic,
    parser::{Ast, Expr, Expression, Statement, Stmt},
};
use rustscript_vm::bytecode::{
    Binary, Constant, Function, HostSignature, Instruction, Op, Program, Span, Type, Unary,
};
use std::collections::{HashMap, HashSet};

#[derive(Clone)]
struct Signature {
    index: usize,
    params: Vec<Type>,
    result: Option<Type>,
    is_async: bool,
}
#[derive(Clone)]
struct Binding {
    register: usize,
    mutable: bool,
}
enum Place {
    Binding(usize),
    Index { array: usize, index: usize },
    Field { object: usize, field: usize },
}
#[derive(Default)]
struct Budget {
    registers: usize,
    instructions: usize,
    type_nodes: usize,
}

pub(crate) fn lower(
    ast: Ast,
    hosts: Vec<HostSignature>,
    limits: CompileLimits,
) -> Result<Program, Diagnostic> {
    let mut functions = Vec::new();
    let mut signatures = HashMap::new();
    let mut host_names = HashSet::new();
    let mut budget = Budget::default();
    if hosts.len() > limits.max_functions {
        return Err(Diagnostic::new(
            Span::default(),
            "host function limit exceeded",
        ));
    }
    for host in &hosts {
        if !host_names.insert(&host.name) {
            return Err(Diagnostic::new(Span::default(), "duplicate host function"));
        }
        for ty in host.params.iter().chain([&host.result]) {
            valid_host_type(ty, limits, &mut budget)?;
        }
        for ty in &host.params {
            valid_value_type(ty, Span::default())?;
        }
    }
    for (index, f) in ast.functions.iter().enumerate() {
        if signatures.contains_key(&f.name) || host_names.contains(&f.name) {
            return Err(Diagnostic::new(f.span, "duplicate function name"));
        }
        let result = match (&f.result, f.is_async) {
            (Some(Type::Task(t)), true) => Some(t.as_ref().clone()),
            (Some(_), true) => {
                return Err(Diagnostic::new(
                    f.span,
                    "async function return annotation must be Task<T>",
                ));
            }
            (r, _) => r.clone(),
        };
        if let Some(t) = &result {
            valid_return_type(t, f.span)?;
        }
        for (_, t, s) in &f.params {
            valid_value_type(t, *s)?;
        }
        signatures.insert(
            f.name.clone(),
            Signature {
                index,
                params: f.params.iter().map(|(_, t, _)| t.clone()).collect(),
                result,
                is_async: f.is_async,
            },
        );
    }
    for f in ast.functions {
        let signature = signatures[&f.name].clone();
        let mut builder = Builder::new(
            f.name.clone(),
            f.is_async,
            signature.result,
            &signatures,
            &hosts,
            limits,
            &mut budget,
        );
        for (name, ty, span) in f.params {
            let reg = builder.register(ty, span)?;
            builder.bind(
                name,
                Binding {
                    register: reg,
                    mutable: true,
                },
                span,
            )?;
            builder.function.params += 1;
        }
        let returns = if let Statement::Block(body) = &f.body.kind {
            builder.statements(body)?
        } else {
            unreachable!()
        };
        let function = builder.finish(returns, f.span)?;
        signatures.get_mut(&f.name).expect("known function").result = Some(function.result.clone());
        functions.push(function);
    }
    let mut entry = Builder::new(
        "<entry>".into(),
        true,
        Some(Type::Void),
        &signatures,
        &hosts,
        limits,
        &mut budget,
    );
    let returns = entry.statements(&ast.statements)?;
    functions.push(entry.finish(returns, Span::default())?);
    let entry = functions.len() - 1;
    let program = Program {
        functions,
        entry,
        hosts,
    };
    rustscript_vm::verify(&program).map_err(|e| {
        Diagnostic::new(e.span, format!("bytecode validation failed: {}", e.message))
    })?;
    Ok(program)
}

// Host metadata is supplied independently of source parsing. Bound it before
// recursive value-type checks, cloning, equality, or lowering can traverse it.
fn valid_host_type(
    ty: &Type,
    limits: CompileLimits,
    budget: &mut Budget,
) -> Result<(), Diagnostic> {
    let mut pending = vec![(ty, 0usize)];
    while let Some((ty, depth)) = pending.pop() {
        budget.type_nodes = budget.type_nodes.saturating_add(1);
        if depth > limits.max_nesting || budget.type_nodes > 100_000 {
            return Err(Diagnostic::new(
                Span::default(),
                "host type complexity limit exceeded",
            ));
        }
        match ty {
            Type::Number | Type::Boolean | Type::String => {}
            Type::Void if depth == 0 => {}
            Type::Record(fields) => {
                if fields.len() > 100_000 {
                    return Err(Diagnostic::new(
                        Span::default(),
                        "host type complexity limit exceeded",
                    ));
                }
                let mut previous: Option<&str> = None;
                for (name, ty) in fields {
                    if previous.is_some_and(|old| old >= name.as_str()) {
                        return Err(Diagnostic::new(
                            Span::default(),
                            "host record fields must be unique and sorted",
                        ));
                    }
                    previous = Some(name);
                    pending.push((ty, depth + 1));
                }
            }
            _ => {
                return Err(Diagnostic::new(
                    Span::default(),
                    "host signatures support only scalar values and closed records",
                ));
            }
        }
    }
    Ok(())
}

fn valid_return_type(ty: &Type, span: Span) -> Result<(), Diagnostic> {
    match ty {
        Type::Array(t) => valid_value_type(t, span),
        Type::Record(fields) => {
            for (_, t) in fields {
                valid_value_type(t, span)?;
            }
            Ok(())
        }
        Type::Task(t) => valid_return_type(t, span),
        _ => Ok(()),
    }
}
fn valid_value_type(ty: &Type, span: Span) -> Result<(), Diagnostic> {
    if ty == &Type::Void {
        Err(Diagnostic::new(
            span,
            "void is only permitted as a return type or Task result",
        ))
    } else {
        valid_return_type(ty, span)
    }
}

struct Builder<'a> {
    function: Function,
    expected_return: Option<Type>,
    inferred_return: Option<Type>,
    scopes: Vec<HashMap<String, Binding>>,
    signatures: &'a HashMap<String, Signature>,
    hosts: &'a [HostSignature],
    limits: CompileLimits,
    budget: &'a mut Budget,
}
impl<'a> Builder<'a> {
    fn new(
        name: String,
        is_async: bool,
        result: Option<Type>,
        signatures: &'a HashMap<String, Signature>,
        hosts: &'a [HostSignature],
        limits: CompileLimits,
        budget: &'a mut Budget,
    ) -> Self {
        Self {
            function: Function {
                name,
                params: 0,
                result: Type::Void,
                is_async,
                registers: vec![],
                code: vec![],
            },
            expected_return: result,
            inferred_return: None,
            scopes: vec![HashMap::new()],
            signatures,
            hosts,
            limits,
            budget,
        }
    }
    fn register(&mut self, ty: Type, span: Span) -> Result<usize, Diagnostic> {
        if self.budget.registers >= self.limits.max_registers {
            return Err(Diagnostic::new(span, "register limit exceeded"));
        }
        let mut pending = vec![(&ty, 0)];
        let mut count = 0;
        while let Some((ty, depth)) = pending.pop() {
            count += 1;
            if depth > self.limits.max_nesting || count > 4096 {
                return Err(Diagnostic::new(
                    span,
                    "inferred type complexity limit exceeded",
                ));
            }
            match ty {
                Type::Array(t) | Type::Task(t) => pending.push((t, depth + 1)),
                Type::Record(fields) => pending.extend(fields.iter().map(|(_, t)| (t, depth + 1))),
                _ => {}
            }
        }
        self.budget.type_nodes += count;
        if self.budget.type_nodes > 100_000 {
            return Err(Diagnostic::new(
                span,
                "total type complexity limit exceeded",
            ));
        }
        self.budget.registers += 1;
        let reg = self.function.registers.len();
        self.function.registers.push(ty);
        Ok(reg)
    }
    fn emit(&mut self, op: Op, span: Span) -> Result<usize, Diagnostic> {
        if self.budget.instructions >= self.limits.max_instructions {
            return Err(Diagnostic::new(span, "instruction limit exceeded"));
        }
        self.budget.instructions += 1;
        let pc = self.function.code.len();
        self.function.code.push(Instruction { op, span });
        Ok(pc)
    }
    fn patch(&mut self, pc: usize) {
        let target = self.function.code.len();
        match &mut self.function.code[pc].op {
            Op::Jump { target: t } | Op::JumpIfFalse { target: t, .. } => *t = target,
            _ => unreachable!(),
        }
    }
    fn constant(&mut self, value: Constant, span: Span) -> Result<usize, Diagnostic> {
        let ty = match &value {
            Constant::Number(_) => Type::Number,
            Constant::Boolean(_) => Type::Boolean,
            Constant::String(_) => Type::String,
            Constant::Void => Type::Void,
        };
        let dst = self.register(ty, span)?;
        self.emit(Op::Constant { dst, value }, span)?;
        Ok(dst)
    }
    fn ty(&self, reg: usize) -> &Type {
        &self.function.registers[reg]
    }
    fn require(&self, reg: usize, ty: &Type, span: Span) -> Result<(), Diagnostic> {
        if self.ty(reg) == ty {
            Ok(())
        } else {
            Err(Diagnostic::new(
                span,
                format!("type mismatch: expected {ty:?}, found {:?}", self.ty(reg)),
            ))
        }
    }
    fn lookup(&self, name: &str) -> Option<Binding> {
        self.scopes.iter().rev().find_map(|s| s.get(name).cloned())
    }
    fn bind(&mut self, name: String, binding: Binding, span: Span) -> Result<(), Diagnostic> {
        let scope = self.scopes.last_mut().expect("scope");
        if scope.contains_key(&name) {
            return Err(Diagnostic::new(span, format!("duplicate binding '{name}'")));
        }
        scope.insert(name, binding);
        Ok(())
    }
    fn finish(mut self, returns: bool, span: Span) -> Result<Function, Diagnostic> {
        let result = self
            .expected_return
            .clone()
            .or(self.inferred_return.clone())
            .unwrap_or(Type::Void);
        if result != Type::Void && !returns {
            return Err(Diagnostic::new(span, "not all paths return a value"));
        }
        if !returns {
            let reg = self.constant(Constant::Void, span)?;
            self.emit(Op::Return { src: reg }, span)?;
        }
        self.function.result = result;
        Ok(self.function)
    }
    fn statements(&mut self, statements: &[Stmt]) -> Result<bool, Diagnostic> {
        // Reserve every declaration before checking initializers, enforcing the
        // temporal dead zone even when a declaration shadows an outer binding.
        for s in statements {
            if let Statement::Variable { name, mutable, .. } = &s.kind {
                self.bind(
                    name.clone(),
                    Binding {
                        register: usize::MAX,
                        mutable: *mutable,
                    },
                    s.span,
                )?;
            }
        }
        let mut returns = false;
        for s in statements {
            let end = self.function.code.len();
            let next_returns = self.statement(s)?;
            // Keep type-checking unreachable source, but do not retain its code:
            // dead trailing instructions must not create a fall-through edge.
            if returns {
                self.function.code.truncate(end);
            }
            returns = next_returns || returns;
        }
        Ok(returns)
    }
    fn scoped_statement(&mut self, s: &Stmt) -> Result<bool, Diagnostic> {
        self.scopes.push(HashMap::new());
        let result = self.statement(s);
        self.scopes.pop();
        result
    }
    fn statement(&mut self, s: &Stmt) -> Result<bool, Diagnostic> {
        match &s.kind {
            Statement::Empty => {}
            Statement::Block(body) => {
                self.scopes.push(HashMap::new());
                let result = self.statements(body);
                self.scopes.pop();
                return result;
            }
            Statement::Variable {
                name,
                mutable,
                ty,
                value,
            } => {
                if !self.scopes.last().expect("scope").contains_key(name) {
                    self.bind(
                        name.clone(),
                        Binding {
                            register: usize::MAX,
                            mutable: *mutable,
                        },
                        s.span,
                    )?;
                }
                if let Some(t) = ty {
                    valid_value_type(t, s.span)?;
                }
                let src = self.expr(value, ty.as_ref())?;
                let value_type = self.ty(src).clone();
                valid_value_type(&value_type, value.span)?;
                let dst = self.register(value_type, s.span)?;
                self.emit(Op::Move { dst, src }, s.span)?;
                self.scopes.last_mut().expect("scope").insert(
                    name.clone(),
                    Binding {
                        register: dst,
                        mutable: *mutable,
                    },
                );
            }
            Statement::Expr(e) => {
                self.expr(e, None)?;
            }
            Statement::If { condition, yes, no } => {
                let condition_reg = self.expr(condition, Some(&Type::Boolean))?;
                let branch = self.emit(
                    Op::JumpIfFalse {
                        condition: condition_reg,
                        target: 0,
                    },
                    condition.span,
                )?;
                let yes_returns = self.scoped_statement(yes)?;
                if let Some(no) = no {
                    let end = if yes_returns {
                        None
                    } else {
                        Some(self.emit(Op::Jump { target: 0 }, s.span)?)
                    };
                    self.patch(branch);
                    let no_returns = self.scoped_statement(no)?;
                    if let Some(end) = end {
                        self.patch(end);
                    }
                    return Ok(yes_returns && no_returns);
                }
                self.patch(branch);
            }
            Statement::While { condition, body } => {
                let start = self.function.code.len();
                let reg = self.expr(condition, Some(&Type::Boolean))?;
                let exit = self.emit(
                    Op::JumpIfFalse {
                        condition: reg,
                        target: 0,
                    },
                    condition.span,
                )?;
                self.scoped_statement(body)?;
                self.emit(Op::Jump { target: start }, s.span)?;
                self.patch(exit);
            }
            Statement::For {
                init,
                condition,
                update,
                body,
            } => {
                self.scopes.push(HashMap::new());
                if let Some(init) = init {
                    self.statement(init)?;
                }
                let start = self.function.code.len();
                let condition_reg = if let Some(condition) = condition {
                    self.expr(condition, Some(&Type::Boolean))?
                } else {
                    self.constant(Constant::Boolean(true), s.span)?
                };
                let exit = self.emit(
                    Op::JumpIfFalse {
                        condition: condition_reg,
                        target: 0,
                    },
                    s.span,
                )?;
                self.scoped_statement(body)?;
                if let Some(update) = update {
                    self.expr(update, None)?;
                }
                self.emit(Op::Jump { target: start }, s.span)?;
                self.patch(exit);
                self.scopes.pop();
            }
            Statement::Return(value) => {
                let expected = self
                    .expected_return
                    .clone()
                    .or_else(|| self.inferred_return.clone());
                let src = if let Some(value) = value {
                    self.expr(value, expected.as_ref())?
                } else {
                    self.constant(Constant::Void, s.span)?
                };
                if let Some(t) = &expected {
                    self.require(src, t, s.span)?;
                }
                self.inferred_return = Some(self.ty(src).clone());
                self.emit(Op::Return { src }, s.span)?;
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn expr(&mut self, e: &Expr, expected: Option<&Type>) -> Result<usize, Diagnostic> {
        let dst = match &e.kind {
            Expression::Literal(value) => self.constant(value.clone(), e.span)?,
            Expression::Name(name) => {
                let binding = self.lookup(name).ok_or_else(|| {
                    Diagnostic::new(
                        e.span,
                        format!(
                            "unknown binding '{name}'; functions do not capture top-level locals"
                        ),
                    )
                })?;
                if binding.register == usize::MAX {
                    return Err(Diagnostic::new(
                        e.span,
                        format!("binding '{name}' read before initialization"),
                    ));
                }
                let dst = self.register(self.ty(binding.register).clone(), e.span)?;
                self.emit(
                    Op::Move {
                        dst,
                        src: binding.register,
                    },
                    e.span,
                )?;
                dst
            }
            Expression::Array(items) => {
                let hint = match expected {
                    Some(Type::Array(t)) => Some(t.as_ref().clone()),
                    _ => None,
                };
                let mut element_type = hint;
                let mut registers = vec![];
                for item in items {
                    let reg = self.expr(item, element_type.as_ref())?;
                    if element_type.is_none() {
                        element_type = Some(self.ty(reg).clone());
                    }
                    registers.push(reg);
                }
                let element_type = element_type.ok_or_else(|| {
                    Diagnostic::new(e.span, "empty array requires a contextual array type")
                })?;
                valid_value_type(&element_type, e.span)?;
                let dst = self.register(Type::Array(Box::new(element_type)), e.span)?;
                self.emit(
                    Op::Array {
                        dst,
                        items: registers,
                    },
                    e.span,
                )?;
                dst
            }
            Expression::Record(fields) => {
                let mut compiled = vec![];
                // Evaluate in source order, then canonicalize the field layout.
                for (name, value) in fields {
                    let hint = match expected {
                        Some(Type::Record(types)) => {
                            types.iter().find(|(n, _)| n == name).map(|(_, t)| t)
                        }
                        _ => None,
                    };
                    let reg = self.expr(value, hint)?;
                    valid_value_type(self.ty(reg), value.span)?;
                    compiled.push((name.clone(), reg));
                }
                compiled.sort_by(|a, b| a.0.cmp(&b.0));
                let ty = Type::Record(
                    compiled
                        .iter()
                        .map(|(n, r)| (n.clone(), self.ty(*r).clone()))
                        .collect(),
                );
                let fields = compiled.into_iter().map(|(_, r)| r).collect();
                let dst = self.register(ty, e.span)?;
                self.emit(Op::Record { dst, fields }, e.span)?;
                dst
            }
            Expression::Unary(op, value) => {
                if op == "await" {
                    if !self.function.is_async {
                        return Err(Diagnostic::new(
                            e.span,
                            "await requires an async function or top-level statement",
                        ));
                    }
                    let task = self.expr(value, None)?;
                    let Type::Task(result) = self.ty(task) else {
                        return Err(Diagnostic::new(value.span, "await requires Task<T>"));
                    };
                    let dst = self.register(result.as_ref().clone(), e.span)?;
                    self.emit(Op::Await { dst, task }, e.span)?;
                    dst
                } else {
                    let (op, ty) = if op == "!" {
                        (Unary::Not, Type::Boolean)
                    } else {
                        (Unary::Neg, Type::Number)
                    };
                    let src = self.expr(value, Some(&ty))?;
                    let dst = self.register(ty, e.span)?;
                    self.emit(Op::Unary { dst, op, src }, e.span)?;
                    dst
                }
            }
            Expression::Binary(op, left, right) => {
                if op == "&&" || op == "||" {
                    self.logical(op, left, right, e.span)?
                } else {
                    let left = self.expr(left, None)?;
                    let right = self.expr(right, None)?;
                    self.binary(op, left, right, e.span)?
                }
            }
            Expression::Assign(op, target, value) => {
                let (place, ty) = self.place(target)?;
                // Compound assignments read the old value before evaluating the RHS.
                let old = if op != "=" {
                    Some(self.read_place(&place, &ty, target.span)?)
                } else {
                    None
                };
                let mut src = self.expr(value, Some(&ty))?;
                if let Some(old) = old {
                    src = self.binary(&op[..1], old, src, e.span)?;
                }
                self.write_place(place, src, e.span)?;
                src
            }
            Expression::Update(op, target) => {
                let (place, ty) = self.place(target)?;
                if ty != Type::Number {
                    return Err(Diagnostic::new(e.span, "increment requires number"));
                }
                let old = self.read_place(&place, &ty, e.span)?;
                let one = self.constant(Constant::Number(1.0), e.span)?;
                let new = self.binary(if op == "++" { "+" } else { "-" }, old, one, e.span)?;
                self.write_place(place, new, e.span)?;
                old
            }
            Expression::Call(callee, args) => self.call(callee, args, e.span)?,
            Expression::Index(array, index) => {
                let array = self.expr(array, None)?;
                let index = self.expr(index, Some(&Type::Number))?;
                let Type::Array(ty) = self.ty(array) else {
                    return Err(Diagnostic::new(e.span, "indexing requires an array"));
                };
                let dst = self.register(ty.as_ref().clone(), e.span)?;
                self.emit(Op::GetIndex { dst, array, index }, e.span)?;
                dst
            }
            Expression::Field(object, name) => {
                let object = self.expr(object, None)?;
                if name == "length" && matches!(self.ty(object), Type::Array(_)) {
                    let dst = self.register(Type::Number, e.span)?;
                    self.emit(Op::Length { dst, array: object }, e.span)?;
                    dst
                } else {
                    let (field, ty) = self.field(object, name, e.span)?;
                    let dst = self.register(ty, e.span)?;
                    self.emit(Op::GetField { dst, object, field }, e.span)?;
                    dst
                }
            }
        };
        if let Some(expected) = expected {
            self.require(dst, expected, e.span)?;
        }
        Ok(dst)
    }
    fn logical(
        &mut self,
        op: &str,
        left: &Expr,
        right: &Expr,
        span: Span,
    ) -> Result<usize, Diagnostic> {
        let left = self.expr(left, Some(&Type::Boolean))?;
        let dst = self.register(Type::Boolean, span)?;
        self.emit(Op::Move { dst, src: left }, span)?;
        let branch = self.emit(
            Op::JumpIfFalse {
                condition: left,
                target: 0,
            },
            span,
        )?;
        if op == "&&" {
            let right = self.expr(right, Some(&Type::Boolean))?;
            self.emit(Op::Move { dst, src: right }, span)?;
            self.patch(branch);
        } else {
            let end = self.emit(Op::Jump { target: 0 }, span)?;
            self.patch(branch);
            let right = self.expr(right, Some(&Type::Boolean))?;
            self.emit(Op::Move { dst, src: right }, span)?;
            self.patch(end);
        }
        Ok(dst)
    }
    fn binary(
        &mut self,
        op: &str,
        left: usize,
        right: usize,
        span: Span,
    ) -> Result<usize, Diagnostic> {
        let (op, result) = match op {
            "+" => (Binary::Add, Type::Number),
            "-" => (Binary::Sub, Type::Number),
            "*" => (Binary::Mul, Type::Number),
            "/" => (Binary::Div, Type::Number),
            "%" => (Binary::Rem, Type::Number),
            "<" => (Binary::Lt, Type::Boolean),
            "<=" => (Binary::Le, Type::Boolean),
            ">" => (Binary::Gt, Type::Boolean),
            ">=" => (Binary::Ge, Type::Boolean),
            "==" | "===" => (Binary::Eq, Type::Boolean),
            "!=" | "!==" => (Binary::Ne, Type::Boolean),
            _ => unreachable!(),
        };
        if matches!(op, Binary::Eq | Binary::Ne) {
            if !matches!(self.ty(left), Type::Number | Type::Boolean | Type::String) {
                return Err(Diagnostic::new(
                    span,
                    "equality supports numbers, booleans, and strings",
                ));
            }
            self.require(right, self.ty(left), span)?;
        } else {
            self.require(left, &Type::Number, span)?;
            self.require(right, &Type::Number, span)?;
        }
        let dst = self.register(result, span)?;
        self.emit(
            Op::Binary {
                dst,
                op,
                left,
                right,
            },
            span,
        )?;
        Ok(dst)
    }
    fn field(&self, object: usize, name: &str, span: Span) -> Result<(usize, Type), Diagnostic> {
        let Type::Record(fields) = self.ty(object) else {
            return Err(Diagnostic::new(
                span,
                "property access requires a closed record (arrays expose only length)",
            ));
        };
        fields
            .iter()
            .enumerate()
            .find(|(_, (n, _))| n == name)
            .map(|(i, (_, t))| (i, t.clone()))
            .ok_or_else(|| Diagnostic::new(span, format!("unknown record property '{name}'")))
    }
    fn place(&mut self, e: &Expr) -> Result<(Place, Type), Diagnostic> {
        match &e.kind {
            Expression::Name(name) => {
                let binding = self
                    .lookup(name)
                    .ok_or_else(|| Diagnostic::new(e.span, format!("unknown binding '{name}'")))?;
                if binding.register == usize::MAX {
                    return Err(Diagnostic::new(
                        e.span,
                        format!("binding '{name}' assigned before initialization"),
                    ));
                }
                if !binding.mutable {
                    return Err(Diagnostic::new(
                        e.span,
                        format!("cannot reassign const binding '{name}'"),
                    ));
                }
                Ok((
                    Place::Binding(binding.register),
                    self.ty(binding.register).clone(),
                ))
            }
            Expression::Index(array, index) => {
                let array = self.expr(array, None)?;
                let index = self.expr(index, Some(&Type::Number))?;
                let Type::Array(ty) = self.ty(array) else {
                    return Err(Diagnostic::new(
                        e.span,
                        "indexed assignment requires an array",
                    ));
                };
                Ok((Place::Index { array, index }, ty.as_ref().clone()))
            }
            Expression::Field(object, name) => {
                let object = self.expr(object, None)?;
                let (field, ty) = self.field(object, name, e.span)?;
                Ok((Place::Field { object, field }, ty))
            }
            _ => Err(Diagnostic::new(
                e.span,
                "assignment requires a binding, array index, or record property",
            )),
        }
    }
    fn read_place(&mut self, place: &Place, ty: &Type, span: Span) -> Result<usize, Diagnostic> {
        let dst = self.register(ty.clone(), span)?;
        let op = match *place {
            Place::Binding(src) => Op::Move { dst, src },
            Place::Index { array, index } => Op::GetIndex { dst, array, index },
            Place::Field { object, field } => Op::GetField { dst, object, field },
        };
        self.emit(op, span)?;
        Ok(dst)
    }
    fn write_place(&mut self, place: Place, src: usize, span: Span) -> Result<(), Diagnostic> {
        let op = match place {
            Place::Binding(dst) => Op::Move { dst, src },
            Place::Index { array, index } => Op::SetIndex { array, index, src },
            Place::Field { object, field } => Op::SetField { object, field, src },
        };
        self.emit(op, span)?;
        Ok(())
    }
    fn call(&mut self, callee: &Expr, args: &[Expr], span: Span) -> Result<usize, Diagnostic> {
        fn name(e: &Expr) -> Option<String> {
            match &e.kind {
                Expression::Name(n) => Some(n.clone()),
                Expression::Field(o, n) => Some(format!("{}.{n}", name(o)?)),
                _ => None,
            }
        }
        let name = name(callee).ok_or_else(|| {
            Diagnostic::new(
                callee.span,
                "only direct named function calls are supported",
            )
        })?;
        let root = name.split('.').next().expect("name");
        if self.lookup(root).is_some() {
            return Err(Diagnostic::new(
                callee.span,
                "local values are not callable; closures and function values are unsupported",
            ));
        }
        let (function, host, params, result, is_async) = if let Some(s) = self.signatures.get(&name)
        {
            (
                Some(s.index),
                None,
                s.params.clone(),
                s.result.clone().ok_or_else(|| {
                    Diagnostic::new(
                        callee.span,
                        "forward and recursive calls require an explicit return annotation",
                    )
                })?,
                s.is_async,
            )
        } else if let Some((i, h)) = self.hosts.iter().enumerate().find(|(_, h)| h.name == name) {
            (
                None,
                Some(i),
                h.params.clone(),
                h.result.clone(),
                h.is_async,
            )
        } else {
            return Err(Diagnostic::new(
                callee.span,
                format!("unknown function '{name}'"),
            ));
        };
        if params.len() != args.len() {
            return Err(Diagnostic::new(
                span,
                format!("expected {} arguments, found {}", params.len(), args.len()),
            ));
        }
        let mut registers = vec![];
        for (arg, ty) in args.iter().zip(&params) {
            registers.push(self.expr(arg, Some(ty))?);
        }
        let result = if is_async {
            Type::Task(Box::new(result))
        } else {
            result
        };
        let dst = self.register(result, span)?;
        if let Some(function) = function {
            self.emit(
                Op::Call {
                    dst,
                    function,
                    args: registers,
                },
                span,
            )?;
        } else {
            self.emit(
                Op::HostCall {
                    dst,
                    host: host.expect("host"),
                    args: registers,
                },
                span,
            )?;
        }
        Ok(dst)
    }
}
